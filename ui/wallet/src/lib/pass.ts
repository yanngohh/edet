/**
 * **The pass, and the count a member's purchases made with no node answering
 * claim from.**
 *
 * A validator signs, about one member and for that member alone
 * (`GET /pass/<id>`, `crates/node/src/pass.rs`), that the member is seated
 * and active, with no exit, no key rotation and no retirement waiting; the
 * keys its purchases are signed with; the epoch it was read at and the last
 * epoch a seller takes it in; and where the member's count stands — `top`,
 * the highest point the ledger recorded, and `ceiling`, how far a stretch
 * from `top` may reach and expect cover. The wallet reads it while a node
 * answers, keeps it sealed beside the member's own figures (`kept.ts`), and
 * reads it again before it ends. Offline it travels inside the code the buyer
 * shows (`offer.ts`), and the seller's device believes it when validators
 * holding more than a third of the voting power of the set it knows
 * (`vouch.ts`) signed the very same bytes, as it believes any figure.
 *
 * **The count.** Each purchase made offline signs a stretch of the buyer's
 * count, `(lo, hi]` in minor units, beside the epoch of the pass it was made
 * under (`OfflineTerms`). The ledger covers it as far as that stretch is free
 * and the member's room reaches when it orders it, provided it orders it
 * within the cover window from the pass (`CoverWindow`, governed); past the
 * window, or past the ceiling, it is an IOU the seller holds. The wallet
 * starts each stretch where its own last one ended (`countPosition`), never
 * below the pass's top, and keeps that position across restarts, sealed: a
 * promise counts as long as the pass it was made under is inside its cover
 * window. A restored wallet, or a second device, starts at the pass's top: a
 * stretch it claims that another device claimed first is covered first come,
 * and the later one's overlap is an IOU. Nothing waits and nothing is
 * suspended for it.
 *
 * **One meaning, one encoding.** `parsePass` refuses anything
 * `Pass::from_bytes` refuses, for the same reason (`PassError`), and the
 * signature is checked strictly over the SHA-256 of the bytes, as
 * `pass::verify` does; `pass.test.ts` pins both against vectors the node
 * emits (`just attest-fixture-check`).
 */
import * as ed from '@noble/ed25519';
import { sha256 } from '@noble/hashes/sha2';
import { derived, get, writable, type Readable } from 'svelte/store';

import * as api from './api';
import type { SetMember } from './attest';
import { bytesToHex, hexToBytes } from './crypto';
import { actingFiling, filingNow, type Filing } from './filing';
import { keepSealed, openSealed } from './kept';
import { estimatedEpoch } from './offline';
import { lsGet, lsSet } from '../common/safeStorage';
import { myMember, networkNodes, networkView, nodeUp, paramsView, silentNodes } from './node';
import { NOT_AFTER_WINDOW_EPOCHS } from './txdigest';
import { memberCredential, viewerChain } from './viewer';
import { usableSet } from './vouch';

// ------------------------------------------------------------ the bytes ----

const utf8 = new TextEncoder();

/** `pass::PASS_DOMAIN`: what separates a pass from anything else a consensus key signs. */
export const PASS_DOMAIN = utf8.encode('edet-pass-v1');
/** `pass::MAX_PASS_KEYS`: the most keys an account holds. */
export const MAX_PASS_KEYS = 8;
/** `kernel::constants::MAX_PASS_LIFE_EPOCHS`: the longest a pass lives. */
export const MAX_PASS_LIFE_EPOCHS = 7n;
/** `corridor::MAX_CHAIN_ID_LEN`. */
export const MAX_CHAIN_ID_LEN = 256;
/** `count::MAX_COUNT`: the furthest a count reaches, minor units. */
export const MAX_COUNT = 1n << 62n;
/** `pass::MAX_PASS_BYTES`: refused unread past it. */
export const MAX_PASS_BYTES = PASS_DOMAIN.length + 8 + MAX_CHAIN_ID_LEN + 8 + 8 + 32 * MAX_PASS_KEYS + 4 * 8;

/** `pass::PassError`, by the same names: why bytes are not a pass. */
export type PassError = 'Malformed' | 'ChainId' | 'Keys' | 'Life' | 'Count' | 'Signature';

/** A pass as its bytes say it, every integer whole. */
export interface PassFields {
    chainId: string;
    member: bigint;
    /** Hex, ascending. */
    keys: string[];
    readEpoch: bigint;
    goodUntil: bigint;
    top: bigint;
    ceiling: bigint;
}

/** **The pass `bytes` say**, refused for whatever `Pass::from_bytes` refuses. */
export function parsePass(bytes: Uint8Array): { ok: true; fields: PassFields } | { ok: false; error: PassError } {
    const fail = (error: PassError) => ({ ok: false as const, error });
    if (bytes.length > MAX_PASS_BYTES) return fail('Malformed');
    let at = 0;
    const take = (n: number): Uint8Array | null => {
        if (bytes.length - at < n) return null;
        const out = bytes.subarray(at, at + n);
        at += n;
        return out;
    };
    const u64 = (): bigint | null => {
        const b = take(8);
        return b === null ? null : new DataView(b.buffer, b.byteOffset, 8).getBigUint64(0, true);
    };
    const domain = take(PASS_DOMAIN.length);
    if (domain === null || domain.some((b, i) => b !== PASS_DOMAIN[i])) return fail('Malformed');
    const len = u64();
    if (len === null) return fail('Malformed');
    if (len === 0n || len > BigInt(MAX_CHAIN_ID_LEN)) return fail('ChainId');
    const chainBytes = take(Number(len));
    if (chainBytes === null) return fail('Malformed');
    let chainId: string;
    try {
        chainId = new TextDecoder('utf-8', { fatal: true }).decode(chainBytes);
    } catch {
        return fail('ChainId');
    }
    const member = u64();
    const count = u64();
    if (member === null || count === null) return fail('Malformed');
    if (count === 0n || count > BigInt(MAX_PASS_KEYS)) return fail('Keys');
    const keys: string[] = [];
    for (let i = 0n; i < count; i++) {
        const key = take(32);
        if (key === null) return fail('Malformed');
        const hex = bytesToHex(key);
        // Hex of equal length orders as the bytes do.
        if (keys.length > 0 && keys[keys.length - 1] >= hex) return fail('Keys');
        keys.push(hex);
    }
    const readEpoch = u64();
    const goodUntil = u64();
    const top = u64();
    const ceiling = u64();
    if (readEpoch === null || goodUntil === null || top === null || ceiling === null || at !== bytes.length) return fail('Malformed');
    if (goodUntil <= readEpoch || goodUntil - readEpoch > MAX_PASS_LIFE_EPOCHS) return fail('Life');
    if (top > ceiling || ceiling > MAX_COUNT) return fail('Count');
    return { ok: true, fields: { chainId, member, keys, readEpoch, goodUntil, top, ceiling } };
}

/** `pass::digest`: what a validator signs about a pass. */
export function passDigest(bytes: Uint8Array): Uint8Array {
    return sha256(bytes);
}

/** A point of small order, which a strict verifier refuses as a key or as a signature's `R`. */
function smallOrder(point: Uint8Array): boolean {
    try {
        return ed.ExtendedPoint.fromHex(point).isSmallOrder();
    } catch {
        return true;
    }
}

/**
 * **The pass `bytes` say, if `keyHex` signed them** (`pass::verify`): parsed
 * first, then the signature checked strictly — canonical encodings, and
 * neither the key nor the signature's `R` of small order, as `verify_strict`
 * refuses them. Whether the key is a validator's, and with what power, is
 * `judgePass`'s to know.
 */
export function verifyPass(bytes: Uint8Array, keyHex: string, sigHex: string): { ok: true; fields: PassFields } | { ok: false; error: PassError } {
    const parsed = parsePass(bytes);
    if (!parsed.ok) return parsed;
    try {
        const key = hexToBytes(keyHex);
        const sig = hexToBytes(sigHex);
        if (key.length !== 32 || sig.length !== 64 || smallOrder(key) || smallOrder(sig.subarray(0, 32))) {
            return { ok: false, error: 'Signature' };
        }
        if (!ed.verify(sig, passDigest(bytes), key, { zip215: false })) return { ok: false, error: 'Signature' };
    } catch {
        return { ok: false, error: 'Signature' };
    }
    return parsed;
}

// ------------------------------------------------------------- the pass ----

/** **A pass as the wallet reads it**: every figure a safe integer, the count's in minor units. */
export interface Pass {
    chainId: string;
    member: number;
    keys: string[];
    readEpoch: number;
    goodUntil: number;
    top: number;
    ceiling: number;
}

/** The pass `f` says, or null where a figure passes what this device can sign
 *  exactly (`Number.MAX_SAFE_INTEGER`, as `txdigest.ts` refuses it). */
export function asPass(f: PassFields): Pass | null {
    const all = [f.member, f.readEpoch, f.goodUntil, f.top, f.ceiling];
    if (all.some((n) => n > BigInt(Number.MAX_SAFE_INTEGER))) return null;
    return {
        chainId: f.chainId,
        member: Number(f.member),
        keys: f.keys,
        readEpoch: Number(f.readEpoch),
        goodUntil: Number(f.goodUntil),
        top: Number(f.top),
        ceiling: Number(f.ceiling),
    };
}

/** **A pass as it is shown**: its bytes and the validators' signatures on them, hex. */
export interface ShownPass {
    bytes: string;
    signers: { key: string; sig: string }[];
}

/** Why a shown pass is not believed. */
export type PassProblem =
    /** Bytes that are no pass (`PassError` other than a signature), or figures this device cannot sign. */
    | 'unreadable'
    /** No validator set known for the chain. */
    | 'no-set'
    /** Signed by validators holding no more than a third of the power. */
    | 'too-few';

/**
 * **Is `shown` a pass validators holding more than a third of `set`'s power
 * signed?** Each signature is checked over the bytes; a key outside the set,
 * or named twice, counts nothing.
 */
export function judgePass(
    shown: ShownPass,
    set: readonly SetMember[] | null,
): { ok: true; pass: Pass; power: number; total: number } | { ok: false; problem: PassProblem } {
    let bytes: Uint8Array;
    try {
        bytes = hexToBytes(shown.bytes);
    } catch {
        return { ok: false, problem: 'unreadable' };
    }
    const parsed = parsePass(bytes);
    const pass = parsed.ok ? asPass(parsed.fields) : null;
    if (pass === null) return { ok: false, problem: 'unreadable' };
    if (set === null || set.length === 0) return { ok: false, problem: 'no-set' };
    const power = new Map(set.map((m) => [m.key.toLowerCase(), m.power]));
    const total = set.reduce((n, m) => n + m.power, 0);
    const counted = new Set<string>();
    let signed = 0;
    for (const s of shown.signers) {
        const key = s.key.toLowerCase();
        const p = power.get(key);
        if (p === undefined || counted.has(key) || !verifyPass(bytes, key, s.sig).ok) continue;
        counted.add(key);
        signed += p;
    }
    if (!(total > 0) || signed * 3 <= total) return { ok: false, problem: 'too-few' };
    return { ok: true, pass, power: signed, total };
}

/** What one node answers `GET /pass/<id>`. */
interface PassAnswer {
    pass?: string;
    key?: string;
    signature?: string;
    error?: string;
}

/** **Why no pass is held**, as the member is told it. */
export type PassRefusal =
    /** The account is not active: suspended, or it has left. */
    | 'not-active'
    /** The member asked to leave. */
    | 'leaving'
    /** The ledger found the account empty, and it waits to be retired. */
    | 'empty'
    /** A move of the account to new keys is pending. */
    | 'rotation'
    /** The keys the account signs with cannot be named in a pass. */
    | 'keys'
    /** No validators holding more than a third of the power answered with the same pass. */
    | 'unanswered';

/**
 * The sentences `crates/node/src/serve/views/pass.rs::PassRefusal::say`
 * answers with, each read once into what the member is told. The node names
 * its refusal in words only; a sentence not listed here (a node that signs
 * for no validator, a credential refused) says nothing about the member.
 */
const NODE_REFUSALS: Readonly<Record<string, PassRefusal>> = {
    'no pass: the member is not active': 'not-active',
    'no pass: the member asked to leave': 'leaving',
    'no pass: the row is empty and waits to be retired': 'empty',
    'no pass: a key rotation is pending': 'rotation',
    "no pass: the row's keys cannot be named": 'keys',
};

/** The longest one node is waited for, for a pass. */
const PASS_READ_TIMEOUT_MS = 5000;

/**
 * **Ask every declared node for `member`'s pass, and keep what validators
 * holding more than a third of the power signed the same bytes of.** Several
 * groups may: the one with the most power is kept. Where no group reaches a
 * third, none is kept, and the next refresh asks again (validators a block or
 * an epoch apart agree again once they have caught up). The pass is shown
 * with the signatures of the most powerful signers until they hold more than
 * half the power (`SHOWN_SIGNERS_POWER`), so a seller whose set has moved
 * since still counts more than a third, and the code stays short.
 */
export async function gatherPass(
    member: number,
    chain: string,
    nodes: readonly string[],
    set: readonly SetMember[],
    read: (url: string, path: string) => Promise<PassAnswer> = (url, path) =>
        api.readElsewhere<PassAnswer>(url, path, memberCredential(member, 'GET', path, undefined, url), PASS_READ_TIMEOUT_MS),
): Promise<{ ok: true; shown: ShownPass; pass: Pass } | { ok: false; refusal: PassRefusal }> {
    const path = `/pass/${member}`;
    const power = new Map(set.map((m) => [m.key.toLowerCase(), m.power]));
    const total = set.reduce((n, m) => n + m.power, 0);
    const answers = await Promise.all(
        nodes.map(async (url) => {
            try {
                return await read(url, path);
            } catch {
                return null;
            }
        }),
    );
    const groups = new Map<string, { pass: Pass; signers: { key: string; sig: string; power: number }[] }>();
    const refusals: PassRefusal[] = [];
    for (const a of answers) {
        if (!a) continue;
        if (typeof a.error === 'string') {
            const r = NODE_REFUSALS[a.error];
            if (r !== undefined) refusals.push(r);
            continue;
        }
        if (typeof a.pass !== 'string' || typeof a.key !== 'string' || typeof a.signature !== 'string') continue;
        const key = a.key.toLowerCase();
        const p = power.get(key);
        let bytes: Uint8Array;
        try {
            bytes = hexToBytes(a.pass);
        } catch {
            continue;
        }
        const verified = verifyPass(bytes, key, a.signature);
        const pass = verified.ok ? asPass(verified.fields) : null;
        if (p === undefined || pass === null || pass.member !== member || pass.chainId !== chain) continue;
        const hex = a.pass.toLowerCase();
        const g = groups.get(hex) ?? { pass, signers: [] };
        if (!g.signers.some((s) => s.key === key)) g.signers.push({ key, sig: a.signature.toLowerCase(), power: p });
        groups.set(hex, g);
    }
    const held = [...groups.entries()]
        .map(([bytes, g]) => ({ bytes, ...g, power: g.signers.reduce((n, s) => n + s.power, 0) }))
        .filter((g) => total > 0 && g.power * 3 > total)
        .sort((a, b) => b.power - a.power || b.pass.readEpoch - a.pass.readEpoch);
    if (held.length === 0) {
        // A refusal more than a third of the power gave is the member's own
        // standing; anything less is the network's silence.
        return { ok: false, refusal: refusals.length > 0 ? mostSaid(refusals) : 'unanswered' };
    }
    const best = held[0];
    const signers = [...best.signers].sort((a, b) => b.power - a.power || (a.key < b.key ? -1 : 1));
    const shown: { key: string; sig: string }[] = [];
    let sum = 0;
    for (const s of signers) {
        shown.push({ key: s.key, sig: s.sig });
        sum += s.power;
        if (sum * SHOWN_SIGNERS_POWER.den > total * SHOWN_SIGNERS_POWER.num) break;
    }
    return { ok: true, shown: { bytes: best.bytes, signers: shown }, pass: best.pass };
}

/** **How much of the power a shown pass carries signatures of**: more than
 *  half, so a seller that counts against a set that moved since by less
 *  than a sixth of the power still counts more than a third. A default. */
export const SHOWN_SIGNERS_POWER = { num: 1, den: 2 } as const;

function mostSaid(list: PassRefusal[]): PassRefusal {
    const counts = new Map<PassRefusal, number>();
    for (const r of list) counts.set(r, (counts.get(r) ?? 0) + 1);
    return [...counts.entries()].sort((a, b) => b[1] - a[1])[0][0];
}

// ------------------------------------------------ kept on this device ----

const PASS_KEY = 'edet.pass';
const PASS_LABEL = 'edet-pass-v1';

/** **The acting member's pass as kept**: the pass and how it is shown, and
 *  when it was read; or why there is none. */
export interface KeptPass {
    shown: ShownPass | null;
    pass: Pass | null;
    refusal: PassRefusal | null;
    /** When it was read, in milliseconds. */
    at: number;
}

function isKeptPass(v: unknown, actor: number): v is KeptPass {
    const o = v as Partial<KeptPass> | null;
    if (!o || typeof o.at !== 'number') return false;
    if (o.pass === null) return o.shown === null && typeof o.refusal === 'string';
    return !!o.pass && o.pass.member === actor && !!o.shown && typeof o.shown.bytes === 'string' && Array.isArray(o.shown.signers);
}

/** What is kept for `filing`, or null. */
export function keptPassOf(filing: Filing | null): KeptPass | null {
    if (filing === null) return null;
    const v = openSealed(PASS_KEY, PASS_LABEL, filing);
    return isKeptPass(v, filing.actor) ? v : null;
}

/** The acting member's pass, as kept on this device. */
export const keptPass = writable<KeptPass | null>(null, (set) => actingFiling().subscribe((f) => set(keptPassOf(f))));

/** Keep `kept` for `filing`, and show it where `filing` acts. */
export function keepPass(filing: Filing, kept: KeptPass): void {
    if (!keepSealed(PASS_KEY, PASS_LABEL, filing, kept)) return;
    const now = filingNow();
    if (now !== null && now.actor === filing.actor && now.key === filing.key && now.chain === filing.chain) keptPass.set(kept);
}

/**
 * **Whether `kept` may be shown to a seller at `epochNow`**: a pass, for the
 * member, not past its last epoch.
 */
export function usablePass(kept: KeptPass | null, epochNow: number | null): Pass | null {
    const pass = kept?.pass ?? null;
    if (pass === null || kept?.shown === null) return null;
    if (epochNow !== null && epochNow > pass.goodUntil) return null;
    return pass;
}

/** How often a held pass is read again while a node answers, at most. A default. */
export const PASS_REFRESH_MS = 30 * 60_000;
/** How long after a read that kept no pass it is asked again. A default. */
export const PASS_RETRY_MS = 5 * 60_000;

let refreshing = false;
let lastAsked = 0;
/** The member's own figures the pass was last asked again on, where they
 *  differed from it (`figuresPast`): asked once for each change. */
let askedOn: string | null = null;
/** Whether the last read kept no new pass: none held after it, or the one
 *  held kept because no agreeing answer came. The next is asked no sooner
 *  than `PASS_RETRY_MS` after it. */
let keptNothing = false;

/**
 * **Where the member's own count, as the poll last read it, says other than
 * `pass`**: the highest point the ledger recorded, or the ceiling a pass read
 * now would state (`MemberDetail.count`, to the member alone; the node reads
 * it as it reads a pass's, `Figures::ceiling` of the capacity). A purchase or
 * a sale booked online moves the capacity, and a purchase made with no node
 * answering, booked, moves the top: the pass then states a ceiling the
 * member no longer has. A capacity that moves the ceiling not at all moves no
 * pass either. Those figures, as one string, or null where they agree or the
 * poll read no count for the pass's member.
 */
export function figuresPast(pass: Pass, mine: api.MemberDetail | null): string | null {
    const count = mine !== null && mine.id === pass.member ? mine.count : null;
    if (!count || !Number.isSafeInteger(count.top)) return null;
    const ceiling = Number.isSafeInteger(count.ceiling) ? (count.ceiling as number) : null;
    if (count.top === pass.top && (ceiling === null || ceiling === pass.ceiling)) return null;
    return `${count.top}/${ceiling ?? ''}`;
}

/**
 * **Read the acting member's pass again when it is due**, while a node
 * answers: with none held, at a new epoch, before its last epoch, once the
 * member's own figures the poll read move past it (`figuresPast`: a trade
 * booked online), and at most every `PASS_REFRESH_MS` otherwise. Asked after
 * every poll; at most every `PASS_RETRY_MS` after a read that kept nothing,
 * and once for each move of the member's figures however the read went.
 * Returns what is kept after it.
 */
export async function refreshPass(now = Date.now(), force = false): Promise<KeptPass | null> {
    const filing = filingNow();
    const view = get(networkView);
    const chain = get(viewerChain);
    if (refreshing || filing === null || !get(nodeUp) || view === null || !chain || view.chain_id !== chain) return get(keptPass);
    const kept = keptPassOf(filing);
    const epoch = view.epoch;
    const moved = kept?.pass ? figuresPast(kept.pass, get(myMember)) : null;
    const due =
        force ||
        kept === null ||
        kept.pass === null ||
        kept.pass.readEpoch < epoch ||
        kept.pass.goodUntil <= epoch + 1 ||
        (moved !== null && moved !== askedOn) ||
        now - kept.at >= PASS_REFRESH_MS;
    if (!due || (!force && now - lastAsked < PASS_RETRY_MS && (keptNothing || kept === null || kept.pass === null))) return kept;
    const set = usableSet(chain)?.set ?? null;
    if (set === null) return kept;
    refreshing = true;
    lastAsked = now;
    askedOn = moved;
    try {
        const silent = get(silentNodes);
        const nodes = get(networkNodes).filter((u) => !silent.includes(u));
        const got = await gatherPass(filing.actor, chain, nodes.length > 0 ? nodes : get(networkNodes), set);
        rememberCoverWindow(chain);
        // A pass that could not be read keeps the one held, while it lasts.
        keptNothing = !got.ok;
        if (!got.ok && got.refusal === 'unanswered' && kept?.pass && kept.pass.goodUntil >= epoch) return kept;
        const next: KeptPass = got.ok
            ? { shown: got.shown, pass: got.pass, refusal: null, at: now }
            : { shown: null, pass: null, refusal: got.refusal, at: now };
        keepPass(filing, next);
        return next;
    } finally {
        refreshing = false;
    }
}

// ----------------------------------------------------- the cover window ----

const COVER_WINDOW_KEY = 'edet.coverWindow';

/**
 * **The cover window in force as this device last read it**, epochs, for
 * `chain`: the governed `CoverWindow` from the parameters the poll read, and
 * where none was read this session, the figure kept from the last read.
 * Null where it was never read.
 */
export function coverWindowOf(chain: string | null): number | null {
    const live = get(paramsView)?.governed.find((g) => g.key === 'CoverWindow');
    const view = get(networkView);
    if (live && Number.isSafeInteger(live.value) && live.value > 0 && view && view.chain_id === chain) return live.value;
    if (chain === null) return null;
    try {
        const all = JSON.parse(lsGet(COVER_WINDOW_KEY) ?? '{}') as Record<string, unknown>;
        const v = all[chain];
        return typeof v === 'number' && Number.isSafeInteger(v) && v > 0 ? v : null;
    } catch {
        return null;
    }
}

/** Keep the cover window the poll read for `chain`, for when no node answers. */
export function rememberCoverWindow(chain: string): void {
    const live = get(paramsView)?.governed.find((g) => g.key === 'CoverWindow');
    if (!live || !Number.isSafeInteger(live.value) || live.value <= 0) return;
    let all: Record<string, unknown> = {};
    try {
        all = JSON.parse(lsGet(COVER_WINDOW_KEY) ?? '{}') as Record<string, unknown>;
    } catch {
        all = {};
    }
    if (all[chain] === live.value) return;
    lsSet(COVER_WINDOW_KEY, JSON.stringify({ ...all, [chain]: live.value }));
}

/**
 * **The last epoch a purchase under `pass` is covered in**, as the ledger
 * counts it (`count::within_cover_window`): the pass's epoch and the cover
 * window. Where the window is not known, the pass's own last epoch, which it
 * never passes: the window is governed no shorter than the longest pass
 * lives (`kernel::constants::MAX_PASS_LIFE_EPOCHS`).
 */
export function coverUntilOf(pass: Pass, window: number | null): number {
    return window === null ? pass.goodUntil : pass.readEpoch + window;
}

/** `count::OFFLINE_WINDOW_EPOCHS`: the furthest past its pass's epoch a
 *  purchase made offline may still apply. The ledger's longest window, so a
 *  purchase under a pass closes no later than one signed online that day. */
export const OFFLINE_WINDOW_EPOCHS = NOT_AFTER_WINDOW_EPOCHS;

// ------------------------------------------------------------ the count ----

/** **A stretch of the count this device promised**, under the pass of `passEpoch`. */
export interface Promised {
    digestHex: string;
    passEpoch: number;
    lo: number;
    hi: number;
}

const COUNT_KEY = 'edet.count';
const COUNT_LABEL = 'edet-count-v1';

function isPromise(v: unknown): v is Promised {
    const o = v as Partial<Promised> | null;
    return (
        !!o &&
        typeof o.digestHex === 'string' &&
        [o.passEpoch, o.lo, o.hi].every((n) => typeof n === 'number' && Number.isSafeInteger(n) && n >= 0) &&
        o.lo! <= o.hi!
    );
}

/** The stretches kept for `filing`. */
export function promisesOf(filing: Filing | null): Promised[] {
    const v = openSealed(COUNT_KEY, COUNT_LABEL, filing);
    return Array.isArray(v) ? v.filter(isPromise) : [];
}

/**
 * **Where this device's next stretch starts**: the pass's top, or past it the
 * end of the highest stretch this device promised under a pass still inside
 * its cover window at `epochNow` — a promise past its window is booked as an
 * IOU and claims nothing. With the window unknown every promise counts, which
 * can only start the next stretch higher.
 */
export function countPosition(top: number, promises: readonly Promised[], epochNow: number, window: number | null): number {
    let at = top;
    for (const p of promises) {
        if (window !== null && p.passEpoch + window < epochNow) continue;
        if (p.hi > at) at = p.hi;
    }
    return at;
}

/**
 * **Keep a stretch this device promised**, and drop those whose pass's cover
 * window has passed (`window` known): they claim nothing any more. False
 * where nothing could be kept (no secret held for `filing`).
 */
export function keepPromise(filing: Filing, p: Promised, epochNow: number, window: number | null): boolean {
    const list = promisesOf(filing).filter((x) => x.digestHex !== p.digestHex && (window === null || x.passEpoch + window >= epochNow));
    return keepSealed(COUNT_KEY, COUNT_LABEL, filing, [...list, p]);
}

/**
 * **The stretch a purchase made now claims**: from where this device stands
 * (`countPosition`) as far as `covered` minor units, never past the pass's
 * ceiling. Empty — an IOU from the start — where the position is at or past
 * the ceiling, or nothing is to be covered.
 */
export function stretchFor(position: number, ceiling: number, covered: number): { lo: number; hi: number } {
    const room = Math.max(0, ceiling - position);
    return { lo: position, hi: position + Math.max(0, Math.min(room, Math.floor(covered))) };
}

/** **How far a pass reaches for this purchase, minor units**: from the
 *  position to the ceiling, nothing where the position is past it. */
export function passRoom(pass: Pass, position: number): number {
    return Math.max(0, pass.ceiling - Math.max(position, pass.top));
}

/** **Why no pass stands behind a purchase made now**: the reason the
 *  validators gave, or a pass that has ended, or none read yet. */
export type NoPass = PassRefusal | 'ended' | 'unread';

/** **What a purchase this member makes now with no node answering rests on.** */
export interface BuyerPlan {
    pass: Pass | null;
    shown: ShownPass | null;
    /** Where its stretch starts, minor units (`countPosition`). */
    position: number;
    /** How far the stretch may reach and expect cover, minor units. */
    room: number;
    /** The epoch the purchase names its pass by: the pass's, or with none
     *  the epoch last read. */
    passEpoch: number;
    /** The last epoch it is covered in (`coverUntilOf`), null with no pass. */
    coverUntil: number | null;
    noPass: NoPass | null;
    /** The last epoch a pass held and ended was good in, for the member to
     *  read; null otherwise. */
    endedOn: number | null;
}

/**
 * **The plan for a purchase made now**, from the pass kept (`kept`), the
 * stretches this device promised (`promises`), the epoch last read and the
 * clock's (`epochNow`), and the cover window. With a pass still good, the
 * stretch starts at `countPosition` and reaches as far as the ceiling; with
 * none, it is empty — all of the purchase an IOU from the start — and names
 * the epoch last read.
 */
export function buyerPlan(
    kept: KeptPass | null,
    promises: readonly Promised[],
    lastEpoch: number,
    epochNow: number,
    window: number | null,
): BuyerPlan {
    const pass = usablePass(kept, epochNow);
    if (pass !== null && kept?.shown) {
        const position = countPosition(pass.top, promises, epochNow, window);
        return {
            pass,
            shown: kept.shown,
            position,
            room: passRoom(pass, position),
            passEpoch: pass.readEpoch,
            coverUntil: coverUntilOf(pass, window),
            noPass: null,
            endedOn: null,
        };
    }
    const noPass: NoPass = kept === null ? 'unread' : kept.pass === null ? (kept.refusal ?? 'unanswered') : 'ended';
    return {
        pass: null,
        shown: null,
        position: countPosition(kept?.pass?.top ?? 0, promises, epochNow, window),
        room: 0,
        passEpoch: lastEpoch,
        coverUntil: null,
        noPass,
        endedOn: noPass === 'ended' ? (kept?.pass?.goodUntil ?? null) : null,
    };
}

/** The acting member's pass, usable now by the clock, or null. */
export const passNow: Readable<Pass | null> = derived([keptPass, networkView], ([$kept, $view]) =>
    usablePass($kept, $view ? estimatedEpoch($view) : null),
);

// --------------------------------------------- a seller reads a buyer's ----

/** **Why a seller's device does not count on the pass a code shows.** */
export type PassDoubt =
    | PassProblem
    /** The code shows no pass. */
    | 'none'
    /** Past its last epoch by this device's clock. */
    | 'ended'
    /** For another network. */
    | 'other-chain'
    /** Read at another epoch than the one the purchase names. */
    | 'other-epoch'
    /** It does not name the key the purchase is signed with. */
    | 'other-key';

/**
 * **The buyer's pass as a seller's device stands on it**, for a code signed
 * with `buyerKeyHex` naming the pass of `passEpoch`: believed (`judgePass`),
 * for this network, read at that epoch, naming that key, and not past its
 * last epoch at `epochNow`. Where it fails one of those, why; a pass that
 * validators signed and that has merely ended, or names another epoch, is
 * returned too (`pass`), for what it says. A device stands on neither: it
 * places no buyer by it and expects none of the purchase covered.
 */
export function standOnPass(
    shown: ShownPass | null | undefined,
    ctx: { chainId: string; buyerKeyHex: string; passEpoch: number | null; epochNow: number | null; set: readonly SetMember[] | null },
): { ok: true; pass: Pass } | { ok: false; doubt: PassDoubt; pass: Pass | null } {
    if (!shown) return { ok: false, doubt: 'none', pass: null };
    const judged = judgePass(shown, ctx.set);
    if (!judged.ok) return { ok: false, doubt: judged.problem, pass: null };
    const pass = judged.pass;
    if (pass.chainId !== ctx.chainId) return { ok: false, doubt: 'other-chain', pass: null };
    if (!pass.keys.includes(ctx.buyerKeyHex.toLowerCase())) return { ok: false, doubt: 'other-key', pass: null };
    if (ctx.passEpoch !== pass.readEpoch) return { ok: false, doubt: 'other-epoch', pass };
    if (ctx.epochNow !== null && ctx.epochNow > pass.goodUntil) return { ok: false, doubt: 'ended', pass };
    return { ok: true, pass };
}

/**
 * **What of a stretch a seller's device expects covered, minor units**: the
 * part of `(lo, hi]` from the pass's top, and from the end of what this
 * device already signed under the same pass (`signedTop`), up to the pass's
 * ceiling. Below the top the ledger recorded it already; past the ceiling the
 * pass promised nothing; and what overlaps a stretch this device holds is
 * covered once, for whichever reaches the ledger first.
 */
export function claimable(pass: Pass, stretch: { lo: number; hi: number }, signedTop = 0): number {
    const from = Math.max(stretch.lo, pass.top, signedTop);
    return Math.max(0, Math.min(stretch.hi, pass.ceiling) - from);
}

/** `count::EXIT_DELAY_EPOCHS`: how long an exit waits after it is asked for,
 *  one past the offline window, so every purchase a seller took on the
 *  member's pass is booked or past its window when it falls due. Kernel
 *  bounds, never a live dial. */
export const EXIT_DELAY_EPOCHS = OFFLINE_WINDOW_EPOCHS + 1;
