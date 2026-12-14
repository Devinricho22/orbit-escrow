#![no_std]
//! OrbitEscrow — milestone escrow with streaming release on Stellar (Soroban).
//!
//! A client locks the full budget for a freelancer (or an AI agent wallet)
//! up front, split into milestones. Approving a milestone does not dump the
//! whole amount at once: it starts a linear payment stream over
//! `stream_secs`, and the freelancer claims whatever has vested, whenever
//! they want. Unapproved milestones become refundable to the client after
//! the deadline, and an optional arbiter can split a disputed milestone
//! between the two sides by basis points.
//!
//! Why streaming release? Freelance work rarely ends at a single instant —
//! support windows, revisions and hand-over happen after "delivery". A
//! stream keeps the freelancer getting paid continuously while giving the
//! client a window where the money is visibly on its way, not gone. On
//! Stellar the claim transaction costs a fraction of a cent, so claiming
//! small vested amounts is actually practical.

use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, symbol_short, token, Address, Env, Vec,
};

const MAX_MILESTONES: u32 = 12;
const MAX_STREAM_SECS: u64 = 365 * 24 * 60 * 60;
const DAY_IN_LEDGERS: u32 = 17_280;
const TTL_EXTEND_TO: u32 = 30 * DAY_IN_LEDGERS;
const TTL_THRESHOLD: u32 = TTL_EXTEND_TO - DAY_IN_LEDGERS;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Error {
    NotFound = 1,
    InvalidMilestones = 2,
    InvalidAmount = 3,
    SameParty = 4,
    DeadlinePassed = 5,
    StreamTooLong = 6,
    BadIndex = 7,
    AlreadyApproved = 8,
    NotApproved = 9,
    NothingToClaim = 10,
    NothingToRefund = 11,
    NoArbiter = 12,
    InvalidBps = 13,
    AlreadySettled = 14,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Milestone {
    /// Amount locked for this milestone, in the token's smallest unit.
    pub amount: i128,
    /// Ledger timestamp when the client approved; 0 = not approved yet.
    pub approved_at: u64,
    /// Amount already paid out to the freelancer.
    pub claimed: i128,
    /// Amount returned to the client (expiry refund or dispute split).
    pub refunded: i128,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Escrow {
    pub client: Address,
    pub freelancer: Address,
    pub arbiter: Option<Address>,
    pub token: Address,
    pub total: i128,
    /// Seconds over which an approved milestone streams to the freelancer.
    /// 0 = instant release on approval.
    pub stream_secs: u64,
    /// After this timestamp, unapproved milestones are refundable.
    pub deadline: u64,
    pub created_at: u64,
    pub milestones: Vec<Milestone>,
}

#[contracttype]
enum DataKey {
    Count,
    Escrow(u64),
}

#[contract]
pub struct OrbitEscrow;

#[contractimpl]
impl OrbitEscrow {
    /// Create an escrow and lock `sum(amounts)` of `token` from `client`.
    /// Returns the new escrow id (ids start at 1).
    pub fn create(
        env: Env,
        client: Address,
        freelancer: Address,
        arbiter: Option<Address>,
        token: Address,
        amounts: Vec<i128>,
        stream_secs: u64,
        deadline: u64,
    ) -> Result<u64, Error> {
        client.require_auth();
        if client == freelancer {
            return Err(Error::SameParty);
        }
        if amounts.is_empty() || amounts.len() > MAX_MILESTONES {
            return Err(Error::InvalidMilestones);
        }
        if stream_secs > MAX_STREAM_SECS {
            return Err(Error::StreamTooLong);
        }
        let now = env.ledger().timestamp();
        if deadline <= now {
            return Err(Error::DeadlinePassed);
        }
        let mut total: i128 = 0;
        let mut milestones = Vec::new(&env);
        for amount in amounts.iter() {
            if amount <= 0 {
                return Err(Error::InvalidAmount);
            }
            total += amount;
            milestones.push_back(Milestone {
                amount,
                approved_at: 0,
                claimed: 0,
                refunded: 0,
            });
        }

        token::Client::new(&env, &token).transfer(
            &client,
            &env.current_contract_address(),
            &total,
        );

        let id = Self::count(env.clone()) + 1;
        let escrow = Escrow {
            client,
            freelancer,
            arbiter,
            token,
            total,
            stream_secs,
            deadline,
            created_at: now,
            milestones,
        };
        env.storage().persistent().set(&DataKey::Escrow(id), &escrow);
        env.storage().instance().set(&DataKey::Count, &id);
        Self::extend_ttl(&env, id);
        #[allow(deprecated)]
        env.events()
            .publish((symbol_short!("create"), id), (escrow.client.clone(), total));
        Ok(id)
    }

    /// Client approves a milestone; its payment stream starts now.
    pub fn approve(env: Env, id: u64, index: u32) -> Result<(), Error> {
        let mut escrow = Self::load(&env, id)?;
        escrow.client.require_auth();
        let mut m = Self::milestone(&escrow, index)?;
        if m.approved_at != 0 {
            return Err(Error::AlreadyApproved);
        }
        if m.refunded >= m.amount {
            return Err(Error::AlreadySettled);
        }
        m.approved_at = env.ledger().timestamp();
        escrow.milestones.set(index, m);
        Self::save(&env, id, &escrow);
        #[allow(deprecated)]
        env.events().publish((symbol_short!("approve"), id), index);
        Ok(())
    }

    /// Amount the freelancer can claim for a milestone right now.
    pub fn claimable(env: Env, id: u64, index: u32) -> Result<i128, Error> {
        let escrow = Self::load(&env, id)?;
        let m = Self::milestone(&escrow, index)?;
        Ok((Self::vested(&env, &escrow, &m) - m.claimed).max(0))
    }

    /// Freelancer claims everything vested so far for a milestone.
    /// Returns the amount paid out.
    pub fn claim(env: Env, id: u64, index: u32) -> Result<i128, Error> {
        let mut escrow = Self::load(&env, id)?;
        escrow.freelancer.require_auth();
        let mut m = Self::milestone(&escrow, index)?;
        if m.approved_at == 0 {
            return Err(Error::NotApproved);
        }
        let due = Self::vested(&env, &escrow, &m) - m.claimed;
        if due <= 0 {
            return Err(Error::NothingToClaim);
        }
        m.claimed += due;
        escrow.milestones.set(index, m);
        Self::save(&env, id, &escrow);
        token::Client::new(&env, &escrow.token).transfer(
            &env.current_contract_address(),
            &escrow.freelancer,
            &due,
        );
        #[allow(deprecated)]
        env.events().publish((symbol_short!("claim"), id), (index, due));
        Ok(due)
    }

    /// After the deadline the client reclaims every milestone that was
    /// never approved. Approved milestones keep streaming untouched.
    /// Returns the amount refunded.
    pub fn refund_expired(env: Env, id: u64) -> Result<i128, Error> {
        let mut escrow = Self::load(&env, id)?;
        escrow.client.require_auth();
        if env.ledger().timestamp() <= escrow.deadline {
            return Err(Error::DeadlinePassed);
        }
        let mut refund: i128 = 0;
        for i in 0..escrow.milestones.len() {
            let mut m = escrow.milestones.get(i).unwrap();
            if m.approved_at == 0 && m.refunded < m.amount {
                refund += m.amount - m.refunded;
                m.refunded = m.amount;
                escrow.milestones.set(i, m);
            }
        }
        if refund <= 0 {
            return Err(Error::NothingToRefund);
        }
        Self::save(&env, id, &escrow);
        token::Client::new(&env, &escrow.token).transfer(
            &env.current_contract_address(),
            &escrow.client,
            &refund,
        );
        #[allow(deprecated)]
        env.events().publish((symbol_short!("refund"), id), refund);
        Ok(refund)
    }

    /// The arbiter settles a disputed, unapproved milestone by giving the
    /// freelancer `freelancer_bps` basis points of it and refunding the
    /// rest to the client, immediately.
    pub fn dispute_split(
        env: Env,
        id: u64,
        index: u32,
        freelancer_bps: u32,
    ) -> Result<(), Error> {
        let mut escrow = Self::load(&env, id)?;
        let arbiter = escrow.arbiter.clone().ok_or(Error::NoArbiter)?;
        arbiter.require_auth();
        if freelancer_bps > 10_000 {
            return Err(Error::InvalidBps);
        }
        let mut m = Self::milestone(&escrow, index)?;
        if m.approved_at != 0 || m.refunded >= m.amount {
            return Err(Error::AlreadySettled);
        }
        let share = m.amount * freelancer_bps as i128 / 10_000;
        let back = m.amount - share;
        // Mark fully vested: the share is paid now, nothing streams after.
        m.approved_at = env
            .ledger()
            .timestamp()
            .saturating_sub(escrow.stream_secs)
            .max(1);
        m.claimed = share;
        m.refunded = back;
        escrow.milestones.set(index, m);
        Self::save(&env, id, &escrow);
        let token_client = token::Client::new(&env, &escrow.token);
        if share > 0 {
            token_client.transfer(
                &env.current_contract_address(),
                &escrow.freelancer,
                &share,
            );
        }
        if back > 0 {
            token_client.transfer(&env.current_contract_address(), &escrow.client, &back);
        }
        #[allow(deprecated)]
        env.events()
            .publish((symbol_short!("dispute"), id), (index, freelancer_bps));
        Ok(())
    }

    /// Full state of one escrow.
    pub fn get(env: Env, id: u64) -> Result<Escrow, Error> {
        Self::load(&env, id)
    }

    /// Number of escrows ever created (also the latest id).
    pub fn count(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::Count)
            .unwrap_or(0)
    }
}

impl OrbitEscrow {
    fn load(env: &Env, id: u64) -> Result<Escrow, Error> {
        env.storage()
            .persistent()
            .get(&DataKey::Escrow(id))
            .ok_or(Error::NotFound)
    }

    fn save(env: &Env, id: u64, escrow: &Escrow) {
        env.storage().persistent().set(&DataKey::Escrow(id), escrow);
        Self::extend_ttl(env, id);
    }

    fn extend_ttl(env: &Env, id: u64) {
        env.storage()
            .persistent()
            .extend_ttl(&DataKey::Escrow(id), TTL_THRESHOLD, TTL_EXTEND_TO);
        env.storage()
            .instance()
            .extend_ttl(TTL_THRESHOLD, TTL_EXTEND_TO);
    }

    fn milestone(escrow: &Escrow, index: u32) -> Result<Milestone, Error> {
        escrow.milestones.get(index).ok_or(Error::BadIndex)
    }

    /// Linear vesting of an approved milestone over `stream_secs`.
    fn vested(env: &Env, escrow: &Escrow, m: &Milestone) -> i128 {
        if m.approved_at == 0 {
            return 0;
        }
        let payable = m.amount - m.refunded;
        if escrow.stream_secs == 0 {
            return payable;
        }
        let elapsed = env.ledger().timestamp().saturating_sub(m.approved_at);
        if elapsed >= escrow.stream_secs {
            return payable;
        }
        payable * elapsed as i128 / escrow.stream_secs as i128
    }
}

mod test;
