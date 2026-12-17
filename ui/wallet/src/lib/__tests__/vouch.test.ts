/**
 * Following the validator set: learnt from a declared fingerprint, never from
 * a node, and moved only when validators holding more than two thirds of the
 * set the wallet already knows vouch for the new one.
 *
 * Mutation that bites: adopt a served set at a third instead of two thirds —
 * one colluding pair of four swaps in a set of their own keys, and every
 * confirmation after that is theirs.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

import { attestDigest, setFingerprint, type SetMember } from '../attest';
import { bytesToHex, derivePublicKey, hexToBytes, signDigest } from '../crypto';
import { seal } from '../sealed';
import {
    confirmedHeights,
    confirmedRead,
    coveredPower,
    followSet,
    knownSet,
    lastConfirmedHeight,
    noteConfirmedHeight,
    offerAnchor,
    recheckValidators,
    takeOfferedAnchor,
    usableSet,
    SET_MAX_AGE_MS,
    type AnchorReplaces,
    type VouchedAnswer,
} from '../vouch';

const CHAIN = 'edet-test';
const k = (c: string) => c.repeat(64);
const OLD: SetMember[] = ['a', 'b', 'c', 'd'].map((c) => ({ key: k(c), power: 1 }));
/** d rotated its key to e. */
const NEW: SetMember[] = ['a', 'b', 'c', 'e'].map((c) => ({ key: k(c), power: 1 }));
/** What a colluding pair would like the wallet to count with. */
const THEIRS: SetMember[] = ['a', 'b'].map((c) => ({ key: k(c), power: 1 }));

const served = (set: SetMember[], by: string | null, height = 100): VouchedAnswer => ({
    body: { chain_id: CHAIN, validator_set: set },
    vouch: by ? { key: k(by), height } : null,
});

beforeEach(() => {
    knownSet.set(null);
});

describe('anchoring', () => {
    it('adopts the set a node serves only when it hashes to the declared fingerprint', () => {
        expect(followSet(CHAIN, [served(THEIRS, null)], setFingerprint(OLD), false)).toBeNull();
        const k1 = followSet(CHAIN, [served(THEIRS, null), served(OLD, null)], setFingerprint(OLD), false);
        expect(k1?.fingerprint).toBe(setFingerprint(OLD));
    });

    it('with nothing declared, adopts nothing — unless the member runs the node', () => {
        expect(followSet(CHAIN, [served(OLD, null)], null, false)).toBeNull();
        expect(followSet(CHAIN, [served(OLD, null)], null, true)?.fingerprint).toBe(setFingerprint(OLD));
    });

    it('recomputes the fingerprint rather than trusting one the node states', () => {
        const lying = { body: { chain_id: CHAIN, validator_set: THEIRS, validator_set_fingerprint: setFingerprint(OLD) }, vouch: null };
        expect(followSet(CHAIN, [lying], setFingerprint(OLD), false)).toBeNull();
    });
});

describe('following a change', () => {
    beforeEach(() => {
        knownSet.set({ chain: CHAIN, fingerprint: setFingerprint(OLD), set: OLD, confirmedAt: 0, anchor: null });
    });

    it('adopts a new set that three of four known validators vouch for', () => {
        const next = followSet(CHAIN, [served(NEW, 'a'), served(NEW, 'b'), served(NEW, 'c')], null, false, 5);
        expect(next?.fingerprint).toBe(setFingerprint(NEW));
        expect(next?.confirmedAt).toBe(5);
    });

    it('does not adopt one that two of four vouch for', () => {
        const next = followSet(CHAIN, [served(THEIRS, 'a'), served(THEIRS, 'b'), served(OLD, 'c')], null, false, 5);
        expect(next?.fingerprint).toBe(setFingerprint(OLD));
        expect(next?.confirmedAt).toBe(0);
    });

    it('does not count a vouch by a key outside the known set', () => {
        const next = followSet(CHAIN, [served(NEW, 'a'), served(NEW, 'b'), served(NEW, 'e')], null, false, 5);
        expect(next?.fingerprint).toBe(setFingerprint(OLD));
    });

    it('re-confirms the known set when two thirds vouch for it unchanged', () => {
        followSet(CHAIN, [served(OLD, 'a'), served(OLD, 'b'), served(OLD, 'd')], null, false, 7);
        expect(get(knownSet)?.confirmedAt).toBe(7);
    });
});

describe('staleness', () => {
    it('a set nobody re-confirmed for longer than the limit confirms nothing', () => {
        knownSet.set({ chain: CHAIN, fingerprint: setFingerprint(OLD), set: OLD, confirmedAt: 0, anchor: null });
        expect(usableSet(CHAIN, SET_MAX_AGE_MS)).not.toBeNull();
        expect(usableSet(CHAIN, SET_MAX_AGE_MS + 1)).toBeNull();
        expect(usableSet('another-chain', 1)).toBeNull();
    });

    /**
     * Mutation that bites: count the known set's vouches whatever its age —
     * three of four keys of a set a month stale, possibly leaked keys of
     * validators long gone, vouch for it and it is fresh again.
     */
    it('a stale set is not revived by its own keys vouching for it', () => {
        knownSet.set({ chain: CHAIN, fingerprint: setFingerprint(OLD), set: OLD, confirmedAt: 0, anchor: null });
        const late = SET_MAX_AGE_MS + 1;
        const same = followSet(CHAIN, [served(OLD, 'a'), served(OLD, 'b'), served(OLD, 'c')], null, false, late);
        expect(same?.confirmedAt).toBe(0);
        expect(usableSet(CHAIN, late)).toBeNull();
        // Nor replaced by a set they vouch for.
        const theirs = followSet(CHAIN, [served(THEIRS, 'a'), served(THEIRS, 'b'), served(THEIRS, 'c')], null, false, late);
        expect(theirs?.fingerprint).toBe(setFingerprint(OLD));
        expect(usableSet(CHAIN, late)).toBeNull();
        // A fresh declaration is the way back: the anchor branch adopts the
        // set a node serves under it, whatever the old set's age.
        const next = followSet(CHAIN, [served(NEW, null)], setFingerprint(NEW), false, late);
        expect(next?.fingerprint).toBe(setFingerprint(NEW));
        expect(usableSet(CHAIN, late)).not.toBeNull();
    });

    it('a set inside the limit still follows its own re-confirmation', () => {
        knownSet.set({ chain: CHAIN, fingerprint: setFingerprint(OLD), set: OLD, confirmedAt: 0, anchor: null });
        followSet(CHAIN, [served(OLD, 'a'), served(OLD, 'b'), served(OLD, 'c')], null, false, SET_MAX_AGE_MS);
        expect(get(knownSet)?.confirmedAt).toBe(SET_MAX_AGE_MS);
    });
});

describe('an anchor carried by a pay QR', () => {
    const v = 'ef'.repeat(32);
    const take = (into: string[]) => (f: string) => into.push(f);

    it('is taken by a wallet with no anchor of its own, on the same chain', () => {
        const got: string[] = [];
        expect(offerAnchor(CHAIN, v, CHAIN, null, take(got))).toBe(true);
        expect(got).toEqual([v]);
    });

    it('is not taken on another chain, over a declared anchor, or over a usable set', () => {
        const got: string[] = [];
        expect(offerAnchor('elsewhere', v, CHAIN, null, take(got))).toBe(false);
        expect(offerAnchor(CHAIN, v, CHAIN, 'ab'.repeat(32), take(got))).toBe(false);
        const now = 5 * SET_MAX_AGE_MS;
        knownSet.set({ chain: CHAIN, fingerprint: setFingerprint(OLD), set: OLD, confirmedAt: now - SET_MAX_AGE_MS, anchor: null });
        expect(offerAnchor(CHAIN, v, CHAIN, null, take(got), now)).toBe(false);
        expect(got).toEqual([]);
    });

    /**
     * **A set past the age limit is the one way back, and a QR is a fresh
     * declaration.** It confirms nothing and its own keys cannot revive it, so
     * the network status tells the member to scan a pay code. Mutation that
     * bites: drop the stale branch of `offerAnchor` (refuse over any known
     * set) and the first two cases find nothing offered.
     */
    describe('over a set past the age limit', () => {
        const late = 5 * SET_MAX_AGE_MS;
        const offered: Array<[string, AnchorReplaces]> = [];
        const collect = (f: string, r: AnchorReplaces) => void offered.push([f, r]);
        beforeEach(() => {
            offered.length = 0;
            const anchor = setFingerprint(OLD);
            knownSet.set({ chain: CHAIN, fingerprint: anchor, set: OLD, confirmedAt: late - SET_MAX_AGE_MS - 1, anchor });
        });

        it('is offered, saying it replaces a stale set', () => {
            expect(usableSet(CHAIN, late)).toBeNull();
            expect(offerAnchor(CHAIN, v, CHAIN, null, collect, late)).toBe(true);
            expect(offered).toEqual([[v, 'stale']]);
        });

        it('is offered over the spent declaration the stale set descends from', () => {
            expect(offerAnchor(CHAIN, v, CHAIN, setFingerprint(OLD), collect, late)).toBe(true);
            expect(offered).toEqual([[v, 'stale']]);
        });

        it('is not offered over a declaration the member made since', () => {
            expect(offerAnchor(CHAIN, v, CHAIN, 'ab'.repeat(32), collect, late)).toBe(false);
            expect(offered).toEqual([]);
        });

        it('once accepted, is adopted from a node that serves it, the same fingerprint included', () => {
            // The set did not change while the member was away: the QR names
            // the very fingerprint the stale set descends from.
            const same = setFingerprint(OLD);
            const written: string[] = [];
            takeOfferedAnchor(same, 'stale', (f) => written.push(f));
            expect(written).toEqual([same]);
            const k = followSet(CHAIN, [served(OLD, null)], same, false, late);
            expect(k?.fingerprint).toBe(same);
            expect(usableSet(CHAIN, late)).not.toBeNull();
        });
    });
});

describe('a declaration is used once', () => {
    it('the same old declaration does not pull a wallet back to the set it named', () => {
        // Anchored on OLD, then followed to NEW by three of four signatures.
        const anchor = setFingerprint(OLD);
        followSet(CHAIN, [served(OLD, null)], anchor, false, 1);
        followSet(CHAIN, [served(NEW, 'a'), served(NEW, 'b'), served(NEW, 'c')], anchor, false, 2);
        expect(get(knownSet)?.fingerprint).toBe(setFingerprint(NEW));
        // A node serves the OLD set again, unsigned by anything current — as
        // one would, holding keys of validators long gone. The declaration
        // still names it, and must not re-adopt it or reset its age.
        const after = followSet(CHAIN, [served(OLD, null)], anchor, false, 3);
        expect(after?.fingerprint).toBe(setFingerprint(NEW));
        expect(after?.confirmedAt).toBe(2);
    });

    it('a NEW declaration re-anchors', () => {
        followSet(CHAIN, [served(OLD, null)], setFingerprint(OLD), false, 1);
        const next = followSet(CHAIN, [served(NEW, null)], setFingerprint(NEW), false, 9);
        expect(next?.fingerprint).toBe(setFingerprint(NEW));
        expect(next?.confirmedAt).toBe(9);
    });
});

describe('a stale set under the declaration it descends from', () => {
    const late = 5 * SET_MAX_AGE_MS;
    const anchor = setFingerprint(OLD);
    const stale = (fingerprint: string, set: SetMember[]) =>
        knownSet.set({ chain: CHAIN, fingerprint, set, confirmedAt: late - SET_MAX_AGE_MS - 1, anchor });

    /**
     * **Staleness says nobody re-confirmed the set, not that the member
     * stopped meaning it.** The declaration is the member's word: a node that
     * serves the very set it names is adopted, and the age starts over.
     *
     * Mutation that bites: return the stale set unchanged whenever the
     * declaration equals the one it descends from (the stale guard alone)
     * and the first case finds the age untouched.
     */
    it('is adopted again from a node serving the declared fingerprint', () => {
        stale(anchor, OLD);
        expect(usableSet(CHAIN, late)).toBeNull();
        const next = followSet(CHAIN, [served(OLD, null)], anchor, false, late);
        expect(next?.fingerprint).toBe(anchor);
        expect(next?.confirmedAt).toBe(late);
        expect(next?.anchor).toBe(anchor);
        expect(usableSet(CHAIN, late)).not.toBeNull();
    });

    it('waits when no node serves the declared fingerprint, and a set only its own keys vouch for does not revive it', () => {
        stale(anchor, OLD);
        const same = followSet(CHAIN, [served(THEIRS, null), served(NEW, 'a'), served(NEW, 'b'), served(NEW, 'c')], anchor, false, late);
        expect(same?.fingerprint).toBe(anchor);
        expect(same?.confirmedAt).toBe(late - SET_MAX_AGE_MS - 1);
        expect(usableSet(CHAIN, late)).toBeNull();
    });

    it('does not pull back a set that has since moved by signatures: that declaration is spent', () => {
        // Followed from OLD to NEW by signatures, then left a month.
        stale(setFingerprint(NEW), NEW);
        const after = followSet(CHAIN, [served(OLD, null)], anchor, false, late);
        expect(after?.fingerprint).toBe(setFingerprint(NEW));
        expect(usableSet(CHAIN, late)).toBeNull();
    });

    it('another fingerprint still needs the explicit offer', () => {
        stale(anchor, OLD);
        const v = 'ef'.repeat(32);
        expect(followSet(CHAIN, [served(NEW, null)], anchor, false, late)?.fingerprint).toBe(anchor);
        expect(offerAnchor(CHAIN, v, CHAIN, anchor, () => undefined, late)).toBe(true);
    });

    /**
     * **Re-checking from Network looks first and forgets after.** The set is
     * replaced only once a node serves one carrying the declared fingerprint;
     * where the set moved by signatures and nobody serves the declaration any
     * more, the set held stays as it is and the member is told.
     *
     * Mutation that bites: forget the set before looking (`knownSet.set(null)`
     * ahead of the search in `recheckValidators`) and the second case finds
     * no set held.
     */
    it('is re-anchored by the Network action from a node serving the declaration', () => {
        stale(setFingerprint(NEW), NEW);
        expect(recheckValidators(CHAIN, anchor, [served(OLD, null)], late)).toBe(true);
        const next = get(knownSet);
        expect(next?.fingerprint).toBe(anchor);
        expect(next?.confirmedAt).toBe(late);
        expect(next?.anchor).toBe(anchor);
    });

    it('changes nothing over a set that moved when no node serves the declared fingerprint', () => {
        stale(setFingerprint(NEW), NEW);
        const before = get(knownSet);
        expect(recheckValidators(CHAIN, anchor, [served(NEW, 'a'), served(NEW, 'b'), served(THEIRS, null)], late)).toBe(false);
        expect(get(knownSet)).toEqual(before);
        expect(get(knownSet)?.set).toEqual(NEW);
    });

    it('changes nothing when no node answered', () => {
        stale(setFingerprint(NEW), NEW);
        const before = get(knownSet);
        expect(recheckValidators(CHAIN, anchor, [], late)).toBe(false);
        expect(get(knownSet)).toEqual(before);
    });
});

describe('the power the declared nodes answer for', () => {
    it('counts each set key once and nothing outside the set', () => {
        const answers = [served(OLD, 'a'), served(OLD, 'a'), served(OLD, 'e'), served(OLD, null), null];
        expect(coveredPower(OLD, answers)).toEqual({ covered: 1, total: 4 });
        expect(coveredPower(OLD, [served(OLD, 'a'), served(OLD, 'b')])).toEqual({ covered: 2, total: 4 });
    });
});

describe('a confirmed read of sealed answers', () => {
    afterEach(() => vi.unstubAllGlobals());

    /** **Each node seals its own envelope, so the envelopes never match; the
     *  answers inside them do.** Each attestation is checked over the envelope
     *  its node served, and the figures compared are the ones opened from it.
     *
     *  Mutation that bites: in `vouchedGet`, parse the bytes as they arrived
     *  instead of what `answerBody` opened; no figure is found in an envelope
     *  and nothing confirms. Or check the attestation over the opened body;
     *  no answer is vouched. Or, in `confirmedRead`, drop the
     *  `noteConfirmedHeight` call; the remembered height stays null and no
     *  request is ever told the ledger has moved on. */
    it('vouches each envelope as served and compares what was sealed inside', async () => {
        confirmedHeights.set({});
        const validators = [1, 2, 3].map((i) => {
            const secret = new Uint8Array(32).fill(i);
            return { url: `http://n${i}.test`, secret, key: bytesToHex(Uint8Array.from(derivePublicKey(secret))) };
        });
        const set = validators.map((v) => ({ key: v.key, power: 1 }));
        knownSet.set({ chain: CHAIN, fingerprint: setFingerprint(set), set, confirmedAt: Date.now(), anchor: null });
        const mine = new Uint8Array(32).fill(9);
        const opener = { key: Uint8Array.from(derivePublicKey(mine)), secret: mine, chain: CHAIN };
        const envelopes = new Set<string>();
        vi.stubGlobal(
            'fetch',
            vi.fn(async (url: string, init?: RequestInit) => {
                const v = validators.find((x) => url.startsWith(x.url))!;
                const path = url.slice(v.url.length);
                const nonce = hexToBytes((init?.headers as Record<string, string>)['x-edet-attest-nonce']);
                const bytes = seal(CHAIN, opener.key, new TextEncoder().encode('{"debt":5}'));
                envelopes.add(bytesToHex(bytes));
                const sig = bytesToHex(Uint8Array.from(signDigest(attestDigest(CHAIN, 7, 'GET', path, nonce, bytes), v.secret)));
                return {
                    ok: true,
                    status: 200,
                    headers: new Headers({ 'x-edet-attest': `7.${v.key}.${sig}`, 'x-edet-sealed': 'v1' }),
                    arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
                } as unknown as Response;
            }),
        );
        const value = await confirmedRead(
            validators.map((v) => v.url),
            '/member/1',
            CHAIN,
            (body: any) => (typeof body?.debt === 'number' ? body.debt : null),
            (a, b) => a === b,
            () => ({ headers: { 'x-edet-viewer': '1' }, opener }),
        );
        expect(envelopes.size).toBe(3);
        expect(value).toBe(5);
        // The height the vouched answers were read at is remembered, per
        // chain: it is what the recovery card's "moved on" verdict stands on.
        expect(lastConfirmedHeight(CHAIN)).toBe(7);
    });
});

describe('the highest confirmed height', () => {
    beforeEach(() => confirmedHeights.set({}));

    it('is kept per chain, never lowered, and ignores what is not a height', () => {
        expect(lastConfirmedHeight(CHAIN)).toBeNull();
        noteConfirmedHeight(CHAIN, 900);
        noteConfirmedHeight(CHAIN, 1000);
        noteConfirmedHeight(CHAIN, 950);
        noteConfirmedHeight(CHAIN, -1);
        noteConfirmedHeight(CHAIN, 1.5);
        noteConfirmedHeight(CHAIN, Number.NaN);
        expect(lastConfirmedHeight(CHAIN)).toBe(1000);
        expect(lastConfirmedHeight('edet-other')).toBeNull();
        expect(JSON.parse(localStorage.getItem('edet-confirmed-heights') ?? '{}')).toEqual({ [CHAIN]: 1000 });
    });
});
