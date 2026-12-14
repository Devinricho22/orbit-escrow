import {
  rpc,
  Contract,
  TransactionBuilder,
  Networks,
  BASE_FEE,
  nativeToScVal,
  scValToNative,
  Address,
  xdr,
} from "@stellar/stellar-sdk";
import {
  isConnected,
  requestAccess,
  signTransaction,
} from "@stellar/freighter-api";

// Deployed on Stellar testnet for Stellar Hacks: Full Orbit.
const CONTRACT_ID = "CCZFDREB24BRCJQSCKGGW66KWSI2K22CGLJIVBU3TYIMPUY2PDQ2BMNZ";
// Native XLM Stellar Asset Contract on testnet.
const XLM_SAC = "CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC";
const RPC_URL = "https://soroban-testnet.stellar.org";
const PASSPHRASE = Networks.TESTNET;
// Read-only simulations need a source account; this is the demo client
// account (testnet, Friendbot-funded). It never signs anything here.
const DEMO_SOURCE = "GC7PK2J7OKQ3R2BQ4R7IHB5APVBFDUFIIZ7TIN2FJMB3Y4B74AD4MGWB";

const server = new rpc.Server(RPC_URL);
const contract = new Contract(CONTRACT_ID);
const $ = (id) => document.getElementById(id);
let wallet = null;
let current = null; // { id, escrow }
let ticker = null;

const stroopsToXlm = (s) => (Number(BigInt(s)) / 1e7).toLocaleString(undefined, { maximumFractionDigits: 7 });
const short = (a) => (a && a.length > 14 ? `${a.slice(0, 6)}…${a.slice(-6)}` : a);

function setStatus(msg, kind = "") {
  const el = $("status");
  el.textContent = msg;
  el.className = kind;
}

async function simulate(fn, args) {
  const account = await server.getAccount(DEMO_SOURCE);
  const tx = new TransactionBuilder(account, { fee: BASE_FEE, networkPassphrase: PASSPHRASE })
    .addOperation(contract.call(fn, ...args))
    .setTimeout(30)
    .build();
  const sim = await server.simulateTransaction(tx);
  if (rpc.Api.isSimulationError(sim)) throw new Error(sim.error);
  return scValToNative(sim.result.retval);
}

function vested(escrow, m, nowSec) {
  if (!m.approved_at) return 0n;
  const payable = BigInt(m.amount) - BigInt(m.refunded);
  const stream = Number(escrow.stream_secs);
  if (stream === 0) return payable;
  const elapsed = Math.min(Math.max(nowSec - Number(m.approved_at), 0), stream);
  return (payable * BigInt(elapsed)) / BigInt(stream);
}

function milestoneState(escrow, m, nowSec) {
  const amount = BigInt(m.amount), claimed = BigInt(m.claimed), refunded = BigInt(m.refunded);
  if (refunded >= amount) return ["Refunded", ""];
  if (!m.approved_at) return ["Awaiting approval", ""];
  if (claimed + refunded >= amount) return ["Paid out", "done"];
  if (vested(escrow, m, nowSec) >= amount - refunded) return ["Fully vested", "done"];
  return ["Streaming", "live"];
}

function render() {
  if (!current) return;
  const { id, escrow } = current;
  const nowSec = Math.floor(Date.now() / 1000);
  const rows = escrow.milestones.map((m, i) => {
    const amount = BigInt(m.amount), claimed = BigInt(m.claimed), refunded = BigInt(m.refunded);
    const vest = vested(escrow, m, nowSec);
    const claimable = vest - claimed;
    const pct = amount === 0n ? 0 : Number(((claimed + claimable) * 10000n) / amount) / 100;
    const [label, cls] = milestoneState(escrow, m, nowSec);
    const mine = wallet && (wallet === escrow.client || wallet === escrow.freelancer);
    const action = !mine ? "" :
      wallet === escrow.client && !m.approved_at && refunded < amount
        ? `<button data-act="approve" data-i="${i}">Approve</button>`
        : wallet === escrow.freelancer && claimable > 0n
          ? `<button data-act="claim" data-i="${i}">Claim ${stroopsToXlm(claimable)} XLM</button>`
          : "";
    return `<div class="mile">
      <div class="mile-head"><b>Milestone ${i + 1} · ${stroopsToXlm(amount)} XLM</b>
      <span class="badge ${cls}">${label}</span></div>
      <div class="bar"><i style="width:${pct.toFixed(2)}%"></i></div>
      <div class="nums"><span>Claimed <b>${stroopsToXlm(claimed)}</b></span>
      <span>Claimable now <b>${stroopsToXlm(claimable)}</b></span>
      <span>Refunded <b>${stroopsToXlm(refunded)}</b></span>${action}</div>
    </div>`;
  }).join("");
  $("escrowView").innerHTML = `
    <div class="kv"><span>Escrow</span><b>#${id} · ${stroopsToXlm(escrow.total)} XLM locked</b></div>
    <div class="kv"><span>Client</span><b class="mono" title="${escrow.client}">${short(escrow.client)}</b></div>
    <div class="kv"><span>Freelancer</span><b class="mono" title="${escrow.freelancer}">${short(escrow.freelancer)}</b></div>
    <div class="kv"><span>Stream per milestone</span><b>${Number(escrow.stream_secs)}s</b></div>
    <div class="kv"><span>Refund deadline</span><b>${new Date(Number(escrow.deadline) * 1000).toLocaleString()}</b></div>
    ${rows}`;
  document.querySelectorAll("[data-act]").forEach((b) =>
    b.addEventListener("click", () => invoke(b.dataset.act, [nativeToScVal(BigInt(id), { type: "u64" }), nativeToScVal(Number(b.dataset.i), { type: "u32" })])));
}

async function loadEscrow() {
  const id = BigInt($("escrowId").value || "1");
  $("escrowView").innerHTML = "<p>Reading from testnet RPC…</p>";
  try {
    const escrow = await simulate("get", [nativeToScVal(id, { type: "u64" })]);
    current = { id, escrow };
    render();
    clearInterval(ticker);
    ticker = setInterval(render, 1000); // streams tick in real time
  } catch (e) {
    $("escrowView").innerHTML = `<p>Could not load escrow #${id}: ${e.message}</p>`;
  }
}

async function invoke(fn, args) {
  if (!wallet) return setStatus("Connect Freighter first.", "err");
  try {
    setStatus(`Preparing ${fn}…`);
    const account = await server.getAccount(wallet);
    let tx = new TransactionBuilder(account, { fee: BASE_FEE, networkPassphrase: PASSPHRASE })
      .addOperation(contract.call(fn, ...args))
      .setTimeout(120)
      .build();
    tx = await server.prepareTransaction(tx);
    const signed = await signTransaction(tx.toXDR(), { networkPassphrase: PASSPHRASE, address: wallet });
    if (signed.error) throw new Error(signed.error.message || "signing rejected");
    const sent = await server.sendTransaction(TransactionBuilder.fromXDR(signed.signedTxXdr, PASSPHRASE));
    if (sent.status === "ERROR") throw new Error(JSON.stringify(sent.errorResult));
    setStatus(`Submitted ${fn}: ${sent.hash}\nWaiting for confirmation…`);
    for (let i = 0; i < 30; i++) {
      await new Promise((r) => setTimeout(r, 2000));
      const got = await server.getTransaction(sent.hash);
      if (got.status === "SUCCESS") {
        const ret = got.returnValue ? scValToNative(got.returnValue) : null;
        setStatus(`${fn} confirmed ✓ tx ${sent.hash}${ret !== null ? `\nResult: ${ret}` : ""}`, "ok");
        if (fn === "create" && ret !== null) $("escrowId").value = String(ret);
        return loadEscrow();
      }
      if (got.status === "FAILED") throw new Error(`transaction failed: ${sent.hash}`);
    }
    setStatus(`Still pending: ${sent.hash}`, "err");
  } catch (e) {
    setStatus(`${fn} failed: ${e.message}`, "err");
  }
}

$("loadBtn").addEventListener("click", loadEscrow);
$("connectBtn").addEventListener("click", async () => {
  try {
    const conn = await isConnected();
    if (!conn.isConnected) return setStatus("Freighter not found — install it, switch to testnet, fund via Friendbot.", "err");
    const access = await requestAccess();
    if (access.error) throw new Error(access.error.message);
    wallet = access.address;
    $("walletAddr").textContent = short(wallet);
    $("walletAddr").title = wallet;
    $("createBtn").disabled = false;
    setStatus("Connected. Make sure Freighter is on testnet.", "ok");
    render();
  } catch (e) {
    setStatus(`Connect failed: ${e.message}`, "err");
  }
});
$("createBtn").addEventListener("click", () => {
  const freelancer = $("freelancer").value.trim();
  const amounts = $("amounts").value.split(",").map((s) => s.trim()).filter(Boolean)
    .map((s) => BigInt(Math.round(parseFloat(s) * 1e7)));
  if (!freelancer.startsWith("G") || amounts.length === 0 || amounts.some((a) => a <= 0n)) {
    return setStatus("Enter a freelancer G… address and positive XLM amounts.", "err");
  }
  const deadline = BigInt(Math.floor(Date.now() / 1000) + Number($("deadlineDays").value) * 86400);
  const amountsScVal = xdr.ScVal.scvVec(amounts.map((a) => nativeToScVal(a, { type: "i128" })));
  invoke("create", [
    new Address(wallet).toScVal(),
    new Address(freelancer).toScVal(),
    xdr.ScVal.scvVoid(), // arbiter: None
    new Address(XLM_SAC).toScVal(),
    amountsScVal,
    nativeToScVal(BigInt($("streamSecs").value || "0"), { type: "u64" }),
    nativeToScVal(deadline, { type: "u64" }),
  ]);
});

$("contractId").textContent = CONTRACT_ID;
$("explorerLink").href = `https://stellar.expert/explorer/testnet/contract/${CONTRACT_ID}`;
loadEscrow();
