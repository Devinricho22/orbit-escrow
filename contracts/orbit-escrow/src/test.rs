#![cfg(test)]

use super::*;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token, vec, Address, Env,
};

struct Fixture {
    env: Env,
    client: Address,
    freelancer: Address,
    arbiter: Address,
    token: Address,
    escrow: OrbitEscrowClient<'static>,
}

fn setup() -> Fixture {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(1_000_000);

    let admin = Address::generate(&env);
    let token = env.register_stellar_asset_contract_v2(admin).address();
    let client = Address::generate(&env);
    let freelancer = Address::generate(&env);
    let arbiter = Address::generate(&env);
    token::StellarAssetClient::new(&env, &token).mint(&client, &10_000);

    let contract_id = env.register(OrbitEscrow, ());
    let escrow = OrbitEscrowClient::new(&env, &contract_id);
    Fixture {
        env,
        client,
        freelancer,
        arbiter,
        token,
        escrow,
    }
}

fn balance(f: &Fixture, who: &Address) -> i128 {
    token::Client::new(&f.env, &f.token).balance(who)
}

#[test]
fn streaming_release_pays_out_linearly() {
    let f = setup();
    // Two milestones: 400 + 600, each streams over 100 seconds once approved.
    let id = f.escrow.create(
        &f.client,
        &f.freelancer,
        &Some(f.arbiter.clone()),
        &f.token,
        &vec![&f.env, 400i128, 600],
        &100,
        &2_000_000,
    );
    assert_eq!(id, 1);
    assert_eq!(f.escrow.count(), 1);
    assert_eq!(balance(&f, &f.client), 9_000);

    // Nothing claimable before approval.
    assert_eq!(f.escrow.claimable(&id, &0), 0);
    assert!(f.escrow.try_claim(&id, &0).is_err());

    f.escrow.approve(&id, &0);
    // Half-way through the stream: half of 400 vested.
    f.env.ledger().set_timestamp(1_000_050);
    assert_eq!(f.escrow.claimable(&id, &0), 200);
    assert_eq!(f.escrow.claim(&id, &0), 200);
    assert_eq!(balance(&f, &f.freelancer), 200);
    // Claiming again in the same instant pays nothing.
    assert!(f.escrow.try_claim(&id, &0).is_err());

    // Stream finished: the rest is claimable, no more than the milestone.
    f.env.ledger().set_timestamp(1_000_500);
    assert_eq!(f.escrow.claimable(&id, &0), 200);
    assert_eq!(f.escrow.claim(&id, &0), 200);
    assert_eq!(balance(&f, &f.freelancer), 400);

    let state = f.escrow.get(&id);
    assert_eq!(state.total, 1_000);
    assert_eq!(state.milestones.get(0).unwrap().claimed, 400);
    assert_eq!(state.milestones.get(1).unwrap().approved_at, 0);
}

#[test]
fn instant_release_when_stream_is_zero() {
    let f = setup();
    let id = f.escrow.create(
        &f.client,
        &f.freelancer,
        &None,
        &f.token,
        &vec![&f.env, 250i128],
        &0,
        &2_000_000,
    );
    f.escrow.approve(&id, &0);
    assert_eq!(f.escrow.claimable(&id, &0), 250);
    assert_eq!(f.escrow.claim(&id, &0), 250);
    assert_eq!(balance(&f, &f.freelancer), 250);
}

#[test]
fn unapproved_milestones_refund_after_deadline() {
    let f = setup();
    let id = f.escrow.create(
        &f.client,
        &f.freelancer,
        &None,
        &f.token,
        &vec![&f.env, 300i128, 700],
        &0,
        &1_000_100,
    );
    f.escrow.approve(&id, &0);
    // Too early to refund.
    assert!(f.escrow.try_refund_expired(&id).is_err());

    f.env.ledger().set_timestamp(1_000_101);
    // Only the unapproved 700 comes back; approved 300 stays claimable.
    assert_eq!(f.escrow.refund_expired(&id), 700);
    assert_eq!(balance(&f, &f.client), 9_700);
    assert_eq!(f.escrow.claim(&id, &0), 300);
    // Second refund finds nothing.
    assert!(f.escrow.try_refund_expired(&id).is_err());
    // A refunded milestone can no longer be approved.
    assert!(f.escrow.try_approve(&id, &1).is_err());
}

#[test]
fn arbiter_splits_disputed_milestone() {
    let f = setup();
    let id = f.escrow.create(
        &f.client,
        &f.freelancer,
        &Some(f.arbiter.clone()),
        &f.token,
        &vec![&f.env, 1_000i128],
        &100,
        &2_000_000,
    );
    // 70% to the freelancer, 30% back to the client.
    f.escrow.dispute_split(&id, &0, &7_000);
    assert_eq!(balance(&f, &f.freelancer), 700);
    assert_eq!(balance(&f, &f.client), 9_300);
    // Settled: no further claim, approval or split.
    assert_eq!(f.escrow.claimable(&id, &0), 0);
    assert!(f.escrow.try_claim(&id, &0).is_err());
    assert!(f.escrow.try_dispute_split(&id, &0, &5_000).is_err());
}

#[test]
fn validation_rejects_bad_input() {
    let f = setup();
    // Same party on both sides.
    assert!(f
        .escrow
        .try_create(
            &f.client,
            &f.client,
            &None,
            &f.token,
            &vec![&f.env, 100i128],
            &0,
            &2_000_000,
        )
        .is_err());
    // Empty / zero milestones.
    assert!(f
        .escrow
        .try_create(
            &f.client,
            &f.freelancer,
            &None,
            &f.token,
            &vec![&f.env],
            &0,
            &2_000_000,
        )
        .is_err());
    assert!(f
        .escrow
        .try_create(
            &f.client,
            &f.freelancer,
            &None,
            &f.token,
            &vec![&f.env, 0i128],
            &0,
            &2_000_000,
        )
        .is_err());
    // Deadline already passed.
    assert!(f
        .escrow
        .try_create(
            &f.client,
            &f.freelancer,
            &None,
            &f.token,
            &vec![&f.env, 100i128],
            &0,
            &999_999,
        )
        .is_err());
    // Unknown escrow / bad index / double approval.
    assert!(f.escrow.try_get(&99).is_err());
    let id = f.escrow.create(
        &f.client,
        &f.freelancer,
        &None,
        &f.token,
        &vec![&f.env, 100i128],
        &0,
        &2_000_000,
    );
    assert!(f.escrow.try_approve(&id, &5).is_err());
    f.escrow.approve(&id, &0);
    assert!(f.escrow.try_approve(&id, &0).is_err());
    // Dispute without an arbiter.
    assert!(f.escrow.try_dispute_split(&id, &0, &5_000).is_err());
}
