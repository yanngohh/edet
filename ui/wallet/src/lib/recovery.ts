/**
 * **A frozen ledger is recovered on the seed's word, signed on the seed
 * members' own devices.**
 *
 * A chain whose validators lost a third of their voting power for good commits
 * nothing more, so no vote on it can seat new ones. The recovery founds a NEW
 * chain id from the last certified state under a new validator set, by an
 * off-chain ceremony (`edet-node genesis recover`) that copies the state and
 * never edits it. What authorises it is the seed: whoever runs it publishes a
 * REQUEST code naming the old chain, the block and its commitment, the new
 * chain, the new set (each validator's consensus key and power) and its
 * fingerprint, and the day; each seed member's wallet
 * checks it, signs it with the member key, and hands back an ASSENT code the
 * member sends out of band. The tool counts the assents against the live roll
 * and every node of the new chain checks them again at boot.
 *
 * So this file is a wallet's half of a digest the node pins too, like
 * `attest.ts`: the DIGEST is computed here from the request's own fields,
 * never taken from the code, and the codes are read all or nothing, since a
 * half-read request is one the member did not see. Pure functions, one store
 * that persists nothing (the request lives while the page does, and a re-scan
 * brings it back) and one that persists what this device signed
 * (`signedRecoveries`), so a second request for a state already assented to
 * says so before it is signed.
 */
import { get, writable } from 'svelte/store';
import { sha256 } from '@noble/hashes/sha2';

import { lsGet, lsSet } from '../common/safeStorage';
import { concat, lenPrefixed, setFingerprint, u64le, type SetMember } from './attest';
import { bytesToHex, derivePublicKey, hexToBytes, signDigest } from './crypto';

/** The domain every recovery assent is signed under, apart from every vote,
 *  transaction and attestation. */
export const RECOVERY_DOMAIN = 'edet-recovery-v1';

/** What a request code names, read whole. Hex is lowercase. */
export interface RecoveryRequest {
    /** The frozen chain. */
    from: string;
    /** The last certified block, whose state is copied. */
    height: number;
    /** That state's commitment, 64 hex. */
    appHash: string;
    /** The new chain. */
    to: string;
    /** The new validator set's fingerprint (`attest.ts::setFingerprint`), 64 hex. */
    fingerprint: string;
    /** The new validator set itself, each consensus key (64 hex) with its
     *  power, sorted by key: what the fingerprint is recomputed from
     *  (`decodeRecoverySet`), so a seed member sees who the set it signs for
     *  gives the power to. */
    set: SetMember[];
    /** The calendar day the request is dated (`kernel::constants::epoch_at`). */
    day: number;
}

/** What an assent code carries back to whoever runs the recovery. */
export interface RecoveryAssent {
    member: number;
    /** The member key that signed, 64 hex. */
    keyHex: string;
    /** Ed25519 over the recovery digest, 128 hex. */
    sigHex: string;
    to: string;
}

const REQUEST_PREFIX = 'edet://recovery?';
const ASSENT_PREFIX = 'edet://recovery-assent?';
const REQUEST_FIELDS = ['f', 'h', 'a', 't', 'v', 'd', 's'];

// ------------------------------------------------------------ the set ------

const B64URL = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_';

/** RFC 4648 base64url, no padding. */
function b64url(bytes: Uint8Array): string {
    let out = '';
    for (let i = 0; i < bytes.length; i += 3) {
        const n = (bytes[i] << 16) | ((bytes[i + 1] ?? 0) << 8) | (bytes[i + 2] ?? 0);
        const chars = bytes.length - i >= 3 ? 4 : bytes.length - i + 1;
        for (let c = 0; c < chars; c++) out += B64URL[(n >> (18 - 6 * c)) & 63];
    }
    return out;
}

/** `b64url` read back, or null for anything it would not have written: a
 *  character outside the alphabet, padding, a length no byte count gives, or
 *  bits past the last byte that are not zero. */
function unb64url(text: string): Uint8Array | null {
    if (text.length % 4 === 1) return null;
    const out: number[] = [];
    let acc = 0;
    let bits = 0;
    for (const ch of text) {
        const v = B64URL.indexOf(ch);
        if (v < 0) return null;
        acc = (acc << 6) | v;
        bits += 6;
        if (bits >= 8) {
            bits -= 8;
            out.push((acc >> bits) & 0xff);
            acc &= (1 << bits) - 1;
        }
    }
    return acc === 0 ? Uint8Array.from(out) : null;
}

/**
 * **The most validators a request's set may name and still travel as one QR
 * the scanner reads**: measured on the longest request, every power at the
 * ledger's ceiling, at error-correction level L (`qr-decode.test.ts`); the node
 * says the same number (`attest.rs::RECOVERY_QR_VALIDATORS`). Above it the
 * code is pasted.
 */
export const RECOVERY_QR_VALIDATORS = 51;

/** The largest power a set entry carries: what a double holds exactly. */
const MAX_SET_POWER = Number.MAX_SAFE_INTEGER;

/**
 * **The new set as a request code carries it** (`s=`): each validator, in
 * ascending order of its consensus key, as the key's 32 bytes and then its
 * power as unsigned LEB128, the whole in base64url without padding. Written
 * byte for byte as `crates/node/src/attest.rs::encode_recovery_set` writes it.
 */
export function encodeRecoverySet(set: SetMember[]): string {
    const sorted = [...set].sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
    const bytes: number[] = [];
    for (const m of sorted) {
        bytes.push(...hexToBytes(m.key));
        let p = m.power;
        while (p >= 0x80) {
            bytes.push((p % 0x80) | 0x80);
            p = Math.floor(p / 0x80);
        }
        bytes.push(p);
    }
    return b64url(Uint8Array.from(bytes));
}

/**
 * `encodeRecoverySet` read back, or null for anything it would not have
 * written: an entry cut short, a power of nothing, past `MAX_SET_POWER` or not
 * in its shortest form, keys not strictly ascending (a key twice among them),
 * or no entry at all. One set, one spelling: what is recomputed against the
 * fingerprint is what was shown.
 */
export function decodeRecoverySet(text: string): SetMember[] | null {
    const bytes = unb64url(text);
    if (bytes === null || bytes.length === 0) return null;
    const set: SetMember[] = [];
    let at = 0;
    while (at < bytes.length) {
        if (at + 32 > bytes.length) return null;
        const key = bytesToHex(bytes.slice(at, at + 32));
        at += 32;
        let power = 0;
        let scale = 1;
        for (let n = 0; ; n++) {
            if (at >= bytes.length || n >= 8) return null;
            const b = bytes[at++];
            power += (b & 0x7f) * scale;
            scale *= 0x80;
            if ((b & 0x80) === 0) {
                if (b === 0 && n > 0) return null;
                break;
            }
        }
        if (power <= 0 || power > MAX_SET_POWER) return null;
        if (set.length > 0 && !(set[set.length - 1].key < key)) return null;
        set.push({ key, power });
    }
    return set;
}
const ASSENT_FIELDS = ['m', 'k', 's', 't'];

/**
 * **The digest a seed member signs**: `sha256(domain ‖ from ‖ height ‖ app
 * hash ‖ to ‖ fingerprint ‖ day ‖ member)`, every string length-prefixed and
 * every integer `u64le`, laid out as `attestDigest` is. The member id is
 * inside it, so an assent counts for the member that signed it and no other.
 */
export function recoveryDigest(
    from: string,
    height: number,
    appHash: Uint8Array,
    to: string,
    fingerprint: Uint8Array,
    day: number,
    member: number,
): Uint8Array {
    const enc = new TextEncoder();
    return sha256(
        concat([
            enc.encode(RECOVERY_DOMAIN),
            lenPrefixed(enc.encode(from)),
            u64le(height),
            appHash,
            lenPrefixed(enc.encode(to)),
            fingerprint,
            u64le(day),
            u64le(member),
        ]),
    );
}

/** `recoveryDigest` of a request, for `member`. */
export function requestDigest(req: RecoveryRequest, member: number): Uint8Array {
    return recoveryDigest(req.from, req.height, hexToBytes(req.appHash), req.to, hexToBytes(req.fingerprint), req.day, member);
}

/** A chain id as `networks.ts::parseNetworkCode` bounds one. */
function chainIdOk(s: string | null): s is string {
    return s !== null && s.length > 0 && s.length <= 64 && !/[\s\u0000-\u001f]/.test(s);
}

/** A non-negative integer in its one decimal spelling, and one a double holds. */
function count(s: string | null): number | null {
    if (s === null || !/^(0|[1-9]\d*)$/.test(s)) return null;
    const n = Number(s);
    return Number.isSafeInteger(n) ? n : null;
}

function hex(s: string | null, bytes: number): string | null {
    if (s === null) return null;
    const lower = s.toLowerCase();
    return new RegExp(`^[0-9a-f]{${bytes * 2}}$`).test(lower) ? lower : null;
}

/**
 * The query of a code with exactly these fields, each once, or null: a field
 * this wallet cannot read, or one named twice, makes the code one it cannot
 * check, and a code is read whole or not at all.
 */
function fieldsOf(text: string, prefix: string, names: string[]): URLSearchParams | null {
    const raw = text.trim();
    if (!raw.startsWith(prefix)) return null;
    const q = new URLSearchParams(raw.slice(prefix.length));
    const seen = [...q.keys()];
    if (seen.length !== names.length || new Set(seen).size !== seen.length) return null;
    return seen.every((k) => names.includes(k)) ? q : null;
}

/** `edet://recovery?f=…&h=…&a=…&t=…&v=…&d=…&s=…`, the request whoever runs the recovery publishes. */
export function buildRecoveryRequest(req: RecoveryRequest): string {
    const q = new URLSearchParams();
    q.set('f', req.from);
    q.set('h', String(req.height));
    q.set('a', req.appHash.toLowerCase());
    q.set('t', req.to);
    q.set('v', req.fingerprint.toLowerCase());
    q.set('d', String(req.day));
    q.set('s', encodeRecoverySet(req.set));
    return `${REQUEST_PREFIX}${q.toString()}`;
}

/**
 * A request code read back, or `null` for anything else: another scheme, a
 * field missing, unreadable or repeated, a field it does not name, a request
 * to found a chain as itself, or **a set that does not hash to the
 * fingerprint the code names**: the fingerprint is what the assent signs, so
 * the set shown must be the one it commits to, recomputed here as
 * `crates/state/src/attest.rs::set_fingerprint` computes it.
 */
export function parseRecoveryRequest(text: string): RecoveryRequest | null {
    const q = fieldsOf(text, REQUEST_PREFIX, REQUEST_FIELDS);
    if (!q) return null;
    const from = q.get('f');
    const to = q.get('t');
    const height = count(q.get('h'));
    const day = count(q.get('d'));
    const appHash = hex(q.get('a'), 32);
    const fingerprint = hex(q.get('v'), 32);
    const set = decodeRecoverySet(q.get('s') ?? '');
    if (!chainIdOk(from) || !chainIdOk(to) || from === to) return null;
    if (height === null || day === null || appHash === null || fingerprint === null || set === null) return null;
    if (setFingerprint(set) !== fingerprint) return null;
    return { from, height, appHash, to, fingerprint, set, day };
}


/** `edet://recovery-assent?m=…&k=…&s=…&t=…`, what a seed member sends back. */
export function buildAssentCode(member: number, keyHex: string, sigHex: string, to: string): string {
    const q = new URLSearchParams();
    q.set('m', String(member));
    q.set('k', keyHex.toLowerCase());
    q.set('s', sigHex.toLowerCase());
    q.set('t', to);
    return `${ASSENT_PREFIX}${q.toString()}`;
}

/** An assent code read back, or `null`, on the request code's terms. */
export function parseAssentCode(text: string): RecoveryAssent | null {
    const q = fieldsOf(text, ASSENT_PREFIX, ASSENT_FIELDS);
    if (!q) return null;
    const member = count(q.get('m'));
    const keyHex = hex(q.get('k'), 32);
    const sigHex = hex(q.get('s'), 64);
    const to = q.get('t');
    if (member === null || keyHex === null || sigHex === null || !chainIdOk(to)) return null;
    return { member, keyHex, sigHex, to };
}

/**
 * **Sign a request as `member`**: the digest is computed here from the
 * request's fields, signed with the member's secret as a transaction's digest
 * is, and handed back as the assent code. Nothing is kept here: what a device
 * signed is recorded by `guarded.ts::signRecoveryAssent`.
 */
export function signAssent(req: RecoveryRequest, member: number, secret: Uint8Array): string {
    const sig = signDigest(requestDigest(req, member), secret);
    return buildAssentCode(member, bytesToHex(derivePublicKey(secret)), bytesToHex(sig), req.to);
}

// --------------------------------------------- what this device signed -----

/** A request this device signed for a member: the state it re-founds (the
 *  chain, the block and its commitment), and what it re-founds it as (the new
 *  chain and the set's fingerprint). */
export interface SignedRecovery {
    member: number;
    from: string;
    height: number;
    appHash: string;
    to: string;
    fingerprint: string;
}

const SIGNED_KEY = 'edet-recoveries-signed';

/** The most requests kept: a device signs a handful in its life, and the
 *  oldest go first. */
const MAX_SIGNED = 64;

function loadSigned(): SignedRecovery[] {
    try {
        const parsed = JSON.parse(lsGet(SIGNED_KEY) ?? 'null');
        if (!Array.isArray(parsed)) return [];
        return parsed.filter(
            (s): s is SignedRecovery =>
                !!s &&
                Number.isSafeInteger(s.member) &&
                typeof s.from === 'string' &&
                Number.isSafeInteger(s.height) &&
                typeof s.appHash === 'string' &&
                typeof s.to === 'string' &&
                typeof s.fingerprint === 'string',
        );
    } catch {
        return [];
    }
}

/** **Every recovery request this device signed**, kept for good: a seed member
 *  whose assent is out cannot take it back, and two re-foundings of one state
 *  split the community, so the wallet remembers which it assented to
 *  (`earlierAssent`). */
export const signedRecoveries = writable<SignedRecovery[]>(loadSigned());
signedRecoveries.subscribe((list) => {
    lsSet(SIGNED_KEY, JSON.stringify(list));
});

/** Remember that `member` signed `req`; the same request again changes nothing. */
export function rememberAssent(req: RecoveryRequest, member: number): void {
    const entry: SignedRecovery = {
        member,
        from: req.from,
        height: req.height,
        appHash: req.appHash.toLowerCase(),
        to: req.to,
        fingerprint: req.fingerprint.toLowerCase(),
    };
    signedRecoveries.update((list) => {
        const same = (s: SignedRecovery) =>
            s.member === entry.member &&
            s.from === entry.from &&
            s.height === entry.height &&
            s.appHash === entry.appHash &&
            s.to === entry.to &&
            s.fingerprint === entry.fingerprint;
        return list.some(same) ? list : [...list, entry].slice(-MAX_SIGNED);
    });
}

/**
 * **The request `member` already assented to for the state `req` re-founds**,
 * when it re-founds it as another chain or under another validator set, or
 * null. The same state (chain, block, commitment) re-founded twice is two
 * chains each taking the seed members who signed it; a notice, never a
 * refusal, since a first re-founding that never started is a reason to sign a
 * second.
 */
export function earlierAssent(
    req: RecoveryRequest,
    member: number | null,
    signed: readonly SignedRecovery[] = get(signedRecoveries),
): SignedRecovery | null {
    if (member === null) return null;
    return (
        signed.find(
            (s) =>
                s.member === member &&
                s.from === req.from &&
                s.height === req.height &&
                s.appHash === req.appHash.toLowerCase() &&
                (s.to !== req.to || s.fingerprint !== req.fingerprint.toLowerCase()),
        ) ?? null
    );
}

// ------------------------------------------------------------- verdict -----

/** The block a ledger's validators serve as their last, as `/head` says it. */
export interface RecoveryHead {
    height: number;
    /** Lowercase hex. */
    appHash: string;
}

/**
 * `/head`'s block and commitment as one comparable string, or null for a body
 * that does not carry both: what `vouch.ts::confirmedRead` compares across
 * the validators' nodes.
 */
export function headFigures(body: any): string | null {
    if (!body || typeof body !== 'object' || body.error !== undefined) return null;
    const { height, app_hash } = body;
    if (typeof height !== 'number' || !Number.isSafeInteger(height) || height < 0) return null;
    if (typeof app_hash !== 'string' || !/^[0-9a-f]{64}$/i.test(app_hash)) return null;
    return `${height}:${app_hash.toLowerCase()}`;
}

/** `headFigures` read back. */
export function headOf(figures: string | null): RecoveryHead | null {
    const m = figures === null ? null : /^(\d+):([0-9a-f]{64})$/.exec(figures);
    return m ? { height: Number(m[1]), appHash: m[2] } : null;
}

/**
 * **What the validators say of the state a request names**, from the block
 * and commitment validators holding more than a third of the power signed
 * (`head`, null when nothing was) and the height their answers were read at
 * (`reference`, `attest.ts::referenceHeight`: the highest that validators
 * holding more than a third signed at or above, null when too few answered).
 *
 * `contradicted` when they signed another block or commitment, **or when the
 * reference is past the request's block**: a group above a third holds an
 * honest validator, so the ledger committed past it — it may still be
 * running — whatever single value one class of them signed. Read off the
 * value alone, three of six validators at the block and one each at the next
 * three confirmed a ledger that had moved on, and validators split between
 * two later blocks on a running one confirmed nothing and read as merely
 * unconfirmed. `confirmed` when the request's block and commitment were signed
 * and nothing past it was; `unconfirmed` otherwise: too few answered, or no
 * usable set.
 */
export function headClass(
    req: RecoveryRequest,
    head: RecoveryHead | null,
    reference: number | null,
): 'confirmed' | 'unconfirmed' | 'contradicted' {
    if (reference !== null && reference > req.height) return 'contradicted';
    if (head === null) return 'unconfirmed';
    return head.height === req.height && head.appHash === req.appHash.toLowerCase() ? 'confirmed' : 'contradicted';
}

/**
 * **What one declared node served as the last block**, as the card lists it:
 * its address, the block and commitment its validator signed (null where no
 * answer carried a signature that verified, or the body was not a head), the
 * height it signed at, and whether that validator's key is in the set this
 * device knows (a key outside it counts nothing toward any verdict).
 */
export interface NodeHead {
    url: string;
    head: RecoveryHead | null;
    at: number | null;
    inSet: boolean;
}

/**
 * **Whether one node's answer agrees with a request**: `contradicts` where its
 * validator signed another block or commitment, or signed past the request's
 * block — the answers that make a card read `contradicted` (`headClass`);
 * `agrees` where it signed the request's block and commitment; `uncounted`
 * where it signed nothing this device counts. A member told by whoever runs
 * the recovery that the ledger stopped at the request's block reads which
 * nodes say otherwise here, and can read again without them.
 */
export function nodeHeadClass(req: RecoveryRequest, n: NodeHead): 'agrees' | 'contradicts' | 'uncounted' {
    if (n.head === null || !n.inSet) return 'uncounted';
    if (n.at !== null && n.at > req.height) return 'contradicts';
    return n.head.height === req.height && n.head.appHash === req.appHash.toLowerCase() ? 'agrees' : 'contradicts';
}

/** What the card decides from. */
export interface RecoveryContext {
    /** The chain this wallet is declared on, or null with none declared. */
    chainId: string | null;
    /** Today's calendar day on this device's clock (`calendarDay`). */
    today: number;
    /** The member this device acts as, or null. */
    me: number | null;
    /** Its declared seed, off its own `/member/<me>` detail; null unknown. */
    mySeed: number | null;
    /** The block and commitment the validators confirmed, or null. */
    head: RecoveryHead | null;
    /** The height their answers were read at, or null (`headClass`). */
    reference: number | null;
    /** The highest height this device ever saw validators holding more than a
     *  third of the power confirm on this ledger, however long ago and whatever
     *  set confirmed it (`vouch.ts::lastConfirmedHeight`), or null. */
    lastSeen: number | null;
}

/**
 * Why the card may or may not sign, the first that holds in this order:
 * `another-ledger` (the request recovers a chain this wallet is not on),
 * `future` (dated a day not come yet), `not-seed` (only a seed member's
 * signature counts), `moved-on` (this device last saw the ledger confirmed
 * past the block the request names: never signed, whatever the nodes answer
 * now, so a set aged out and a frozen ledger's silence cannot make a running
 * ledger's old block signable), `contradicted` (never signed), `unconfirmed`
 * (signable after the warning the card says), `confirmed` (signable).
 */
export type RecoveryVerdict =
    | 'another-ledger'
    | 'future'
    | 'not-seed'
    | 'moved-on'
    | 'contradicted'
    | 'unconfirmed'
    | 'confirmed';

export function recoveryVerdict(req: RecoveryRequest, ctx: RecoveryContext): RecoveryVerdict {
    if (ctx.chainId === null || req.from !== ctx.chainId) return 'another-ledger';
    if (req.day > ctx.today) return 'future';
    if (ctx.me === null || ctx.mySeed === null || !(ctx.mySeed > 0)) return 'not-seed';
    if (ctx.lastSeen !== null && ctx.lastSeen > req.height) return 'moved-on';
    return headClass(req, ctx.head, ctx.reference);
}

/** Whether a verdict lets the member sign. */
export function signable(v: RecoveryVerdict): boolean {
    return v === 'confirmed' || v === 'unconfirmed';
}

/** The calendar day `nowMs` falls on (`kernel::constants::epoch_at`), with the
 *  day's length and offset `/network` serves (`epoch.ts`). */
export function calendarDay(nowMs: number, secs: number, offsetSecs: number): number {
    return Math.floor((Math.floor(nowMs / 1000) - offsetSecs) / secs);
}

/** The request on screen. Session only, never persisted: the card lives while
 *  the page does, and a re-scan brings it back. */
export const recoveryRequest = writable<RecoveryRequest | null>(null);
