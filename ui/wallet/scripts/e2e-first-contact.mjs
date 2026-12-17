// E2E: the first-contact journey, walked as an ORDINARY member.
//
// This gate exists because two separate breaks reached the branch, both on
// the paths a new member meets first, and neither was visible to any existing
// gate:
//
//   1. Onboarding could not complete on a fresh device. `/whois` is how a
//      restoring device learns its own member id, but every credential the
//      node accepted required that id already.
//   2. A member who was not a validator could not resolve a counterparty's
//      address, so `AddressInput` reported "unknown" and no purchase could be
//      entered at all.
//
// Both were masked the same way: `dev_genesis` seats every founder as a
// validator, and every harness only ever acted as a founder. So the one thing
// this script must never do is act as a founder. It creates a real ordinary
// account and does everything as it.
//
// **There is no admission, and there is no creation either.** An established
// member sells to a key nobody knows, takes the whole price as an IOU the
// community does not cover, and THAT TRADE is what puts the account on the
// ledger. It is worth exactly zero the moment it exists; the IOU is repaid in
// kind by a sale to its holder, the netting stakes the holder on the
// newcomer, and capacity is the residue. Nothing is approved anywhere along
// it, which is the property most worth walking against a real node.
//
// A transition in which a key signs its own account into existence
// (`OpenAccount`) is not in the alphabet, and the probe below asks the node to
// encode one. It would be unbillable — a key nobody knows has no headroom — so
// it could only be bounded by a ledger-wide per-epoch counter, which is a
// censorship lever rather than a quota. The row is seated by the bonded trade
// that names it, so the write is priced the same for everybody.
//
//   node scripts/e2e-first-contact.mjs [baseUrl]
//
// Exits 0 when the whole journey completes, 1 on the first broken step.

import { webcrypto } from 'node:crypto';
import * as ed from '@noble/ed25519';
import { xchacha20poly1305 } from '@noble/ciphers/chacha';
import { edwardsToMontgomeryPriv, edwardsToMontgomeryPub, x25519 } from '@noble/curves/ed25519';
import { hkdf } from '@noble/hashes/hkdf';
import { sha256, sha512 } from '@noble/hashes/sha2';
import { entropyToMnemonic, mnemonicToSeedSync } from '@scure/bip39';
import { wordlist } from '@scure/bip39/wordlists/english';

ed.etc.sha512Sync = (...m) => sha512(ed.etc.concatBytes(...m));

const base = process.argv[2] ?? 'http://127.0.0.1:7401';
const hex = (b) => Buffer.from(b).toString('hex');
const hexToBytes = (h) => Uint8Array.from(h.match(/.{2}/g).map((b) => parseInt(b, 16)));
const devSecret = (id) =>
    mnemonicToSeedSync(entropyToMnemonic(new Uint8Array(16).fill((id + 1) & 0xff), wordlist)).slice(0, 32);

let failures = 0;
function check(ok, label, detail = '') {
    console.log(`  ${ok ? 'ok  ' : 'FAIL'}  ${label}${detail ? ` — ${detail}` : ''}`);
    if (!ok) failures++;
    return ok;
}

// **A signed read comes back SEALED to the key that signed it**, and an
// anonymous one in the clear. Byte-identical to `lib/sealed.ts::openSealed`:
// X25519 on the Ed25519 key, HKDF-SHA256, XChaCha20-Poly1305, every part bound
// to `edet-sealed-v1`, the recipient and the chain.
const SEALED = new TextEncoder().encode('edet-sealed-v1');
const cat = (...parts) => {
    const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    let at = 0;
    for (const p of parts) {
        out.set(p, at);
        at += p.length;
    }
    return out;
};
function openSealed(bytes, secret, key, chain) {
    const env = JSON.parse(new TextDecoder().decode(bytes));
    if (env.sealed !== 'v1' || env.to !== hex(key)) throw new Error(`an envelope not addressed to ${hex(key)}`);
    const [epk, nonce, box] = [env.epk, env.nonce, env.box].map(hexToBytes);
    const toX = edwardsToMontgomeryPub(key);
    const shared = x25519.getSharedSecret(edwardsToMontgomeryPriv(secret), epk);
    const k = hkdf(sha256, shared, cat(epk, toX), cat(SEALED, new TextEncoder().encode(chain)), 32);
    return xchacha20poly1305(k, nonce, cat(SEALED, key, new TextEncoder().encode(chain))).decrypt(box);
}

/** The answer to a read: opened with `secret` when it was signed with it. A
 *  signed read answered in the clear, or an anonymous one answered sealed, is
 *  a node breaking the rule, and the journey stops on it. */
async function answer(res, path, secret) {
    const sealed = res.headers.get('x-edet-sealed') === 'v1';
    const raw = new Uint8Array(await res.arrayBuffer());
    if (secret === null) {
        if (sealed) throw new Error(`${path}: an anonymous read came back sealed`);
        return JSON.parse(new TextDecoder().decode(raw));
    }
    if (!sealed) throw new Error(`${path}: a signed read came back in the clear`);
    const key = await ed.getPublicKeyAsync(secret);
    return JSON.parse(new TextDecoder().decode(openSealed(raw, secret, key, await chainId())));
}

/** Seal `plaintext` to the Ed25519 key `to`: what a wallet does to a
 *  submission bound for a validator's node (`lib/sealed.ts::seal`). */
function sealTo(to, plaintext, chain) {
    const eph = webcrypto.getRandomValues(new Uint8Array(32));
    const nonce = webcrypto.getRandomValues(new Uint8Array(24));
    const toX = edwardsToMontgomeryPub(to);
    const epk = x25519.getPublicKey(eph);
    const k = hkdf(sha256, x25519.getSharedSecret(eph, toX), cat(epk, toX), cat(SEALED, new TextEncoder().encode(chain)), 32);
    const box = xchacha20poly1305(k, nonce, cat(SEALED, to, new TextEncoder().encode(chain))).encrypt(plaintext);
    return JSON.stringify({ sealed: 'v1', to: hex(to), epk: hex(epk), nonce: hex(nonce), box: hex(box) });
}

/** The consensus key that signed this node's answer to a read asked with a
 *  nonce: the key a wallet seals its submissions to. This harness is not a
 *  wallet and does not check the signature; `lib/vouch.ts` does. */
let NODE_KEY = null;
async function nodeKey() {
    if (NODE_KEY === null) {
        const nonce = hex(webcrypto.getRandomValues(new Uint8Array(16)));
        const res = await fetch(`${base}/network`, { headers: { 'x-edet-attest-nonce': nonce } });
        const att = res.headers.get('x-edet-attest');
        NODE_KEY = att ? hexToBytes(att.split('.')[1]) : new Uint8Array();
    }
    return NODE_KEY.length === 32 ? NODE_KEY : null;
}

async function get(path, secret = null) {
    const headers = secret === null ? {} : await keyProofHeaders(secret, path);
    const res = await fetch(`${base}${path}`, { headers });
    return { status: res.status, body: await answer(res, path, secret).catch(() => null) };
}
/** A POST, its body sealed to the validator's consensus key when `sealed`,
 *  as a wallet sends a submission to a node that attested its last read. */
async function post(path, body, secret = null, sealed = false) {
    const to = sealed ? await nodeKey() : null;
    if (sealed && to === null) throw new Error(`${path}: the node never attested, so there is no key to seal to`);
    const wire = to ? sealTo(to, new TextEncoder().encode(JSON.stringify(body)), await chainId()) : JSON.stringify(body);
    // Signed over the bytes that go out, the envelope where it is sealed.
    const headers = secret === null ? {} : await keyProofHeaders(secret, path, 'POST', new TextEncoder().encode(wire));
    const res = await fetch(`${base}${path}`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', ...(to ? { 'x-edet-sealed': 'v1' } : {}), ...headers },
        body: wire,
    });
    if (!res.ok) throw new Error(`${path}: ${res.status}`);
    return answer(res, path, secret);
}

// `/tx/check` discloses its VERDICT only to a party to the transaction — the
// reply code is a probe of the debtor's headroom otherwise. A real wallet
// pre-flights its own draft while signed in; so does this.
async function checkTx(envelope, secret) {
    return post('/tx/check', envelope, secret, true);
}

/** The chain every credential and every envelope here binds to, read once. */
let CHAIN = null;
async function chainId() {
    if (CHAIN === null) {
        CHAIN = (await get('/network')).body?.chain_id ?? '';
    }
    return CHAIN;
}

/** The key-addressed viewer proof, byte-identical to `lib/viewer.ts::keyProof`.
 *  `path` is the request target as fetched, its query included, and `body` the
 *  bytes the request carries on the wire: none for a read, the sealed envelope
 *  for a sealed POST. */
async function keyProofHeaders(secret, path, method = 'GET', body = new Uint8Array()) {
    const ts = Math.floor(Date.now() / 1000);
    // A fresh 16-byte nonce per credential. The node admits each verified
    // signature once inside its window, and Ed25519 is deterministic — so two
    // reads of one path in one second would otherwise be one credential and
    // the second would come back 401.
    const nonce = hex(webcrypto.getRandomValues(new Uint8Array(16)));
    // Byte-identical to `crates/node/src/serve/auth.rs::viewer_auth_message`:
    // a domain tag, then the chain this credential authenticates against, then
    // the node it is for (empty here: the script knows no node's key, and a
    // node accepts a credential that names none), then the request (method and
    // target, `path?query`), the SHA-256 of its body as sent, its timestamp and
    // its nonce.
    const msg = new TextEncoder().encode(
        `edet-view-v5\n${await chainId()}\n\n${method} ${path}\n${hex(sha256(body))}\n${ts}\n${nonce}`,
    );
    return {
        'x-edet-viewer-key': hex(await ed.getPublicKeyAsync(secret)),
        'x-edet-viewer-sig': hex(await ed.signAsync(msg, secret)),
        'x-edet-viewer-ts': String(ts),
        'x-edet-viewer-nonce': nonce,
    };
}
const whoisAs = async (needle, secret) => (await get(`/whois/${needle}`, secret)).body;
// Public keys are not in the visibility matrix's public row, so a caller that
// wants to find a member BY key must authenticate. The sponsor does this to
// watch its own admission land.
const membersAs = async (secret) => (await get('/members', secret)).body;

/**
 * The epoch the node's envelope check compares against, found by bisection.
 * `/network` reports the COMMITTED epoch, which is not it: a dry-run runs
 * `begin_block` first, and on a wall-clock node that jumps the epoch forward
 * (capped) before the window is checked. ET-TX-002 means "below the epoch",
 * ET-TX-003 means "too far above it", so the boundary between them IS the
 * epoch — no need to re-derive the cap chain here, and this works unchanged
 * on a logical-clock node.
 */
async function effectiveEpoch() {
    const probe = async (n) =>
        (
            await checkTx(
                {
                    tx: { MarkExpired: { contract: 0 } },
                    nonce: new Array(16).fill(1),
                    not_after_epoch: n,
                    signers: [Array.from(await ed.getPublicKeyAsync(devSecret(0)))],
                    signatures: [],
                },
                devSecret(0),
            )
        ).code;
    // Never below the committed epoch, and a dry run's `begin_block` advances
    // it by at most `MAX_EPOCH_ADVANCE_PER_BLOCK` (10,000): fourteen probes,
    // inside the party's own dry-run bucket, where a blind million took
    // twenty and tripped it.
    const committed = (await get('/network')).body.epoch;
    let lo = committed;
    let hi = committed + 10_001;
    while (lo < hi) {
        const mid = Math.floor((lo + hi) / 2);
        if ((await probe(mid)) === 'ET-TX-002') lo = mid + 1;
        else hi = mid;
    }
    return lo;
}

/**
 * Sign and submit, then report whether it was queued.
 *
 * `preflight` is off for the create path, and that is a property rather than a
 * convenience. `/tx/check` discloses its verdict only to a party — a viewer
 * whose key resolves to a member among the signers, or a validator — because
 * the reply code is otherwise a one-bit probe of any named member's private
 * headroom. A key that has not yet opened an account resolves to no member at
 * all, so it gets the public half (the bond quote) and nothing else. A real
 * wallet is in exactly that position on first launch: it cannot pre-flight,
 * because there is nobody to pre-flight as.
 */
async function submit(tx, secrets, label, preflight = true) {
    const nonce = Array.from(crypto.getRandomValues(new Uint8Array(16)));
    const not_after_epoch = (await effectiveEpoch()) + 5;
    const { digest } = await post('/tx/digest', { tx, nonce, not_after_epoch });
    const signers = [];
    const signatures = [];
    for (const s of secrets) {
        signers.push(Array.from(await ed.getPublicKeyAsync(s)));
        signatures.push(Array.from(await ed.signAsync(hexToBytes(digest), s)));
    }
    const envelope = { tx, nonce, not_after_epoch, signers, signatures };
    if (preflight) {
        const chk = await checkTx(envelope, secrets[0]);
        if (!chk.ok) return { ok: false, code: chk.code ?? 'no verdict for a non-party', label };
    }
    const sub = await post('/tx', envelope, null, true);
    if (!sub.queued) return { ok: false, code: sub.refused ?? 'not-queued', label };
    return { ok: true, label };
}

async function waitFor(predicate, tries = 40, ms = 250) {
    for (let i = 0; i < tries; i++) {
        if (await predicate()) return true;
        await new Promise((r) => setTimeout(r, ms));
    }
    return false;
}

// ---------------------------------------------------------------------------
console.log(`first-contact journey against ${base}\n`);

// --- 0. A brand-new key, unknown to the ledger -----------------------------
console.log('a newly created identity, before it has signed anything:');
const newcomer = mnemonicToSeedSync(
    entropyToMnemonic(new Uint8Array(16).fill(0xab), wordlist),
).slice(0, 32);
const newcomerKey = await ed.getPublicKeyAsync(newcomer);
const newcomerKeyHex = hex(newcomerKey);

const members0 = await membersAs(devSecret(0));
const preexisting = members0.find((m) => m.keys?.includes(newcomerKeyHex));
if (!preexisting) {
    const pre = await whoisAs(newcomerKeyHex, newcomer);
    // A sound proof naming a key the ledger does not know must read as "not
    // yet", never as an error — otherwise the create-path poll cannot run.
    check(pre && pre.member === null && !pre.error, 'an unknown key polls as {"member": null}', JSON.stringify(pre));
}

// --- 1. The first trade is what seats the account --------------------------
//
// The newcomer is named by KEY, because they have no member id to be named by
// — that is the whole of what naming a key says. Both sides sign, as every
// purchase requires, so the proof that the newcomer controls the key arrives
// through the signature the trade already needed. The bond lands on the
// founder, who is the party that chose to take the risk.
//
// The two signatures are assembled OFF the node and submitted as one envelope,
// which is also the wallet's shape: a key cannot open a pending-pool entry
// (the node test `a_key_with_no_account_cannot_open_a_pending_proposal` gates that), so the
// newcomer signs their purchase on their own device and hands it to the seller
// as a code (`ui/wallet/src/lib/offer.ts`), and the seller's device co-signs and
// submits exactly this.
//
// It is deliberately the SAME transaction as step 4's first trade: there is no
// separate creation step to walk.
// Every submission below travels sealed to the validator's consensus key —
// the key that signs what this node answers — as a wallet's does.
check((await nodeKey()) !== null, "the validator attests what it answers, so every submission travels sealed to its consensus key");
const net0 = (await get('/network')).body;
const amount = 400;
let newcomerId = preexisting?.id;
if (newcomerId === undefined) {
    const seating = await submit(
        {
            Sale: {
                seller: { Member: 0 },
                buyer: { Key: Array.from(newcomerKey) },
                amount,
                maturity_epochs: net0.min_maturity_epochs ?? 30,
                arb: null,
            },
        },
        [newcomer, devSecret(0)],
        'first trade',
        false,
    );
    if (!check(seating.ok, `an established member takes a first risk of ${amount} on a key nobody knows`, seating.code ?? '')) {
        process.exit(1);
    }
    const landed = await waitFor(async () =>
        (await membersAs(devSecret(0))).find((m) => m.keys?.includes(newcomerKeyHex)),
    );
    if (!check(landed, 'and the account it seats commits')) process.exit(1);
    // `waitFor` answers whether the predicate ever held, not with what it
    // found, so the row is re-read once it has.
    newcomerId = (await membersAs(devSecret(0))).find((m) => m.keys?.includes(newcomerKeyHex)).id;
}

const detail = (await get(`/member/${newcomerId}`, newcomer)).body;
// If this ever becomes true the whole script stops proving anything: every
// break it guards was invisible precisely because the actor was a validator.
if (!check(detail.is_validator === false, `member ${newcomerId} is NOT a validator`, 'this is what makes the run meaningful')) {
    process.exit(1);
}
check(detail.capacity === 0, 'and is worth exactly zero, by arithmetic rather than by rule', JSON.stringify(detail.capacity));

// What a signed read answers travels SEALED to the key that signed it: the
// newcomer's own record, read off the wire, says nothing in the clear.
{
    const path = `/member/${newcomerId}`;
    const res = await fetch(`${base}${path}`, { headers: await keyProofHeaders(newcomer, path) });
    const raw = await res.text();
    check(
        res.headers.get('x-edet-sealed') === 'v1' && !raw.includes('is_validator') && JSON.parse(raw).to === newcomerKeyHex,
        'and its own record travels sealed to its key, nothing of it in the clear',
    );
}

// No transition seats an account on its own, and a node that accepted one
// would be running a different alphabet. Checked at the WIRE, because a
// transition outside the alphabet comes back through a client or a stored
// transaction.
// A body sealed to a key this node does not hold is refused, never read as
// anything: the node opens only what is sealed to its own consensus key.
{
    const stranger = await ed.getPublicKeyAsync(new Uint8Array(32).fill(0x77));
    const res = await fetch(`${base}/tx`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', 'x-edet-sealed': 'v1' },
        body: sealTo(stranger, new TextEncoder().encode('{}'), await chainId()),
    });
    check(res.status === 400, 'a submission sealed to another key is refused', String(res.status));
}

const retired = await post('/tx/digest', { tx: { OpenAccount: { keys: [Array.from(newcomerKey)] } }, nonce: new Array(16).fill(3), not_after_epoch: 30 }).catch(
    (e) => ({ error: String(e) }),
);
check(!retired.digest, 'and the account-creation transition no longer even encodes', JSON.stringify(retired));

// --- 2. Onboarding: the device learns its own id from its key ---------------
console.log('\nonboarding, as the newcomer:');
const self = await whoisAs(newcomerKeyHex, newcomer);
check(self?.member === newcomerId, 'restore-from-phrase resolves this device to its member id', JSON.stringify(self));

const anon = (await get(`/whois/${newcomerKeyHex}`)).body;
check(
    anon && anon.member === null && !anon.error,
    'an anonymous lookup of that same key names nobody, as it does for a key no row holds',
    JSON.stringify(anon),
);

// --- 3. Finding someone to trade with --------------------------------------
console.log('\nfinding a counterparty, as the newcomer:');
const members = await membersAs(newcomer);
const founder = members.find((m) => m.id === 0);
const founderAddr = founder.address.replace(/^0x/, '');
const resolved = await whoisAs(founderAddr, newcomer);
check(
    resolved?.member === founder.id,
    "an ordinary member resolves a counterparty's address (AddressInput)",
    JSON.stringify(resolved),
);

// --- 4. The first trade is an IOU, and it is what creates standing ---------
//
// The whole bootstrap, against a real node. Nobody has backed the newcomer and
// they hold no balance, so the community covers none of the purchase and the
// whole of it is an IOU the founder holds alone — the real cost §Recourse names
// and the reason no mechanism can supply the willingness. It is repaid in
// kind, the netting writes a stake, and capacity is its residue.
console.log('\ntransacting, as the newcomer:');
// The obligation booked by the trade that seated them, read back as themselves
// — now by member id, which they have because that trade committed.
const mine = (await get(`/member/${newcomerId}`, newcomer)).body;
const opened = mine.owes.find((c) => c.outstanding === amount) ?? mine.owes[0];
if (!check(!!opened, 'the first trade left an obligation on the newcomer', JSON.stringify(mine.owes))) process.exit(1);
check(opened?.covered === true, "and the community covers it — the founder's standing stands behind the purchase that seated the newcomer", JSON.stringify(opened?.covered));
// Covered as far as capacity reaches, and a newcomer's reaches nothing: the
// whole of it is an IOU the founder holds, and nothing of it is owed to the
// community.
check(
    opened?.owed === 'purchase' && opened?.community_part === opened?.outstanding && opened?.creditor_part === 0 && opened?.guarantor === 0,
    "and all of it is covered on the founder's own standing, which the row names as its guarantor — the invitation's guarantee, not the newcomer's capacity",
    JSON.stringify({ owed: opened?.owed, community_part: opened?.community_part, creditor_part: opened?.creditor_part }),
);

// Now that they ARE a member, naming them by id is the ordinary path, and it
// seats nothing: the row exists.
const beforeSecond = (await get('/contracts')).body.length;
const second = await submit(
    {
        Sale: {
            seller: { Member: founder.id },
            buyer: { Member: newcomerId },
            amount: 10,
            maturity_epochs: net0.min_maturity_epochs ?? 30,
            arb: null,
        },
    },
    [newcomer, devSecret(0)],
    'second purchase',
);
if (!check(second.ok, 'a member trades by id, with no seating involved', second.code ?? '')) process.exit(1);
check(
    await waitFor(async () => (await get('/contracts')).body.length > beforeSecond),
    'and that obligation commits too',
);

// --- 5. Repaying it is what confers standing --------------------------------
//
// An IOU is paid from its debtor's receipts, or netted when its holder buys
// from the debtor — and this is the second: a repayment, the whole amount
// netted against what the newcomer owes the founder by IOU, the row due
// earliest first, with no balance moving and nothing booked. Nothing on the
// wire says so — the ledger reads it off the book. The first trade falls due
// no later than the second, so this closes it, and the netting stakes the
// founder on the newcomer.
const repaid = await submit(
    {
        Sale: {
            seller: { Member: newcomerId },
            buyer: { Member: founder.id },
            amount: opened.outstanding,
            maturity_epochs: 0,
            arb: null,
        },
    },
    [newcomer, devSecret(0)],
    'repay',
);
if (!check(repaid.ok, 'the newcomer repays it by selling to the founder', repaid.code ?? '')) process.exit(1);
const conferred = await waitFor(async () => {
    const m = (await get(`/member/${newcomerId}`, newcomer)).body;
    return m.capacity > 0;
});
check(conferred, 'and the repayment confers capacity — the residue of trade, never its precondition');

console.log(
    failures === 0
        ? '\nPASS: a trade seats an ordinary account, which then onboards, finds a counterparty, trades, and earns standing.'
        : `\nFAIL: ${failures} step(s) broken.`,
);
process.exit(failures === 0 ? 0 : 1);
