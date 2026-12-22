/**
 * **Which validators vouch for what, over the network** — the stateful half of
 * `attest.ts`.
 *
 * Three jobs:
 *
 * 1. A vouched read: one GET to one node with a fresh nonce, bounded in time,
 *    whose attestation is checked against the exact bytes that arrived — the
 *    sealed envelope, for a read this device signed — and only then opened.
 *    The key that attested it is what this device's next submission to that
 *    node is sealed to (`api/transport.ts::sealedBody`).
 * 2. The KNOWN validator set, per chain. It is learnt from somewhere no node
 *    chooses — a fingerprint declared with the network or carried by a
 *    member's pay QR, like the chain id — and followed from there: a new set
 *    (a validator added, removed, re-weighted, a key rotated) is adopted when
 *    validators holding more than TWO thirds of the known set vouch for it. A
 *    set nobody has re-confirmed for `SET_MAX_AGE_MS` confirms nothing more,
 *    because the keys of validators that have since left may leak, and the
 *    member re-anchors: Network re-checks the fingerprint declared, and any
 *    member's QR or whoever runs the network may offer another.
 * 3. A confirmed read: the same question to every declared node, believed
 *    when validators holding more than a third of the known set vouched for
 *    the same value (`attest::quorumValue`).
 *
 * The member's OWN node (`local`, or a launcher-bound dev instance) needs no
 * declaration: its first answer is the set, since the member runs it.
 */
import { get, writable } from 'svelte/store';

import { lsGet, lsSet } from '../common/safeStorage';
import {
    ATTEST_HEADER,
    NONCE_HEADER,
    freshNonce,
    parseAttestation,
    quorumValue,
    referenceHeight,
    setFingerprint,
    verifyAttestation,
    type SetMember,
    type Vouched,
} from './attest';
import { answerBody, noteAttestation } from './api';
import { bytesToHex } from './crypto';
import { SEALED_HEADER } from './sealed';
import type { SignedRead } from './viewer';

export interface KnownSet {
    chain: string;
    fingerprint: string;
    set: SetMember[];
    /** When validators holding more than two thirds of it last vouched for it
     *  (or when it was anchored), in milliseconds. */
    confirmedAt: number;
    /**
     * The declared fingerprint this set descends from, or null (the member's
     * own node). A declaration names the set it declared and is used ONCE for
     * any other: a set that has since changed is
     * followed by signatures, and the same old declaration must never pull the
     * wallet back to the set it named — a node serving that set, signed with
     * keys of validators long gone, would otherwise reset its age and walk
     * straight past `SET_MAX_AGE_MS`.
     */
    anchor: string | null;
}

/** A set nobody has re-confirmed for this long confirms nothing more. */
export const SET_MAX_AGE_MS = 30 * 24 * 3600 * 1000;
/** How long one read of one node may take before it counts as silence. */
export const READ_TIMEOUT_MS = 5000;

const STORE_KEY = 'edet-validator-set';

function loadKnown(): KnownSet | null {
    try {
        const raw = lsGet(STORE_KEY);
        if (!raw) return null;
        const k = JSON.parse(raw) as KnownSet;
        return k && typeof k.chain === 'string' && Array.isArray(k.set) && setFingerprint(k.set) === k.fingerprint
            ? { ...k, anchor: typeof k.anchor === 'string' ? k.anchor : null }
            : null;
    } catch {
        return null;
    }
}

export const knownSet = writable<KnownSet | null>(loadKnown());
knownSet.subscribe((k) => {
    lsSet(STORE_KEY, k ? JSON.stringify(k) : '');
});

const HEIGHTS_KEY = 'edet-confirmed-heights';

function loadHeights(): Record<string, number> {
    try {
        const raw = lsGet(HEIGHTS_KEY);
        const parsed = raw ? JSON.parse(raw) : null;
        if (!parsed || typeof parsed !== 'object') return {};
        const out: Record<string, number> = {};
        for (const [chain, h] of Object.entries(parsed)) {
            if (typeof h === 'number' && Number.isSafeInteger(h) && h >= 0) out[chain] = h;
        }
        return out;
    } catch {
        return {};
    }
}

/**
 * **The highest height validators holding more than a third of the known set
 * vouched at, per chain** (`attest.ts::referenceHeight`), kept for good: it
 * is never aged with the set, never lowered, and read by a recovery request
 * (`recovery.ts::recoveryVerdict`), which asks whether the ledger this device
 * last saw confirmed had already moved past the block it names, however long
 * ago and whatever set confirmed it.
 */
export const confirmedHeights = writable<Record<string, number>>(loadHeights());
confirmedHeights.subscribe((h) => {
    lsSet(HEIGHTS_KEY, JSON.stringify(h));
});

/** Remember `height` as confirmed for `chain` when it is the highest so far. */
export function noteConfirmedHeight(chain: string, height: number): void {
    if (!Number.isSafeInteger(height) || height < 0) return;
    confirmedHeights.update((h) => (height > (h[chain] ?? -1) ? { ...h, [chain]: height } : h));
}

/** The highest confirmed height this device has seen for `chain`, or null. */
export function lastConfirmedHeight(chain: string): number | null {
    return get(confirmedHeights)[chain] ?? null;
}

/** The known set for `chain`, if it may still confirm anything. */
export function usableSet(chain: string, now = Date.now()): KnownSet | null {
    const k = get(knownSet);
    if (!k || k.chain !== chain) return null;
    return now - k.confirmedAt <= SET_MAX_AGE_MS ? k : null;
}

/** What an offered fingerprint would stand in for: no set at all, or one past
 *  the age limit, which confirms nothing (`followSet`). */
export type AnchorReplaces = 'none' | 'stale';

/**
 * A fingerprint a member's pay QR carried, OFFERED as this device's anchor:
 * `take` is handed it, with what it would replace, and this returns whether it
 * was. The pay form asks the member before anything is written
 * (`components/AnchorOffer.svelte`): a seller's QR naming a set no honest node
 * serves would otherwise pin the wallet to one nothing confirms. It decides
 * nothing by itself: it names a set, and the set is adopted only when one of
 * this device's own declared nodes serves one with that fingerprint.
 *
 * Offered where the wallet has no set for that chain and no declaration of
 * its own, and **where the set it has is past `SET_MAX_AGE_MS`**: such a set
 * confirms nothing and is not revived by its own keys, so a fresh declaration
 * is the one way back, and the declaration it descends from is spent (a
 * declaration is used once, `KnownSet.anchor`). Never while a usable set
 * stands, which is followed by signatures, and never over a declaration the
 * member made since that set, which is theirs.
 */
export function offerAnchor(
    chain: string | null,
    fingerprint: string | null,
    declaredChain: string | null,
    declaredAnchor: string | null,
    take: (fingerprint: string, replaces: AnchorReplaces) => void,
    now = Date.now(),
): boolean {
    if (!chain || !fingerprint || !declaredChain || chain !== declaredChain) return false;
    const known = get(knownSet);
    if (!known || known.chain !== chain) {
        if (declaredAnchor) return false;
        take(fingerprint, 'none');
        return true;
    }
    if (usableSet(chain, now)) return false;
    if (declaredAnchor && declaredAnchor !== known.anchor) return false;
    take(fingerprint, 'stale');
    return true;
}

/**
 * **Write an anchor the member accepted.** Over a stale set the set is
 * forgotten first, so the declaration is fresh even where it names the very
 * fingerprint the stale set descends from — a set unchanged while the member
 * was away a month is the commonest stale set there is — and `followSet`
 * adopts it from a node that serves it, as it adopts any first declaration.
 * What is forgotten confirmed nothing.
 */
export function takeOfferedAnchor(fingerprint: string, replaces: AnchorReplaces, write: (fingerprint: string) => void): void {
    if (replaces === 'stale') knownSet.set(null);
    write(fingerprint);
}

/**
 * **Re-check the validators** (Network, behind the confirmation `AnchorOffer`
 * shows): look first, forget after. `answers` are what the declared nodes
 * just served; only when one of them serves a set carrying `anchor`, the
 * fingerprint this device declares, is the set held replaced by it, so the
 * declaration is fresh even where the set moved by signatures since it was
 * declared. Where nobody serves it, which is what a set that moved looks like
 * to a declaration made before the move, nothing changes and `false` says so:
 * a wallet with no set confirms nothing, and the set it holds is still the
 * one a later round may follow.
 */
export function recheckValidators(chain: string, anchor: string, answers: VouchedAnswer[], now = Date.now()): boolean {
    if (!chain || !anchor || !answers.some((a) => servedSet(a.body)?.fingerprint === anchor)) return false;
    const held = get(knownSet);
    knownSet.set(null);
    if (followSet(chain, answers, anchor, false, now) !== null) return true;
    knownSet.set(held);
    return false;
}

/** What a validator-set view looks like on `/network`. */
function servedSet(body: any): { fingerprint: string; set: SetMember[] } | null {
    const set = body?.validator_set;
    if (!Array.isArray(set)) return null;
    const clean: SetMember[] = [];
    for (const m of set) {
        if (typeof m?.key !== 'string' || !/^[0-9a-f]{64}$/.test(m.key)) return null;
        if (typeof m?.power !== 'number' || !Number.isSafeInteger(m.power) || m.power < 0) return null;
        clean.push({ key: m.key, power: m.power });
    }
    // The fingerprint is recomputed here, never read off the node: the set
    // is what a wallet counts power with, and a node that served a set whose
    // fingerprint it misstated would otherwise pick the set it is counted by.
    return { fingerprint: setFingerprint(clean), set: clean };
}

export interface VouchedAnswer<T = any> {
    body: T;
    /** The signer and height, when the answer carried a valid attestation. */
    vouch: { key: string; height: number } | null;
}

/**
 * **A read the node did not answer**: nothing came back within the read's
 * time — the connection refused, the host unreachable, or no answer in time —
 * (`status` null), or an error status came back in place of an answer
 * (`status`). Not an answer that will not open: that is what the node said,
 * and `answerBody` judges it. Its message ends with the status, as an
 * unanswered read's always has, so a budget refusal still reads as one
 * (`budget.ts::isBudgetRefusal`).
 */
export class UnansweredRead extends Error {
    constructor(
        readonly base: string,
        readonly path: string,
        readonly status: number | null,
        cause?: unknown,
    ) {
        super(`${path}: ${status ?? 'no answer'}`, cause === undefined ? undefined : { cause });
        this.name = 'UnansweredRead';
    }
}

/**
 * One GET with a nonce, bounded in time. The attestation is checked over the
 * exact bytes that arrived — hashing a re-serialised object would compare two
 * encodings of the same JSON, not the answer the validator signed — and for a
 * read signed with `credential` those bytes are the envelope sealed to this
 * device, which is what the validator signed. Then it is opened, in the one
 * place answers are (`api/transport.ts::answerBody`): what is compared across nodes is
 * the answer inside, since every node's envelope differs.
 */
export async function vouchedGet<T = any>(
    base: string,
    path: string,
    chain: string,
    credential?: SignedRead,
    timeoutMs = READ_TIMEOUT_MS,
): Promise<VouchedAnswer<T>> {
    const nonce = freshNonce();
    const ctl = new AbortController();
    const timer = setTimeout(() => ctl.abort(), timeoutMs);
    try {
        const res = await fetch(`${base}${path}`, {
            headers: { ...(credential?.headers ?? {}), [NONCE_HEADER]: bytesToHex(nonce) },
            signal: ctl.signal,
        }).catch((e: unknown) => {
            throw new UnansweredRead(base, path, null, e);
        });
        if (!res.ok) throw new UnansweredRead(base, path, res.status);
        const bytes = new Uint8Array(
            await res.arrayBuffer().catch((e: unknown) => {
                throw new UnansweredRead(base, path, null, e);
            }),
        );
        const att = parseAttestation(res.headers.get(ATTEST_HEADER));
        const vouch =
            att && chain && verifyAttestation(chain, 'GET', path, nonce, bytes, att)
                ? { key: att.key, height: att.height }
                : null;
        // The key a submission to this node is sealed to: the one that
        // attested this read, when it is a key of the set this wallet counts.
        const counted = vouch !== null && (usableSet(chain)?.set.some((m) => m.key === vouch.key) ?? false);
        noteAttestation(base, counted ? vouch!.key : null, chain);
        // An answer that will not open is this node's own only where a key
        // the wallet counts signed it (`api/transport.ts::answerBody`).
        const opened = answerBody(base, path, res.headers.get(SEALED_HEADER), bytes, credential?.opener, () => counted);
        const body = JSON.parse(new TextDecoder().decode(opened)) as T;
        return { body, vouch };
    } finally {
        clearTimeout(timer);
    }
}

/**
 * Keep the known set current for `chain`, given the answers of every declared
 * node to a vouched `/network`.
 *
 * - `anchor` (a declared fingerprint) with no known set, or a NEW declaration
 *   (not the one the known set descends from): adopt the set a node serves
 *   whose fingerprint IS the anchor.
 * - A known set: a served fingerprint vouched by more than two thirds of it
 *   is adopted — the same one re-confirms it, a new one replaces it.
 * - A known set past the age limit that IS its declaration: adopted again from
 *   a node serving that fingerprint.
 * - `trustFirst` (the member's own node) with nothing known: the first set.
 */
export function followSet(
    chain: string,
    answers: VouchedAnswer[],
    anchor: string | null,
    trustFirst: boolean,
    now = Date.now(),
): KnownSet | null {
    if (!chain) return get(knownSet);
    let known = get(knownSet);
    if (known && known.chain !== chain) known = null;
    // A set past the age limit confirms nothing, and that includes itself.
    // Its keys may be the leaked keys of validators long gone, and the set
    // they vouch for is the set they would choose: counted, the limit would
    // be walked past by the very signatures it exists to distrust. A stale
    // set is followed again only from a fresh declaration, the anchor branch
    // below, which a member makes by re-declaring the network, or from the
    // declaration it descends from when it still names it (the stale branch).
    const stale = known !== null && now - known.confirmedAt > SET_MAX_AGE_MS;
    const served = answers.map((a) => ({ answer: a, set: servedSet(a.body) }));

    if (anchor && (!known || known.anchor !== anchor)) {
        const match = served.find((s) => s.set?.fingerprint === anchor);
        if (match?.set) {
            const next = { chain, fingerprint: anchor, set: match.set.set, confirmedAt: now, anchor };
            knownSet.set(next);
            return next;
        }
        if (!known) return null;
    }

    if (!known) {
        const first = served.find((s) => s.set !== null)?.set;
        if (trustFirst && first) {
            const next = { chain, fingerprint: first.fingerprint, set: first.set, confirmedAt: now, anchor: null };
            knownSet.set(next);
            return next;
        }
        return null;
    }

    if (stale) {
        // **Staleness says nobody re-confirmed the set, not that the member
        // stopped meaning it.** A set that IS the declaration it descends from
        // is adopted again from a node serving that fingerprint, and its age
        // starts over: the declaration is the member's word, and what a node
        // serves is checked against it, never trusted. A set that has since
        // moved by signatures is not pulled back by a declaration already
        // spent (`recheckValidators` is the member's way to say it again).
        if (anchor && known.anchor === anchor && known.fingerprint === anchor && served.some((s) => s.set?.fingerprint === anchor)) {
            const next = { ...known, confirmedAt: now };
            knownSet.set(next);
            return next;
        }
        return known;
    }
    const vouched: Vouched<{ fingerprint: string; set: SetMember[] }>[] = [];
    for (const s of served) {
        if (s.answer.vouch && s.set) vouched.push({ ...s.answer.vouch, value: s.set });
    }
    const agreed = quorumValue(vouched, known.set, (a, b) => a.fingerprint === b.fingerprint, 2, 3);
    if (!agreed) return known;
    const next = { chain, fingerprint: agreed.fingerprint, set: agreed.set, confirmedAt: now, anchor: known.anchor };
    knownSet.set(next);
    return next;
}

/**
 * The voting power of the known set whose keys signed at least one of these
 * answers, and the set's total. A key outside the set counts nothing, a key
 * on several nodes counts once — the rule `quorumValue` counts by.
 */
export function coveredPower(set: SetMember[], answers: (VouchedAnswer | null)[]): { covered: number; total: number } {
    const signers = new Set(answers.flatMap((a) => (a?.vouch ? [a.vouch.key] : [])));
    return {
        covered: set.filter((m) => signers.has(m.key)).reduce((n, m) => n + m.power, 0),
        total: set.reduce((n, m) => n + m.power, 0),
    };
}

/**
 * **What one declared node answered a vouched read**: the value its answer
 * carries where a validator's attestation verified over it (`vouch`, with
 * whether that key is in the known set), or why there is none: no credential
 * to ask it with, no answer, an answer no validator signed, or a body the read
 * does not take.
 */
export interface NodeRead<T> {
    url: string;
    value: T | null;
    vouch: { key: string; height: number } | null;
    inSet: boolean;
    fault: 'no-credential' | 'unreachable' | 'unsigned' | 'unreadable' | null;
}

/**
 * Ask every declared node the same question and return the value validators
 * holding more than a third of the known set vouched for, or null — no usable
 * set, too few answers, or answers that disagree. `pick` reduces an answer to
 * the value compared (null drops it); `credentialFor(url)` authenticates
 * each request (`null` for a public read, `undefined` to skip that node), and
 * must ask the reading node exactly as the screen's own reads do, or a lying
 * node could tell the checked read from the shown one. The values compared are
 * the OPENED answers: each node seals its own envelope, so two honest
 * envelopes never match while the figures inside them do.
 */
export async function confirmedRead<T>(
    nodes: string[],
    path: string,
    chain: string,
    pick: (body: any) => T | null,
    same: (a: T, b: T) => boolean,
    credentialFor: (url: string) => SignedRead | null | undefined = () => null,
    /** Told why nothing was confirmed, and how many nodes answered at all
     *  (null where none was asked): **silence is not health**, and a mark
     *  that says "not confirmed" without a cause cannot be told from a node
     *  that is down, a credential that is missing or two honest nodes a block
     *  apart. */
    report: (why: string, answered: number | null) => void = () => {},
    /** Told the height the vouched answers were read at
     *  (`attest.ts::referenceHeight`), null when too few answered: what a
     *  screen's figures are compared at, so a node merely behind is told from
     *  one that lies (`confirm.ts`). */
    onReference: (height: number | null) => void = () => {},
    /** Told what each node answered, in the order the nodes were given
     *  (`NodeRead`): what a screen names when the answers disagree. */
    onEach: (reads: NodeRead<T>[]) => void = () => {},
): Promise<T | null> {
    const set = usableSet(chain);
    if (!set) {
        report('no usable validator set for this chain', null);
        return null;
    }
    const skipped: string[] = [];
    const failed: string[] = [];
    const answers = await Promise.all(
        nodes.map(async (url) => {
            const credential = credentialFor(url);
            if (credential === undefined) {
                skipped.push(url);
                return null;
            }
            try {
                return await vouchedGet(url, path, chain, credential ?? undefined);
            } catch (e) {
                failed.push(`${url} (${String((e as Error)?.message ?? e).slice(0, 60)})`);
                return null;
            }
        }),
    );
    const vouched: Vouched<T>[] = [];
    const unvouched: string[] = [];
    const reads: NodeRead<T>[] = [];
    nodes.forEach((url, i) => {
        const a = answers[i];
        const read: NodeRead<T> = { url, value: null, vouch: null, inSet: false, fault: null };
        reads.push(read);
        if (!a) {
            read.fault = skipped.includes(url) ? 'no-credential' : 'unreachable';
            return;
        }
        if (!a.vouch) {
            unvouched.push(url);
            read.fault = 'unsigned';
            return;
        }
        read.vouch = a.vouch;
        read.inSet = set.set.some((m) => m.key === a.vouch!.key);
        const value = pick(a.body);
        if (value !== null) {
            read.value = value;
            vouched.push({ ...a.vouch, value });
        } else {
            read.fault = 'unreadable';
        }
    });
    onEach(reads);
    const reference = referenceHeight(vouched, set.set);
    if (reference !== null) noteConfirmedHeight(chain, reference);
    onReference(reference);
    const value = quorumValue(vouched, set.set, same);
    if (value === null) {
        report(
            `no quorum on ${path}: ${vouched.length} vouched answer(s) of ${nodes.length} node(s)` +
                `${skipped.length ? `; no credential for ${skipped.join(', ')}` : ''}` +
                `${failed.length ? `; unreachable ${failed.join(', ')}` : ''}` +
                `${unvouched.length ? `; answered without a signature: ${unvouched.join(', ')}` : ''}` +
                `; ${vouched.filter((v) => set.set.some((m) => m.key === v.key)).length} of ${vouched.length} signed with a key in the known set of ${set.set.length}` +
                `; distinct values ${new Set(vouched.map((v) => JSON.stringify(v.value))).size}`,
            answers.filter((a) => a !== null).length,
        );
    }
    return value;
}
