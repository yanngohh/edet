// E2E signature smoke: sign a transaction with the primitive the browser
// client uses (noble ed25519) over a digest fetched from the node this harness
// started — a wallet computes its own (`src/lib/txdigest.ts`); this script
// holds no member's secret — and submit it to a node with signature verification
// ON. Proves noble ↔ dalek agreement end to end, and pins the envelope digest
// (chain id + nonce + validity window) against a golden vector taken from the
// Rust reference implementation.
//
//   node scripts/e2e-sign.mjs [baseUrl]
//
// Exits 0 when the golden digest matches, the signed tx queues AND commits,
// and a forged one is refused.

import * as ed from '@noble/ed25519';
import { sha512 } from '@noble/hashes/sha2';

import { entropyToMnemonic, mnemonicToSeedSync } from '@scure/bip39';
import { wordlist } from '@scure/bip39/wordlists/english';

ed.etc.sha512Sync = (...m) => sha512(ed.etc.concatBytes(...m));

// Founder secrets derive from the published dev recovery phrases
// (entropy [id+1; 16]) — the same derivation the app's restore flow uses.
const devSecret = (id) =>
  mnemonicToSeedSync(entropyToMnemonic(new Uint8Array(16).fill((id + 1) & 0xff), wordlist)).slice(0, 32);

const base = process.argv[2] ?? 'http://127.0.0.1:7501';

const hexToBytes = (hex) => Uint8Array.from(hex.match(/.{2}/g).map((b) => parseInt(b, 16)));

async function post(path, body) {
  const res = await fetch(`${base}${path}`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw new Error(`${path}: ${res.status}`);
  return res.json();
}

// Member 0 buys from member 1: both sign, and the purchase books what the
// community covers of it, or an IOU.
const tx = { Sale: { seller: { Member: 1 }, buyer: { Member: 0 }, amount: 25.0, maturity_epochs: 30, arb: null } };

// Every envelope needs a fresh, unpredictable nonce (CSPRNG — never
// Math.random, exactly like `ui/wallet/src/lib/crypto.ts::randomNonce`) and a
// validity window. The window is read off the node's OWN current epoch,
// never a hardcoded absolute one — mirrors `ui/wallet/src/lib/submit.ts::
// defaultNotAfterEpoch` exactly, and for the same reason: this binary runs
// on wall-clock time (`Config::wall_clock`), so its epoch is already far
// past 0 by the time this script connects, and a small fixed window would
// be expired (ET-TX-002) before it's ever submitted.
//
// NOTE on the window's value: a wall-clock node's `begin_block` (`state.rs`)
// advances the epoch to `min(epoch_at(now_secs), self.epoch +
// MAX_EPOCH_ADVANCE_PER_BLOCK)` (the structural cap on epoch-closing work),
// and the cap is RELATIVE TO WHATEVER `self.epoch` ALREADY IS at the moment
// of the call — not to the last COMMITTED epoch. That matters here because
// `begin_block` is currently invoked TWICE for a one-transaction block on
// both the path this script exercises and the real commit path:
// `check_tx`'s dry run (`serve/views.rs::check_tx`) calls it explicitly
// before handing off to `edet_state::apply`, which calls it AGAIN
// internally (`state/src/apply.rs`, first line) — and `Replica::
// apply_block_to` (`replica.rs`) has the identical shape on commit. Two
// calls from a fresh genesis (committed epoch 0) each apply the cap
// relative to their own starting point, so the epoch lands at
// `min(epoch_at(now), 2 * MAX_EPOCH_ADVANCE_PER_BLOCK)`, not
// `MAX_EPOCH_ADVANCE_PER_BLOCK` — this script predicts the ACTUAL landing
// spot, not the single-call formula `lib/submit.ts::defaultNotAfterEpoch`
// documents (that one is correct for its own case: a long-lived cluster
// whose committed epoch already tracks real time, where a second call is a
// no-op because the first already reached `now`). If `check_tx`'s redundant
// call is ever removed, this reverts to a single cap and the multiplier
// below drops from 2 to 1 — a stale prediction fails LOUDLY (a rejected
// dry-run) rather than silently, so drift here cannot hide a real envelope
// bug.
const randomNonce = () => Array.from(crypto.getRandomValues(new Uint8Array(16)));
const nonce = randomNonce();
const EPOCH_SECS = 86_400; // edet_kernel::constants::EPOCH_SECS
const EPOCH_OFFSET_SECS = 600; // edet_kernel::constants::EPOCH_OFFSET_SECS (`epoch_at`)
const MAX_EPOCH_ADVANCE_PER_BLOCK = 10_000; // edet_kernel::constants::MAX_EPOCH_ADVANCE_PER_BLOCK
const { epoch: committedEpoch } = await (await fetch(`${base}/network`)).json();
const realEpoch = Math.floor((Date.now() / 1000 - EPOCH_OFFSET_SECS) / EPOCH_SECS);
const landingEpoch = Math.min(realEpoch, committedEpoch + 2 * MAX_EPOCH_ADVANCE_PER_BLOCK);
const notAfterEpoch = landingEpoch + 15; // mid-window margin, well clear of both bounds

// 0. Golden-vector cross-pin: the SAME fixed (chain_id, tx, nonce,
// window) must always digest to the SAME bytes. GOLDEN_DIGEST is what the
// wallet's own encoder (`ui/wallet/src/lib/txdigest.ts`) computes for exactly
// this vector, and that encoder is pinned to the normative Rust implementation
// (`crates/node/src/block.rs::tx_digest`) by `just tx-digest-check`. This
// script holds no member's secret and asks the node for the digest, so what
// it pins is the NODE's own answer for a fixed input, catching a drift in
// `tx_digest`'s byte layout (a field reordering, a domain-tag change, ...) the
// moment this script next runs, rather than as a signature the node silently
// rejects. Assumes the target node runs the dev/testnet genesis
// (`DEV_CHAIN_ID`, "edet-dev") — true for every harness this script is
// documented to run against.
const GOLDEN_TX = { Sale: { seller: { Member: 1 }, buyer: { Member: 0 }, amount: 25.0, maturity_epochs: 30, arb: null } };
const GOLDEN_NONCE = new Array(16).fill(0);
const GOLDEN_NOT_AFTER_EPOCH = 30;
const GOLDEN_DIGEST = 'ca3dd4175a189c57ff200152362b4b2525f4863bca517cdfb1a0475ab53443a8';
{
  const { digest } = await post('/tx/digest', { tx: GOLDEN_TX, nonce: GOLDEN_NONCE, not_after_epoch: GOLDEN_NOT_AFTER_EPOCH });
  if (digest !== GOLDEN_DIGEST) {
    throw new Error(`tx_digest drifted from the pinned golden vector: got ${digest}, want ${GOLDEN_DIGEST}`);
  }
}

// 1. Digest from the node, signatures from noble — the UI's exact write path.
const { digest } = await post('/tx/digest', { tx, nonce, not_after_epoch: notAfterEpoch });
const signers = [];
const signatures = [];
for (const id of [0, 1]) {
  const secret = devSecret(id);
  signers.push(Array.from(ed.getPublicKey(secret)));
  signatures.push(Array.from(ed.sign(hexToBytes(digest), secret)));
}

const envelope = { tx, nonce, not_after_epoch: notAfterEpoch, signers, signatures };

const check = await post('/tx/check', envelope);
if (!check.ok) throw new Error(`check rejected: ${check.code}`);

const good = await post('/tx', envelope);
if (!good.queued) throw new Error('properly signed tx was NOT queued — noble/dalek mismatch?');

// 2. A forged submission (signature bytes flipped) must be refused.
const forged = signatures.map((s) => { const c = s.slice(); c[0] ^= 0xff; return c; });
const bad = await post('/tx', { ...envelope, signatures: forged });
if (bad.queued) throw new Error('FORGED tx was accepted!');
// And named as the screen that refused it: the signature, nothing else.
if (bad.refused !== 'ET-SIG-001') throw new Error(`forged tx refused as ${bad.refused}, not as a signature`);

// 3. Wait for the commit.
for (let i = 0; i < 20; i++) {
  await new Promise((r) => setTimeout(r, 300));
  const contracts = await (await fetch(`${base}/contracts`)).json();
  if (contracts.length > 0) {
    console.log('ok: signed tx committed as contract', contracts[0].id, '| forged tx refused');
    process.exit(0);
  }
}
throw new Error('signed tx queued but never committed');
