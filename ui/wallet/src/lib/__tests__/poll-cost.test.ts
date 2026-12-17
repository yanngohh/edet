/**
 * **A refresh reads only what can have changed.**
 *
 * The member's signed reads spend one bucket of the node's (`member_limiter`:
 * 120 tokens, 30 a second), shared by every device of the member. A refresh
 * that read `/members` and `/contracts` (a page each, eight tokens),
 * `/proposals`, `/params`, the member's detail and queue at every poll would
 * spend 20 tokens every 1.5 s, 13.3 a second, and three foreground wallets of
 * one member would run the bucket dry. A node commits an empty block every
 * second, so `/network`'s height and commitment move with each and say nothing
 * about what a read serves; its `moved_at` does (the height of the last block
 * that wrote it).
 *
 * Each request here is priced as `serve/http.rs::read_cost` prices it (a page
 * of `/members`, `/contracts` or `/corridors` eight, anything else one) and
 * counted as the member's where it carries a viewer signature and is not a
 * corridor view (`http::takes_credential`), on the one node declared.
 *
 * Mutations that bite: read the five views on every poll again (the first
 * case reads 20 tokens where it allows one, the second runs a shared bucket
 * dry); drop the ceiling (the frozen marker is never read past); date the
 * reading from the poll's start alone (the rule would take a list a floor held
 * for one that includes what it signed); start a refresh while one runs (the
 * calls made together are not one).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';
import { addMessages, init } from 'svelte-i18n';

import en from '../../locales/en.json';
import { setFingerprint } from '../attest';
import { bytesToHex, derivePublicKey } from '../crypto';
import { currentActorId, keyring } from '../actors';
import {
    customChainId,
    customNodeUrl,
    customValidatorSet,
    networkId,
    readingStartedAt,
    refresh,
    resetSidelineForTests,
    startPolling,
    stopPolling,
} from '../node';
import { seal } from '../sealed';
import { knownSet } from '../vouch';
import { viewerChain } from '../viewer';

addMessages('en', en as never);
init({ fallbackLocale: 'en', initialLocale: 'en' });

const CHAIN = 'edet-test';
const V1 = new Uint8Array(32).fill(5);
const SET = [{ key: bytesToHex(Uint8Array.from(derivePublicKey(V1))), power: 1 }];
const FINGERPRINT = setFingerprint(SET);
/** The member acting on this device. */
const ME = 1;
const SECRET = new Uint8Array(32).fill(11);
const MY_KEY = Uint8Array.from(derivePublicKey(SECRET));
const MY_HEX = bytesToHex(MY_KEY);

/** A fresh node per case, so no case reads what another left behind. */
let n = 0;
let base = '';

/** The height of the last block that moved the ledger, as `/network` serves it. */
let movedAt = 10;
/** Whether every `/network` answer moves it. */
let moving = false;
let height = 10;
/** How long the node takes to answer `/network`, and how many it is answering at once. */
let slowMs = 0;
let inFlight = 0;
let mostInFlight = 0;

interface Charge {
    at: number;
    path: string;
    tokens: number;
}
/** Every read the member's bucket paid for, at the node read from. */
let charges: Charge[] = [];
/** Every path asked of the node, signed or not. */
let asked: string[] = [];

function price(path: string): number {
    if (path === '/members' || path === '/contracts' || path === '/corridors' || path.startsWith('/corridors/')) return 8;
    return 1;
}

function respond(bytes: Uint8Array, headers: Headers): Response {
    return {
        ok: true,
        status: 200,
        headers,
        json: async () => JSON.parse(new TextDecoder().decode(bytes)),
        arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
    } as unknown as Response;
}

function answer(path: string): unknown {
    if (path === '/members') return [{ id: ME, address: null, corridor: null, keys: [MY_HEX], retired_keys: [], status: 'active', capacity: 100, backing: 100, debt: 0, balance: 0 }];
    if (path === '/contracts') return [];
    if (path === '/proposals') return { proposals: [], external_seed: 0, theta_adopt: 0.5 };
    if (path === '/params') return { governed: [] };
    if (path === `/member/${ME}`) return { id: ME, keys: [MY_HEX], retired_keys: [], status: 'active', capacity: 100, owes: [], owed: [] };
    if (path === `/pending/${ME}`) return { awaiting_me: [], mine: [] };
    return null;
}

function stubNode(): void {
    vi.stubGlobal(
        'fetch',
        vi.fn(async (url: string, init?: RequestInit) => {
            const u = new URL(url);
            const path = u.pathname;
            const headers = (init?.headers ?? {}) as Record<string, string>;
            asked.push(path);
            const signed = headers['x-edet-viewer-sig'] !== undefined;
            if (signed && !path.startsWith('/corridor/') && `${u.protocol}//${u.host}` === base) {
                charges.push({ at: Date.now(), path, tokens: price(path) });
            }
            if (path === '/network') {
                inFlight += 1;
                mostInFlight = Math.max(mostInFlight, inFlight);
                if (slowMs > 0) await new Promise((r) => setTimeout(r, slowMs));
                inFlight -= 1;
                height += 1;
                if (moving) movedAt = height;
                const body = { chain_id: CHAIN, epoch: 1, height, moved_at: movedAt, state_hash: `${height}`, validator_set: SET };
                return respond(new TextEncoder().encode(JSON.stringify(body)), new Headers());
            }
            if (path === '/corridors') return respond(new TextEncoder().encode('[]'), new Headers());
            const body = answer(path);
            if (body === null) return { ok: false, status: 404, headers: new Headers() } as unknown as Response;
            const plain = new TextEncoder().encode(JSON.stringify(body));
            return signed ? respond(seal(CHAIN, MY_KEY, plain), new Headers({ 'x-edet-sealed': 'v1' })) : respond(plain, new Headers());
        }),
    );
}

const tokens = (from = 0, to = Infinity) => charges.filter((c) => c.at >= from && c.at < to).reduce((s, c) => s + c.tokens, 0);
const reads = (path: string) => asked.filter((p) => p === path).length;

beforeEach(() => {
    n += 1;
    base = `http://node-${n}.test`;
    window.localStorage.clear();
    networkId.set('custom');
    customNodeUrl.set(base);
    customChainId.set(CHAIN);
    customValidatorSet.set(FINGERPRINT);
    viewerChain.set(CHAIN);
    knownSet.set({ chain: CHAIN, fingerprint: FINGERPRINT, set: SET, confirmedAt: Date.now(), anchor: FINGERPRINT });
    keyring.set({ [String(ME)]: Array.from(SECRET) });
    currentActorId.set(ME);
    resetSidelineForTests();
    movedAt = 10;
    height = 10;
    moving = false;
    slowMs = 0;
    inFlight = 0;
    mostInFlight = 0;
    charges = [];
    asked = [];
    stubNode();
});

afterEach(() => {
    stopPolling();
    vi.useRealTimers();
    vi.unstubAllGlobals();
});

describe('a wallet refresh', () => {
    it('reads nothing of the ledger again while the ledger has not moved', async () => {
        vi.useFakeTimers();
        await refresh();
        await vi.advanceTimersByTimeAsync(0);
        expect(tokens()).toBeGreaterThanOrEqual(20);
        expect(reads('/members')).toBe(1);
        // Past every floor and short of the ceiling: only the marker can say
        // whether anything changed, and it says nothing did.
        await vi.advanceTimersByTimeAsync(11_000);
        const before = charges.length;
        await refresh();
        await vi.advanceTimersByTimeAsync(0);
        const second = charges.slice(before);
        expect(second.reduce((s, c) => s + c.tokens, 0), JSON.stringify(second)).toBeLessThanOrEqual(1);
        expect(second.map((c) => c.path)).toEqual([`/pending/${ME}`]);
        expect(reads('/members')).toBe(1);
    });

    it('reads everything again on a node that moves, and three devices of one member stay inside its bucket', async () => {
        vi.useFakeTimers();
        moving = true;
        const t0 = Date.now();
        startPolling();
        await vi.advanceTimersByTimeAsync(60_000);
        stopPolling();
        await vi.advanceTimersByTimeAsync(0);
        const spent = tokens(t0, t0 + 60_000);
        expect(spent / 60, `${spent} tokens in 60 s`).toBeLessThanOrEqual(10);
        // Every view is read again as the ledger moves, at its floor.
        expect(reads('/members')).toBeGreaterThanOrEqual(10);
        expect(reads('/proposals')).toBeGreaterThanOrEqual(5);
        expect(reads(`/member/${ME}`)).toBeGreaterThanOrEqual(39);
        // The node's bucket, charged three times over at each read: never dry.
        let level = 120;
        let at = t0;
        for (const c of charges) {
            level = Math.min(120, level + ((c.at - at) / 1000) * 30) - 3 * c.tokens;
            at = c.at;
            expect(level, `at ${c.at - t0} ms`).toBeGreaterThanOrEqual(0);
        }
    }, 60_000);

    it('reads a ledger whose marker never moves again within the ceiling', async () => {
        vi.useFakeTimers();
        startPolling();
        await vi.advanceTimersByTimeAsync(28_500);
        for (const path of ['/members', '/contracts', '/proposals', '/params', `/member/${ME}`]) expect(reads(path), path).toBe(1);
        await vi.advanceTimersByTimeAsync(3_000);
        stopPolling();
        await vi.advanceTimersByTimeAsync(0);
        for (const path of ['/members', '/contracts', '/proposals', '/params', `/member/${ME}`]) expect(reads(path), path).toBe(2);
        expect(reads(`/pending/${ME}`)).toBeGreaterThanOrEqual(21);
    }, 60_000);

    /** A node slower than the poll's pace is asked again only once it has
     *  answered: a tick that finds a refresh in flight is skipped. */
    it('never runs two refreshes at once', async () => {
        vi.useFakeTimers();
        slowMs = 4_000;
        startPolling();
        await vi.advanceTimersByTimeAsync(12_000);
        stopPolling();
        await vi.advanceTimersByTimeAsync(4_000);
        expect(mostInFlight).toBe(1);
        expect(reads('/network')).toBeLessThanOrEqual(4);
        // A refresh asked for while one runs is run once after it.
        slowMs = 1_000;
        const before = reads('/network');
        const first = refresh();
        const second = refresh({ force: true });
        const third = refresh();
        expect(third).toBe(second);
        await vi.advanceTimersByTimeAsync(3_000);
        await Promise.all([first, second, third]);
        expect(reads('/network') - before).toBe(2);
        expect(mostInFlight).toBe(1);
    });

    /** The acceptance rule releases what it signed once a reading includes
     *  it (`autosign.ts::settleGrants`), and a floor holds the list it reads
     *  the buyer's capacity from at the marker it was read at. */
    it('says the reading began no later than the oldest view the rule reads', async () => {
        vi.useFakeTimers();
        const t0 = Date.now();
        await refresh();
        expect(get(readingStartedAt)).toBe(t0);
        await vi.advanceTimersByTimeAsync(1_500);
        movedAt = 99;
        await refresh();
        expect(reads('/members'), 'the floor holds the list').toBe(1);
        expect(reads(`/member/${ME}`), 'the detail is read at the move').toBe(2);
        expect(get(readingStartedAt), 'the list reflects the ledger as its own poll found it').toBe(t0);
        await vi.advanceTimersByTimeAsync(4_500);
        await refresh();
        expect(reads('/members')).toBe(2);
        expect(get(readingStartedAt)).toBe(t0 + 6_000);
        await vi.advanceTimersByTimeAsync(1_500);
        await refresh();
        expect(reads('/members'), 'and nothing moved since').toBe(2);
        expect(get(readingStartedAt), 'so every view reflects the ledger as this poll found it').toBe(t0 + 7_500);
    });
});
