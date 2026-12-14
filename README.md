# OrbitEscrow — milestone escrow with streaming release on Stellar

**Live demo (testnet):** https://devinricho22.github.io/orbit-escrow/
**Contract (Stellar testnet):** `CCZFDREB24BRCJQSCKGGW66KWSI2K22CGLJIVBU3TYIMPUY2PDQ2BMNZ`
**Built for:** Stellar Hacks: Full Orbit (14–29 Dec 2026), solo by Devin Rico Pariama

## The problem

Freelancers don't trust clients to pay after delivery; clients don't trust
freelancers to deliver after payment. Classic escrow fixes the trust problem
but keeps a cliff: approving a milestone dumps the whole amount in one
instant, even though real work has a tail — revisions, hand-over, a support
window. And on most chains, claiming small amounts often is too expensive to
bother.

## How it works

OrbitEscrow is a Soroban contract plus a static demo UI (no backend):

1. **Lock** — the client creates an escrow with up to 12 milestone amounts, a
   stream duration, a refund deadline and an optional arbiter. The full
   budget (any Stellar token; the demo uses native XLM) moves into the
   contract up front, so the freelancer can verify the money exists.
2. **Approve & stream** — approving a milestone starts a linear payment
   stream over `stream_secs` instead of paying out at once. The freelancer —
   or an AI agent wallet being paid for a task — claims whatever has vested,
   whenever they want. On Stellar a claim costs a fraction of a cent, so
   claiming 3.95 XLM after 90 seconds of a 10-minute stream (see the demo
   transactions below) is genuinely practical.
3. **Safety valves** — milestones never approved by the deadline are
   refundable to the client (`refund_expired`); an arbiter can settle a
   disputed milestone by splitting it by basis points (`dispute_split`,
   e.g. 7000 = 70% freelancer / 30% client). Approved milestones keep
   streaming untouched either way.

The demo UI reads escrow state straight from Stellar RPC (simulation calls,
no server) and renders each milestone's vesting bar ticking in real time.
With Freighter on testnet you can also create your own escrow and
approve/claim from the page.

### Contract interface

| Function | Who | What |
| --- | --- | --- |
| `create(client, freelancer, arbiter?, token, amounts[], stream_secs, deadline) -> id` | client | Lock `sum(amounts)` in milestones |
| `approve(id, index)` | client | Start a milestone's payment stream |
| `claimable(id, index) -> i128` | anyone | Vested-but-unclaimed amount right now |
| `claim(id, index) -> i128` | freelancer | Withdraw everything vested so far |
| `refund_expired(id) -> i128` | client | After deadline, reclaim unapproved milestones |
| `dispute_split(id, index, freelancer_bps)` | arbiter | Settle a disputed milestone by percentage |
| `get(id) -> Escrow`, `count() -> u64` | anyone | Read state |

## On-chain proof (testnet)

Everything below was executed during the hackathon window against the
contract above. Explorer: https://stellar.expert/explorer/testnet/contract/CCZFDREB24BRCJQSCKGGW66KWSI2K22CGLJIVBU3TYIMPUY2PDQ2BMNZ

| Step | Transaction |
| --- | --- |
| Upload WASM | `d13632726d7964191a27ed034d2396ef958699d8c76d2bfde880dda0ab6d8922` |
| Deploy contract | `d696f71d5122f2e571e3f7db7bdc58b496446111b7de855f22a89178bc575ade` |
| Create escrow #1 (25 + 35 XLM, 600s stream) | `401f360d4fcc9a1ae809dce8415bbd4776e1be1bebe2a63a7eee8a7ee18a1a0a` |
| Approve milestone 0 (stream starts) | `46278ef178d42ff70522876557818f907f40056fd704714402cb3509f77ab125` |
| Freelancer claims vested slice after ~95s → 3.9583333 XLM | `0535d514796139c2aee0c95300ab7bf7647fb95eebcf2daefc8bea0b8e4cee15` |
| Create escrow #2 (10 XLM) | `dbb6c2fe6b29b8244a356cb6694e24f6a0548838990377e5e09ab52516d0f9c0` |
| Arbiter dispute split 70/30 | `d9baf44f8997c1c96d0d0445dd8f14911496c9c052adabd0b455c16410eb849f` |

Demo accounts (testnet, Friendbot-funded): client
`GC7PK2J7OKQ3R2BQ4R7IHB5APVBFDUFIIZ7TIN2FJMB3Y4B74AD4MGWB`, freelancer
`GCACBKGA7BRRZCJU3GSD3ZEQLEIBEOVDRNOUKNKZU44CBMMJLZ2ZRLAK`, arbiter
`GCPLVEVZ5UHQXS735IAT6H3QAFIKKMBUCKCYTJ3NQFEQXWNXO5POFOXB`.

## How to run

### Just look at it (30 seconds)

Open https://devinricho22.github.io/orbit-escrow/ — escrow #1 loads live from
testnet RPC. To interact, install Freighter, switch to testnet, fund the
account free at https://friendbot.stellar.org, connect, and create an escrow.

### Contract tests

Prerequisites: Rust (1.84+) and the Stellar CLI
(https://developers.stellar.org/docs/tools/cli).

```sh
cargo test            # 5 unit tests: streaming, instant release, refund, dispute, validation
stellar contract build
```

### Redeploy the demo to testnet yourself

```sh
stellar keys generate orbit-client     --network testnet
stellar keys generate orbit-freelancer --network testnet
stellar keys generate orbit-arbiter    --network testnet
# fund each free: https://friendbot.stellar.org/?addr=<address>
cd web && npm install && cd ..
ORBIT_CLIENT_SECRET="$(stellar keys secret orbit-client)" \
ORBIT_FREELANCER_SECRET="$(stellar keys secret orbit-freelancer)" \
ORBIT_ARBITER_SECRET="$(stellar keys secret orbit-arbiter)" \
node scripts/deploy.mjs
```

This uploads the WASM, deploys a fresh contract, creates two escrows,
approves + claims a streaming slice, and runs an arbiter dispute split,
printing every transaction hash. (Secrets are read from your environment
only — never commit them. Testnet only.)

### Rebuild the UI bundle

```sh
cd web && npm install && npm run build   # writes ../docs/app.js
```

The published site is the static `docs/` folder (GitHub Pages); `web/src/app.js`
is the source.

## Project structure

```text
contracts/orbit-escrow/src/lib.rs   Soroban contract (escrow + streaming + dispute)
contracts/orbit-escrow/src/test.rs  unit tests (soroban-sdk testutils)
web/src/app.js                      demo UI source (Stellar SDK + Freighter)
docs/                               published static site (GitHub Pages)
scripts/deploy.mjs                  testnet deploy + on-chain demo script
```

## What's finished / what's not

Finished and verified on testnet: milestone escrow in any Stellar token,
linear streaming release with partial claims, deadline refunds, arbiter
dispute splits, events, TTL extension, 5 passing unit tests, live read UI,
Freighter create/approve/claim.

Honest limitations: testnet only (no mainnet deployment or audit); the UI
creates escrows in native XLM only (the contract itself is token-agnostic);
milestones have amounts but no titles/descriptions on-chain; no indexer, so
the UI loads escrows by ID rather than listing a user's escrows.

## License

MIT — see [LICENSE](LICENSE).
