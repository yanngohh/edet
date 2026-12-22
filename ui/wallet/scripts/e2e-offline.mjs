// E2E: a seated member's purchase made while no node answers.
//
// The wallet lets two members trade with no node in reach (`src/lib/offline.ts`,
// `src/lib/pass.ts`, `src/lib/cosigned.ts`): while a node answers, the buyer's
// device reads its member's pass (`GET /pass/:id`); offline, the buyer signs
// the purchase as a code, naming itself by its key, with its offline terms —
// the pass's epoch and the stretch of its count it claims, from the pass's top
// as far as the cover it expects and no further than the pass's ceiling — and
// shows the pass beside it; the seller's device checks the pass against the
// validator set, recomputes the digest itself, co-signs and keeps the
// envelope; and whichever of the two reaches a node first sends it, asking
// the ledger first how it books it. Everything that path rests on is a
// property of the ledger and the node, not of the wallet, and this walks each
// against a real engine node:
//
//   1. an account's address is the one its key derives on this chain — the
//      mapping a device's record of named accounts reads a buyer's key by,
//      offline (`named.ts::namedByKey`);
//   2. the node signs its member a pass, on the member's own read, whose bytes
//      parse as `pass.ts::parsePass` reads them, signed over their digest by
//      a validator the set names with more than a third of the power, naming
//      the member, its key, and a ceiling no lower than its top;
//   3. a digest computed on the device over a purchase carrying its offline
//      terms, against the epoch last read and a window ending no later than
//      30 epochs past the pass's, is the one the ledger verifies;
//   4. a buyer named by the key of an account already seated buys AS that
//      account, and seats nobody;
//   5. the ledger's dry run books no more cover than the stretch claims, and
//      none for an empty stretch — an IOU from the start;
//   6. the same envelope sent a second time, by the other party, is already
//      there: refused at the door, booked once, and its outcome reads booked.
//
// Between the last read and the send, neither device asks a node anything:
// the script counts its requests across that stretch.
//
// Like `e2e-first-contact.mjs`, it never acts as an ordinary member through a
// founder: the buyer is an account a trade seats here (or, where this chain
// already holds it, that account), and it is checked not to be a validator.
//
//   node scripts/e2e-offline.mjs [baseUrl]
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

// The wallet's own digest, not a copy of it.
import { NOT_AFTER_WINDOW_EPOCHS, toHex, txDigestLocal } from '../src/lib/txdigest.ts';

ed.etc.sha512Sync = (...m) => sha512(ed.etc.concatBytes(...m));

const base = process.argv[2] ?? 'http://127.0.0.1:7598';
const hex = (b) => Buffer.from(b).toString('hex');
const hexToBytes = (h) => Uint8Array.from(h.match(/.{2}/g).map((b) => parseInt(b, 16)));
const seedOf = (fill) => mnemonicToSeedSync(entropyToMnemonic(new Uint8Array(16).fill(fill), wordlist)).slice(0, 32);
const devSecret = (id) => seedOf((id + 1) & 0xff);

// Every request this script makes, counted: the stretch with no node in
// reach must make none.
let requests = 0;
const fetchOnce = globalThis.fetch;
globalThis.fetch = (...args) => {
    requests++;
    return fetchOnce(...args);
};

let failures = 0;
function check(ok, label, detail = '') {
    console.log(`  ${ok ? 'ok  ' : 'FAIL'}  ${label}${detail ? ` — ${detail}` : ''}`);
    if (!ok) failures++;
    return ok;
}

// ---------------------------------------------------------------- wire ------
// Byte-identical to `e2e-first-contact.mjs`, which says what each is for.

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
function sealTo(to, plaintext, chain) {
    const eph = webcrypto.getRandomValues(new Uint8Array(32));
    const nonce = webcrypto.getRandomValues(new Uint8Array(24));
    const toX = edwardsToMontgomeryPub(to);
    const epk = x25519.getPublicKey(eph);
    const k = hkdf(sha256, x25519.getSharedSecret(eph, toX), cat(epk, toX), cat(SEALED, new TextEncoder().encode(chain)), 32);
    const box = xchacha20poly1305(k, nonce, cat(SEALED, to, new TextEncoder().encode(chain))).encrypt(plaintext);
    return JSON.stringify({ sealed: 'v1', to: hex(to), epk: hex(epk), nonce: hex(nonce), box: hex(box) });
}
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
async function post(path, body, secret = null, sealed = false) {
    const to = sealed ? await nodeKey() : null;
    if (sealed && to === null) throw new Error(`${path}: the node never attested, so there is no key to seal to`);
    const wire = to ? sealTo(to, new TextEncoder().encode(JSON.stringify(body)), await chainId()) : JSON.stringify(body);
    const headers = secret === null ? {} : await keyProofHeaders(secret, path, 'POST', new TextEncoder().encode(wire));
    const res = await fetch(`${base}${path}`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', ...(to ? { 'x-edet-sealed': 'v1' } : {}), ...headers },
        body: wire,
    });
    if (!res.ok) throw new Error(`${path}: ${res.status}`);
    return answer(res, path, secret);
}
let CHAIN = null;
async function chainId() {
    if (CHAIN === null) CHAIN = (await get('/network')).body?.chain_id ?? '';
    return CHAIN;
}
async function keyProofHeaders(secret, path, method = 'GET', body = new Uint8Array()) {
    const ts = Math.floor(Date.now() / 1000);
    const nonce = hex(webcrypto.getRandomValues(new Uint8Array(16)));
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
async function waitFor(predicate, tries = 40, ms = 250) {
    for (let i = 0; i < tries; i++) {
        if (await predicate()) return true;
        await new Promise((r) => setTimeout(r, ms));
    }
    return false;
}

/** `invite.ts::addressOfKey`, which `state::accounts::address_of` pins. */
function addressOf(chain, keyHex) {
    const c = new TextEncoder().encode(chain);
    const key = hexToBytes(keyHex);
    const tag = new TextEncoder().encode('edet-addr-v4');
    const pre = new Uint8Array(tag.length + 8 + c.length + 8 + key.length);
    const view = new DataView(pre.buffer);
    let at = 0;
    pre.set(tag, at);
    at += tag.length;
    view.setBigUint64(at, BigInt(c.length), false);
    at += 8;
    pre.set(c, at);
    at += c.length;
    view.setBigUint64(at, BigInt(key.length), false);
    at += 8;
    pre.set(key, at);
    return `0x${hex(sha256(pre).slice(0, 20))}`;
}

/** Sign `tx` on this machine, every signer's digest computed here, and send
 *  it sealed, as a device does. */
async function signAndSend(tx, secrets, notAfter) {
    const nonce = Array.from(webcrypto.getRandomValues(new Uint8Array(16)));
    const digest = txDigestLocal(await chainId(), tx, nonce, notAfter);
    const signers = [];
    const signatures = [];
    for (const s of secrets) {
        signers.push(Array.from(await ed.getPublicKeyAsync(s)));
        signatures.push(Array.from(await ed.signAsync(digest, s)));
    }
    return post('/tx', { tx, nonce, not_after_epoch: notAfter, signers, signatures }, null, true);
}

const membersNow = async () => (await get('/members')).body ?? [];

/** `pass.ts::parsePass`, the layout `crates/node/src/pass.rs` writes. */
function parsePass(bytes) {
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const domain = new TextDecoder().decode(bytes.slice(0, 12));
    if (domain !== 'edet-pass-v1') return null;
    let at = 12;
    const u64 = () => {
        const v = view.getBigUint64(at, true);
        at += 8;
        return v;
    };
    const chainLen = Number(u64());
    const chainId = new TextDecoder().decode(bytes.slice(at, at + chainLen));
    at += chainLen;
    const member = u64();
    const count = Number(u64());
    const keys = [];
    for (let i = 0; i < count; i++) {
        keys.push(hex(bytes.slice(at, at + 32)));
        at += 32;
    }
    const [readEpoch, goodUntil, top, ceiling] = [u64(), u64(), u64(), u64()];
    if (at !== bytes.length) return null;
    return { chainId, member: Number(member), keys, readEpoch: Number(readEpoch), goodUntil: Number(goodUntil), top: Number(top), ceiling: Number(ceiling) };
}
/** Minor units in one unit of account (`repay.ts::MINOR`). */
const MINOR = 100;
/** `count::OFFLINE_WINDOW_EPOCHS`. */
const OFFLINE_WINDOW_EPOCHS = 30;
/** The rows `secret`'s account is a party to, as it reads them. */
const contractsOf = async (secret) => (await get('/contracts', secret)).body ?? [];

// ---------------------------------------------------------------------------
console.log(`offline purchase journey against ${base}\n`);

const founder = devSecret(0);
const founderKey = await ed.getPublicKeyAsync(founder);
const net0 = (await get('/network')).body;
const chain = net0?.chain_id;
if (!check(typeof chain === 'string' && chain !== '', 'the node names its chain', JSON.stringify(net0?.chain_id))) process.exit(1);
check((await nodeKey()) !== null, 'the validator attests what it answers, so every submission travels sealed');

// --- 1. A seated, ordinary member ------------------------------------------
console.log('\na seated member to buy, and the address its key derives:');
const founderRow = (await membersNow()).find((m) => m.id === 0);
check(founderRow?.address === addressOf(chain, hex(founderKey)), "the seller's account is at the address its key derives", founderRow?.address);

let buyer = seedOf(0xcd);
let buyerKey = await ed.getPublicKeyAsync(buyer);
let buyerRow = (await membersNow()).find((m) => m.address === addressOf(chain, hex(buyerKey)));
if (!buyerRow) {
    const seated = await signAndSend(
        {
            Sale: {
                seller: { Member: 0 },
                buyer: { Key: Array.from(buyerKey) },
                amount: 100,
                maturity_epochs: net0.min_maturity_epochs ?? 30,
                arb: null,
            },
        },
        [founder, buyer],
        net0.epoch + NOT_AFTER_WINDOW_EPOCHS,
    );
    if (seated.queued) {
        await waitFor(async () => (await membersNow()).some((m) => m.address === addressOf(chain, hex(buyerKey))));
    } else {
        // The founder may have no seat left after the first-contact journey;
        // the account it seated is as ordinary a member as this one.
        console.log(`  note  no seat for a second newcomer (${seated.refused}); buying as the first-contact journey's account`);
        buyer = seedOf(0xab);
        buyerKey = await ed.getPublicKeyAsync(buyer);
    }
    buyerRow = (await membersNow()).find((m) => m.address === addressOf(chain, hex(buyerKey)));
}
if (!check(!!buyerRow, "the buyer's account is seated, at the address its key derives", buyerRow?.address)) process.exit(1);
const buyerId = buyerRow.id;
// A listing row does not say; the account's own record, read as itself, does.
const buyerDetail = (await get(`/member/${buyerId}`, buyer)).body;
if (!check(buyerDetail?.is_validator === false, `member ${buyerId} is NOT a validator`, 'an ordinary member is what the offline path is for')) {
    process.exit(1);
}

// --- 2. The pass, read while a node answers ---------------------------------
console.log("\nthe buyer's device reads its pass while a node answers:");
const passRead = (await get(`/pass/${buyerId}`, buyer)).body;
if (!check(typeof passRead?.pass === 'string', 'the node signs the member a pass on its own read', JSON.stringify(passRead))) process.exit(1);
const passBytes = hexToBytes(passRead.pass);
const pass = parsePass(passBytes);
if (!check(pass !== null, "its bytes parse as the wallet's verifier reads them")) process.exit(1);
check(pass.chainId === chain && pass.member === buyerId && pass.keys.includes(hex(buyerKey)), 'naming this chain, the member and the key it signs with', JSON.stringify({ chain: pass.chainId, member: pass.member }));
check(pass.goodUntil > pass.readEpoch && pass.ceiling >= pass.top, 'good past the epoch it was read at, its ceiling no lower than its top', JSON.stringify(pass));
const validators = (await get('/network/validators')).body?.validators ?? [];
const total = validators.reduce((n, v) => n + v.power, 0);
const signerPower = validators.find((v) => v.consensus_key === passRead.key)?.power ?? 0;
check(signerPower * 3 > total, 'signed by a validator the set names with more than a third of the power', `${signerPower} of ${total}`);
check(
    await ed.verifyAsync(hexToBytes(passRead.signature), sha256(passBytes), hexToBytes(passRead.key)),
    'over the digest of its bytes',
);

// --- 3. The last read, then no node ----------------------------------------
console.log('\nno node answers: each device works from what it last read, and asks nothing:');
const lastRead = (await get('/network')).body;
const membersBefore = (await membersNow()).length;
const rowsBefore = (await contractsOf(buyer)).filter((c) => c.debtor === buyerId).length;
const asked = requests;

// The buyer's device: the purchase, naming itself by its key, as a code does,
// dated from the epoch last read, with the stretch of its count from the
// pass's top as far as the amount, no further than the pass's ceiling, and
// no panel (`RecordTrade.svelte`, `pass.ts::stretchFor`).
const amount = 25;
const lo = pass.top;
const hi = Math.min(pass.ceiling, lo + amount * MINOR);
const offlineSale = (passEpoch, from, to) => ({
    Sale: {
        seller: { Member: 0 },
        buyer: { Key: Array.from(buyerKey) },
        amount,
        maturity_epochs: Math.max(1, lastRead.min_maturity_epochs ?? 30),
        arb: null,
        offline: { pass_epoch: passEpoch, stretch: { lo: from, hi: to } },
    },
});
const sale = offlineSale(pass.readEpoch, lo, hi);
const nonce = Array.from(webcrypto.getRandomValues(new Uint8Array(16)));
const notAfter = Math.min(lastRead.epoch + NOT_AFTER_WINDOW_EPOCHS, pass.readEpoch + OFFLINE_WINDOW_EPOCHS);
const buyerDigest = txDigestLocal(chain, sale, nonce, notAfter);
const code = { sale: JSON.parse(JSON.stringify(sale)), nonce: [...nonce], notAfter, buyerKey: hex(buyerKey), signature: Array.from(await ed.signAsync(buyerDigest, buyer)) };

// The seller's device, from the code alone: the pass checked as
// `pass.ts::standOnPass` checks it (the set and the power were read while a
// node answered), the digest recomputed, the buyer's signature checked over
// it, and its own beside it. Kept whole.
check(
    pass.readEpoch === code.sale.Sale.offline.pass_epoch && lastRead.epoch <= pass.goodUntil && pass.keys.includes(code.buyerKey),
    "the seller's device stands on the pass: the epoch the purchase names, not past its end, the key that signed",
);
check(code.sale.Sale.arb === null && code.notAfter <= pass.readEpoch + OFFLINE_WINDOW_EPOCHS, 'no panel, and a window ending within 30 epochs of the pass');
const sellerDigest = txDigestLocal(chain, code.sale, code.nonce, code.notAfter);
check(toHex(sellerDigest) === toHex(buyerDigest), "the seller's device recomputes the very digest the buyer signed");
check(await ed.verifyAsync(Uint8Array.from(code.signature), sellerDigest, hexToBytes(code.buyerKey)), "and the buyer's signature verifies over it");
const envelope = {
    tx: code.sale,
    nonce: code.nonce,
    not_after_epoch: code.notAfter,
    signers: [Array.from(founderKey), Array.from(hexToBytes(code.buyerKey))],
    signatures: [Array.from(await ed.signAsync(sellerDigest, founder)), code.signature],
};
check(requests === asked, 'neither device asked a node anything to sign it', `${requests - asked} request(s)`);

// --- 4. A node answers: the seller's device asks how it books, then sends it
console.log('\na node answers again:');
// `submit.ts::sayHowBooked`: a dry run of the very envelope, as the seller.
const dry = await post('/tx/check', envelope, founder, true).catch((e) => ({ error: String(e) }));
check(
    dry?.ok === true && typeof dry.booked?.covered === 'number' && dry.booked.covered * MINOR <= hi - lo + 1e-6,
    'the dry run books no more cover than the stretch claims',
    JSON.stringify({ booked: dry?.booked, stretch: [lo, hi] }),
);
// An empty stretch, signed the same way but never sent: an IOU from the start.
{
    const empty = offlineSale(lastRead.epoch, hi, hi);
    const n2 = Array.from(webcrypto.getRandomValues(new Uint8Array(16)));
    const d2 = txDigestLocal(chain, empty, n2, notAfter);
    const env2 = {
        tx: empty,
        nonce: n2,
        // The pass's epoch is no later than the epoch last read, so this window
        // ends within 30 epochs of the empty stretch's epoch too.
        not_after_epoch: notAfter,
        signers: [Array.from(founderKey), Array.from(buyerKey)],
        signatures: [Array.from(await ed.signAsync(d2, founder)), Array.from(await ed.signAsync(d2, buyer))],
    };
    const dry2 = await post('/tx/check', env2, founder, true).catch((e) => ({ error: String(e) }));
    check(dry2?.ok === true && dry2.booked?.covered === 0, 'an empty stretch books no cover: an IOU from the start', JSON.stringify(dry2?.booked ?? dry2));
}
// A refusal that lifts by itself (rate, share, a full queue) is sent again a
// moment later, as the wallet's `sendWaiting` does.
const LATER = ['ET-ING-002', 'ET-ING-004', 'ET-ING-005'];
let sent = await post('/tx', envelope, null, true);
for (let i = 0; i < 10 && !sent.queued && LATER.includes(sent.refused); i++) {
    await new Promise((r) => setTimeout(r, 1_000));
    sent = await post('/tx', envelope, null, true);
}
if (!check(sent.queued === true, "the seller's device sends the envelope it kept", JSON.stringify(sent))) process.exit(1);
const booked = await waitFor(async () => (await get(`/tx/outcome/${toHex(buyerDigest)}`, buyer)).body?.status === 'ok', 40, 500);
if (!check(booked, 'and the ledger books it, by the digest both signed')) process.exit(1);
const mineNow = (await contractsOf(buyer)).filter((c) => c.debtor === buyerId);
const row = mineNow.at(-1);
check(mineNow.length === rowsBefore + 1, "on the buyer's account", `${mineNow.length - rowsBefore} new row(s)`);
check(row?.creditor === 0 && row?.original === amount, 'as its purchase from the seller, for the amount signed', JSON.stringify({ creditor: row?.creditor, original: row?.original }));
check((row?.community_part ?? 0) * MINOR <= hi - lo + 1e-6, 'covered no further than its stretch', JSON.stringify({ covered: row?.community_part, stretch: [lo, hi] }));
check((await membersNow()).length === membersBefore, 'and a key that names a seated account seats nobody');

// --- 5. The buyer's device sends the same envelope --------------------------
console.log('\nthe other party sends the same envelope:');
const again = await post('/tx', envelope, null, true);
check(again.queued === false && again.refused === 'ET-ING-003', 'the node already has it, and says so', JSON.stringify(again));
const outcome = (await get(`/tx/outcome/${toHex(buyerDigest)}`, buyer)).body;
check(outcome?.status === 'ok', "the buyer's device reads it booked, by the digest it signed", JSON.stringify(outcome));
// A few blocks later the ledger still holds it once.
await new Promise((r) => setTimeout(r, 3_000));
const rowsAfter = (await contractsOf(buyer)).filter((c) => c.debtor === buyerId).length;
check(rowsAfter === rowsBefore + 1, 'and the ledger holds it once', `${rowsAfter - rowsBefore} row(s)`);
const later = (await get(`/tx/outcome/${toHex(buyerDigest)}`, founder)).body;
check(later?.status === 'ok', "the seller's device reads the same outcome", JSON.stringify(later));

console.log(
    failures === 0
        ? '\nPASS: a purchase signed with no node in reach, on its pass, books once, as the seated member\'s, covered no further than its stretch, whoever sends it.'
        : `\nFAIL: ${failures} step(s) broken.`,
);
process.exit(failures === 0 ? 0 : 1);
