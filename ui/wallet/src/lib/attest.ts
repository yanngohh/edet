/**
 * **A figure is believed when validators holding more than a third of the
 * voting power signed the same one.**
 *
 * Every read is one node's word, and comparing state roots cannot catch a node
 * that reports the true root beside a row of its own. So a validator's node,
 * asked with a nonce, signs its answer with the consensus key the ledger names
 * for it (`crates/node/src/attest.rs`, the normative side, pinned against this
 * file by `just attest-fixture-check`). Consensus already assumes fewer than a
 * third of the power is byzantine; so any group above a third holds an honest
 * validator, and the liars below it cannot assemble a false figure. A node can
 * still stay silent — then nothing is confirmed, and the wallet says so.
 *
 * Pure functions over bytes, like `proof.ts`: no stores, no network.
 */
import { sha256 } from '@noble/hashes/sha2';

import { bytesToHex, hexToBytes, verifyDigest } from './crypto';

const ATTEST_DOMAIN = new TextEncoder().encode('edet-attest-v1');
const VALSET_DOMAIN = new TextEncoder().encode('edet-valset-v1');

/** The request header carrying the nonce, and the response header. */
export const NONCE_HEADER = 'x-edet-attest-nonce';
export const ATTEST_HEADER = 'x-edet-attest';

/** An integer as the node's digests write one: eight bytes, little-endian. */
export function u64le(n: number | bigint): Uint8Array {
    const out = new Uint8Array(8);
    new DataView(out.buffer).setBigUint64(0, BigInt(n), true);
    return out;
}

/** The parts end to end. */
export function concat(parts: Uint8Array[]): Uint8Array {
    const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    let at = 0;
    for (const p of parts) {
        out.set(p, at);
        at += p.length;
    }
    return out;
}

/** A variable-length field: its length as `u64le`, then its bytes. */
export function lenPrefixed(bytes: Uint8Array): Uint8Array {
    return concat([u64le(bytes.length), bytes]);
}

/** `attest_digest` in `attest.rs`: that at a state no older than `height`,
 *  `method path` answered `body`, for the request that carried `nonce`. */
export function attestDigest(
    chain: string,
    height: number,
    method: string,
    path: string,
    nonce: Uint8Array,
    body: Uint8Array,
): Uint8Array {
    const enc = new TextEncoder();
    return sha256(
        concat([
            ATTEST_DOMAIN,
            lenPrefixed(enc.encode(chain)),
            u64le(height),
            lenPrefixed(enc.encode(method)),
            lenPrefixed(enc.encode(path)),
            nonce,
            sha256(body),
        ]),
    );
}

export interface SetMember {
    /** Consensus key, hex. */
    key: string;
    power: number;
}

/** `set_fingerprint` in `attest.rs`: every (key, power), sorted by key. */
export function setFingerprint(set: SetMember[]): string {
    const sorted = [...set].sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
    const parts: Uint8Array[] = [VALSET_DOMAIN, u64le(sorted.length)];
    for (const m of sorted) parts.push(hexToBytes(m.key), u64le(m.power));
    return bytesToHex(sha256(concat(parts)));
}

export interface Attestation {
    height: number;
    /** The signer's consensus key, hex. */
    key: string;
    sig: string;
}

/** `<height>.<key hex>.<sig hex>`, or null for anything else. */
export function parseAttestation(header: string | null): Attestation | null {
    if (!header) return null;
    const m = /^(\d+)\.([0-9a-f]{64})\.([0-9a-f]{128})$/.exec(header);
    if (!m) return null;
    const height = Number(m[1]);
    if (!Number.isSafeInteger(height)) return null;
    return { height, key: m[2], sig: m[3] };
}

/** Does `att` sign exactly this answer? Says nothing about WHO signed it:
 *  whether the key belongs to the set, and with what power, is the set's. */
export function verifyAttestation(
    chain: string,
    method: string,
    path: string,
    nonce: Uint8Array,
    body: Uint8Array,
    att: Attestation,
): boolean {
    try {
        const digest = attestDigest(chain, att.height, method, path, nonce, body);
        return verifyDigest(hexToBytes(att.sig), digest, hexToBytes(att.key));
    } catch {
        return false;
    }
}

/** One validator's verified answer, reduced to the value a decision reads. */
export interface Vouched<T> {
    key: string;
    height: number;
    value: T;
}

/** How far behind the vouched head an answer may be and still count: a node
 *  stuck at an old state answers honestly about a past the member is not in. */
export const HEIGHT_WINDOW = 10;

/**
 * The value validators holding MORE THAN `num/den` of the set's power vouched
 * for, or null. One vote per key; keys outside the set count nothing.
 *
 * The reference height is the highest one that validators holding more than
 * a third vouched at or above, so one liar signing a height from the future
 * cannot make every honest answer look stale; answers more than
 * `HEIGHT_WINDOW` below it are dropped, so an honest node stuck in the past
 * and a liar cannot together pass off the buyer as they stood before they
 * defaulted.
 */
export function quorumValue<T>(
    answers: Vouched<T>[],
    set: SetMember[],
    same: (a: T, b: T) => boolean,
    num = 1,
    den = 3,
): T | null {
    const power = new Map(set.map((m) => [m.key, m.power]));
    const total = set.reduce((n, m) => n + m.power, 0);
    if (total <= 0) return null;
    const counted = countedAnswers(answers, power);
    const reference = referenceOf(counted, power, total);
    if (reference === null) return null;
    const fresh = counted.filter((a) => a.height >= reference - HEIGHT_WINDOW);
    const classes: { value: T; power: number }[] = [];
    for (const a of fresh) {
        const c = classes.find((k) => same(k.value, a.value));
        if (c) c.power += power.get(a.key)!;
        else classes.push({ value: a.value, power: power.get(a.key)! });
    }
    // Two values each above a third can only mean honest nodes a few blocks
    // apart — or more than a third lying. Neither is a figure to act on.
    const winners = classes.filter((c) => c.power * den > total * num);
    return winners.length === 1 ? winners[0].value : null;
}

/** One answer per key of the set; keys outside it count nothing. */
function countedAnswers<T extends { key: string }>(answers: T[], power: Map<string, number>): T[] {
    const seen = new Set<string>();
    return answers.filter((a) => {
        if (!power.has(a.key) || seen.has(a.key)) return false;
        seen.add(a.key);
        return true;
    });
}

function referenceOf(counted: { key: string; height: number }[], power: Map<string, number>, total: number): number | null {
    const byHeight = [...counted].sort((a, b) => b.height - a.height);
    let acc = 0;
    for (const a of byHeight) {
        acc += power.get(a.key)!;
        if (acc * 3 > total) return a.height;
    }
    return null;
}

/**
 * **The height the validators' answers are read at** (`quorumValue`'s
 * reference): the highest that validators holding more than a third of the
 * set's power vouched at or above, or null when too few answered. A node whose
 * figures are more than `HEIGHT_WINDOW` below it is behind, which is not the
 * same as lying (`confirm.ts`).
 */
export function referenceHeight(answers: { key: string; height: number }[], set: SetMember[]): number | null {
    const power = new Map(set.map((m) => [m.key, m.power]));
    const total = set.reduce((n, m) => n + m.power, 0);
    if (total <= 0) return null;
    return referenceOf(countedAnswers(answers, power), power, total);
}

/** 16 random bytes for one request. */
export function freshNonce(): Uint8Array {
    const n = new Uint8Array(16);
    crypto.getRandomValues(n);
    return n;
}
