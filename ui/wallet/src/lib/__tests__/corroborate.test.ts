/**
 * **The acceptance rule acts on the validators' word, not the reading node's.**
 *
 * Four validators of equal power, each running a node that signs what it
 * answers (`attest.ts`). The attack is a node that reports the honest
 * commitment and serves a buyer's row of its own making. Every declared node
 * is asked; the rule acts only when validators holding more than a third of
 * the power vouched for readings that decide the same way.
 *
 * The sharpest case is a declared set that LIES TOGETHER: every URL the member
 * declared is run by one validator. Before signatures counted power, the
 * declared set's agreement was the whole check, and it signed; now one
 * validator's signature is a quarter of the power however many nodes carry it.
 *
 * Mutation that bites: count answering NODES instead of the power of the keys
 * that signed (or skip the set check) — the collusion case signs.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../actors', async () => {
    const { writable } = await import('svelte/store');
    return {
        currentActorId: writable<number | null>(1),
        keyring: writable({}),
        holdsSecret: (id: number) => id === 1,
        heldSecret: () => new Uint8Array(32).fill(7),
        setNickname: () => {},
    };
});
vi.mock('../background', () => ({ notifySigned: vi.fn(async () => {}) }));
vi.mock('../submit', () => ({
    checkPending: vi.fn(async () => ({ ok: true })),
    signPending: vi.fn(async () => true),
    declinePending: vi.fn(async () => true),
    // Whether a served digest covers what it shows is `blind-signing.test.ts`'s
    // subject; these fixtures carry placeholder digests.
    pendingCoverage: vi.fn(() => 'covers'),
    rejectionMessage: (code: string) => code,
}));

import * as submit from '../submit';
import { currentActorId } from '../actors';
import { customChainId, customNodeUrl, membersList, myMember, networkId, networkView, paramsView } from '../node';
import { viewerChain } from '../viewer';
import { autoDecisions, CORROBORATION_RETRY_MS, processEntry, stopAcceptance } from '../autosign';
import { corroborate } from '../corroborate';
import { knownSet } from '../vouch';
import { attestDigest, setFingerprint } from '../attest';
import { bytesToHex, derivePublicKey, hexToBytes, signDigest } from '../crypto';
import { seal } from '../sealed';
import { DEFAULT_POLICY, setPolicy } from '../policy';
import { resetPricing } from '../pricing';
import type { MemberSummary, PendingEntryView } from '../api';

const CHAIN = 'edet-test';
/** The acting member's key: `heldSecret` answers seven-filled bytes. */
const MEMBER_KEY = Uint8Array.from(derivePublicKey(new Uint8Array(32).fill(7)));
const HEIGHT = 500;

/** A validator: its consensus secret, and the node URL it runs. */
const V = ['a', 'b', 'c', 'd'].map((n, i) => ({
    url: `http://node-${n}.test`,
    secret: new Uint8Array(32).fill(i + 1),
    key: bytesToHex(Uint8Array.from(derivePublicKey(new Uint8Array(32).fill(i + 1)))),
}));
const SET = V.map((v) => ({ key: v.key, power: 1 }));

const WELL_BACKED = { backing: 5000, capacity: 4950, debt: 50, open_default: 0, d_in: 80, d_out: 80 };
/** The same buyer as the ledger has them: nobody backs them and they owe. */
const THE_TRUTH = { backing: 0, capacity: 0, debt: 900, open_default: 400, d_in: 900, d_out: 0 };

const row = (id: number, figures: Record<string, number>): MemberSummary =>
    ({ id, address: `0x${String(id).repeat(40).slice(0, 40)}`, keys: ['aa'.repeat(32)], status: 'active', ...figures }) as MemberSummary;
const detail = (id: number, figures: Record<string, number>) => ({ id, ...figures, is_validator: false, owed: [], owes: [] });

const entry = (tx: Record<string, any>): PendingEntryView =>
    ({
        digest: 'cd'.repeat(32),
        tx,
        nonce: Array(16).fill(0),
        not_after_epoch: 30,
        required: [{ Member: 1 }, { Member: 2 }],
        min_sigs: 2,
        signed_by: [{ Member: 2 }],
        initiator: 2,
        created_secs: 0,
    }) as PendingEntryView;

const SALE = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 30 } };
const PARAMS = { governed: [{ key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null }], v_base: 1000, dust: 0.01 };
const NET = { chain_id: CHAIN, epoch: 100, cover_horizon_epochs: 365, min_maturity_epochs: 30, dust: 0.01 };

/** What each node answers for the buyer; a node absent here is silent. The
 *  node at `forger`'s URL, if any, is run by that validator whatever the URL. */
let buyerAt: Record<string, Record<string, number> | 'silent'> = {};
/** Which validator's key signs at each URL (a lying operator may run several URLs). */
let signerAt: Record<string, (typeof V)[number]> = {};

function answer(url: string, path: string): unknown | undefined {
    const buyer = buyerAt[url];
    if (buyer === undefined || buyer === 'silent') return undefined;
    if (path === '/network') return NET;
    if (path === '/params') return PARAMS;
    if (path === '/member/2') return detail(2, buyer);
    if (path === '/member/1') return detail(1, WELL_BACKED);
    return undefined;
}

beforeEach(() => {
    vi.clearAllMocks();
    stopAcceptance();
    vi.stubGlobal(
        'fetch',
        vi.fn(async (url: string, init?: RequestInit) => {
            const base = Object.keys(signerAt).find((u) => url.startsWith(u));
            if (!base) throw new TypeError('unreachable');
            const path = url.slice(base.length);
            const body = answer(base, path);
            if (body === undefined) throw new TypeError('silent');
            const headers = (init?.headers ?? {}) as Record<string, string>;
            // A signed read is answered sealed to the member that signed it,
            // and the validator signs the envelope as served.
            const signed = headers['x-edet-viewer'] !== undefined;
            const plain = new TextEncoder().encode(JSON.stringify(body));
            const bytes = signed ? seal(CHAIN, MEMBER_KEY, plain) : plain;
            const nonce = headers['x-edet-attest-nonce'];
            const v = signerAt[base];
            const sig = bytesToHex(Uint8Array.from(signDigest(attestDigest(CHAIN, HEIGHT, 'GET', path, hexToBytes(nonce), bytes), v.secret)));
            return {
                ok: true,
                status: 200,
                headers: {
                    get: (h: string) =>
                        h === 'x-edet-attest' ? `${HEIGHT}.${v.key}.${sig}` : h === 'x-edet-sealed' && signed ? 'v1' : null,
                },
                arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
                json: async () => body,
            } as unknown as Response;
        }),
    );
    networkId.set('custom');
    customNodeUrl.set(V.map((v) => v.url).join(' '));
    customChainId.set(CHAIN);
    viewerChain.set(CHAIN);
    knownSet.set({ chain: CHAIN, fingerprint: setFingerprint(SET), set: SET, confirmedAt: Date.now(), anchor: null });
    currentActorId.set(1);
    // The reading node — the stores — serves the forged row.
    membersList.set([row(1, WELL_BACKED), row(2, WELL_BACKED)]);
    paramsView.set(PARAMS as any);
    networkView.set(NET as any);
    myMember.set({ id: 1, is_validator: false, owed: [], owes: [] } as any);
    autoDecisions.set([]);
    window.localStorage.clear();
    setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000 });
    resetPricing();
    // Node a lies; b, c and d serve the ledger as it is.
    signerAt = Object.fromEntries(V.map((v) => [v.url, v]));
    buyerAt = { [V[0].url]: WELL_BACKED, [V[1].url]: THE_TRUTH, [V[2].url]: THE_TRUTH, [V[3].url]: THE_TRUTH };
});

afterEach(() => {
    vi.unstubAllGlobals();
});

describe('a node that reports the honest commitment and a forged row', () => {
    it('does not get a signature when the other validators vouch for the ledger as it is', async () => {
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('signs when validators holding more than a third vouch for the same reading', async () => {
        buyerAt = { [V[0].url]: WELL_BACKED, [V[1].url]: WELL_BACKED, [V[2].url]: 'silent', [V[3].url]: 'silent' };
        expect(await processEntry(entry(SALE))).toBe('signed');
    });

    it('does not auto-decline on one validator\'s word either', async () => {
        membersList.set([row(1, WELL_BACKED), row(2, THE_TRUTH)]);
        buyerAt = { [V[0].url]: THE_TRUTH, [V[1].url]: WELL_BACKED, [V[2].url]: WELL_BACKED, [V[3].url]: 'silent' };
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.declinePending).not.toHaveBeenCalled();
    });
});

describe('a declared set that lies together', () => {
    it('is one validator\'s word however many URLs it answers on', async () => {
        // Every URL the member declared is run by validator a.
        const liar = V[0];
        const urls = ['http://x.test', 'http://y.test', 'http://z.test'];
        customNodeUrl.set(urls.join(' '));
        signerAt = Object.fromEntries(urls.map((u) => [u, liar]));
        buyerAt = Object.fromEntries(urls.map((u) => [u, WELL_BACKED]));
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('signs for a key the set does not list nothing, however many nodes carry it', async () => {
        const stranger = { url: 'http://s.test', secret: new Uint8Array(32).fill(99), key: bytesToHex(Uint8Array.from(derivePublicKey(new Uint8Array(32).fill(99)))) };
        const urls = ['http://s1.test', 'http://s2.test', 'http://s3.test'];
        customNodeUrl.set(urls.join(' '));
        signerAt = Object.fromEntries(urls.map((u) => [u, stranger]));
        buyerAt = Object.fromEntries(urls.map((u) => [u, WELL_BACKED]));
        expect(await processEntry(entry(SALE))).toBe('left');
    });
});

describe('what it needs before it believes anything', () => {
    it('acts on nothing without a validator set', async () => {
        buyerAt = Object.fromEntries(V.map((v) => [v.url, WELL_BACKED]));
        knownSet.set(null);
        expect(await processEntry(entry(SALE))).toBe('left');
    });

    it('acts on nothing with a set nobody has re-confirmed for a month', async () => {
        buyerAt = Object.fromEntries(V.map((v) => [v.url, WELL_BACKED]));
        knownSet.set({ chain: CHAIN, fingerprint: setFingerprint(SET), set: SET, confirmedAt: Date.now() - 31 * 24 * 3600 * 1000, anchor: null });
        expect(await processEntry(entry(SALE))).toBe('left');
    });

    it('acts on nothing when the network is silent', async () => {
        buyerAt = Object.fromEntries(V.map((v) => [v.url, 'silent']));
        expect(await processEntry(entry(SALE))).toBe('left');
    });

    it('does not ask again on every poll once refused, and asks again after a pause', async () => {
        const now = vi.spyOn(Date, 'now').mockReturnValue(1_000_000);
        knownSet.set({ chain: CHAIN, fingerprint: setFingerprint(SET), set: SET, confirmedAt: 1_000_000, anchor: null });
        const calls = () => vi.mocked(fetch).mock.calls.length;
        expect(await processEntry(entry(SALE))).toBe('left');
        const asked = calls();
        expect(asked).toBeGreaterThan(0);
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(calls()).toBe(asked);
        now.mockReturnValue(1_000_000 + CORROBORATION_RETRY_MS + 1);
        buyerAt = Object.fromEntries(V.map((v) => [v.url, WELL_BACKED]));
        expect(await processEntry(entry(SALE))).toBe('signed');
        now.mockRestore();
    });
});

describe('corroborate', () => {
    it('with one validator holding all the power, its own node is enough', async () => {
        const solo = [{ key: V[0].key, power: 1 }];
        knownSet.set({ chain: CHAIN, fingerprint: setFingerprint(solo), set: solo, confirmedAt: Date.now(), anchor: null });
        const read = async () => ({ key: V[0].key, height: 1, reading: {} as any });
        expect(await corroborate([V[0].url], 1, 2, () => true, read)).toBe(true);
    });

    it('reads a rejected read as silence, not as a crash', async () => {
        expect(await corroborate([V[0].url, V[1].url], 1, 2, () => true, () => Promise.reject(new Error('x')))).toBe(false);
    });
});
