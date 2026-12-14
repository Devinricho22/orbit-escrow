// Deploy OrbitEscrow to Stellar testnet and run an on-chain demo:
// create escrow -> approve milestone (stream starts) -> claim vested part,
// plus a second escrow settled by the arbiter via dispute_split.
// Identities are read from the local stellar CLI config (~/.config/stellar),
// created with: stellar keys generate <name> --network testnet
// and funded via Friendbot. Testnet only; no real funds involved.
import { readFileSync } from "node:fs";
import { homedir } from "node:os";
import { randomBytes } from "node:crypto";
import { createRequire } from "node:module";
// SDK lives in ../web/node_modules (shared with the demo UI bundle).
const require = createRequire(new URL("../web/package.json", import.meta.url));
const {
  rpc, Contract, TransactionBuilder, Networks, BASE_FEE, Keypair,
  Operation, Address, nativeToScVal, scValToNative, xdr,
} = require("@stellar/stellar-sdk");

const RPC_URL = "https://soroban-testnet.stellar.org";
const PASSPHRASE = Networks.TESTNET;
const XLM_SAC = "CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC";
const server = new rpc.Server(RPC_URL);
const XLM = 10_000_000n;

function identity(name, envVar) {
  // Prefer env (e.g. ORBIT_CLIENT_SECRET=$(stellar keys secret orbit-client));
  // never hardcode or commit secrets.
  if (process.env[envVar]) return Keypair.fromSecret(process.env[envVar]);
  const toml = readFileSync(`${homedir()}/.config/stellar/identity/${name}.toml`, "utf8");
  const m = toml.match(/secret_key\s*=\s*"([^"]+)"/);
  if (!m) throw new Error(`set ${envVar} (stellar keys secret ${name})`);
  return Keypair.fromSecret(m[1]);
}
const client = identity("orbit-client", "ORBIT_CLIENT_SECRET");
const freelancer = identity("orbit-freelancer", "ORBIT_FREELANCER_SECRET");
const arbiter = identity("orbit-arbiter", "ORBIT_ARBITER_SECRET");
console.log("client    ", client.publicKey());
console.log("freelancer", freelancer.publicKey());
console.log("arbiter   ", arbiter.publicKey());

async function submit(signer, op, label) {
  const account = await server.getAccount(signer.publicKey());
  let tx = new TransactionBuilder(account, { fee: BASE_FEE, networkPassphrase: PASSPHRASE })
    .addOperation(op).setTimeout(120).build();
  tx = await server.prepareTransaction(tx);
  tx.sign(signer);
  const sent = await server.sendTransaction(tx);
  if (sent.status === "ERROR") throw new Error(`${label}: ${JSON.stringify(sent.errorResult)}`);
  for (let i = 0; i < 40; i++) {
    await new Promise((r) => setTimeout(r, 2000));
    const got = await server.getTransaction(sent.hash);
    if (got.status === "SUCCESS") {
      const ret = got.returnValue ? scValToNative(got.returnValue) : null;
      console.log(`${label}: tx ${sent.hash} ->`, ret instanceof Uint8Array ? Buffer.from(ret).toString("hex") : String(ret));
      return { hash: sent.hash, ret };
    }
    if (got.status === "FAILED") throw new Error(`${label} failed: ${sent.hash}`);
  }
  throw new Error(`${label} timed out: ${sent.hash}`);
}

// 1. Upload WASM
const wasm = readFileSync(new URL("../target/wasm32v1-none/release/orbit_escrow.wasm", import.meta.url));
const upload = await submit(client, Operation.uploadContractWasm({ wasm }), "upload_wasm");
const wasmHash = Buffer.from(upload.ret).toString("hex");

// 2. Create contract instance
const deploy = await submit(client, Operation.createCustomContract({
  address: new Address(client.publicKey()),
  wasmHash: Buffer.from(wasmHash, "hex"),
  salt: randomBytes(32),
}), "deploy_contract");
const contractId = deploy.ret;
console.log("CONTRACT_ID", contractId);
const contract = new Contract(contractId);
const call = (fn, ...args) => contract.call(fn, ...args);
const addr = (kp) => new Address(kp.publicKey()).toScVal();
const u64 = (n) => nativeToScVal(BigInt(n), { type: "u64" });
const u32 = (n) => nativeToScVal(n, { type: "u32" });
const amounts = (list) => xdr.ScVal.scvVec(list.map((a) => nativeToScVal(a, { type: "i128" })));

// 3. Demo escrow #1: 25 + 35 XLM milestones, 10-minute stream, 30-day deadline
const deadline = Math.floor(Date.now() / 1000) + 30 * 86400;
const create = await submit(client, call("create",
  addr(client), addr(freelancer), addr(arbiter), new Address(XLM_SAC).toScVal(),
  amounts([25n * XLM, 35n * XLM]), u64(600), u64(deadline)), "create_escrow_1");
const escrowId = create.ret;

// 4. Approve milestone 0 -> stream starts
await submit(client, call("approve", u64(escrowId), u32(0)), "approve_milestone_0");

// 5. Wait, then freelancer claims the vested slice
console.log("waiting 90s for the stream to vest…");
await new Promise((r) => setTimeout(r, 90_000));
await submit(freelancer, call("claim", u64(escrowId), u32(0)), "claim_vested");

// 6. Escrow #2 settled by arbiter dispute split (70% freelancer / 30% client)
const create2 = await submit(client, call("create",
  addr(client), addr(freelancer), addr(arbiter), new Address(XLM_SAC).toScVal(),
  amounts([10n * XLM]), u64(600), u64(deadline)), "create_escrow_2");
await submit(arbiter, call("dispute_split", u64(create2.ret), u32(0), u32(7000)), "dispute_split_70_30");

console.log(JSON.stringify({ contractId, wasmHash, escrowId: String(escrowId) }));
