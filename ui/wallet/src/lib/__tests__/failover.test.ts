/**
 * **Another declared node when the one read from does not answer.**
 *
 * A network of two nodes whose first stopped answering read as offline while
 * the second answered: reads went to the first declared node not set aside,
 * and two unanswered polls set `nodeUp` false. Now, in the same poll, the
 * other declared nodes are asked and reads move to the first that answers;
 * the wallet reads as offline only when none does; and it goes back to the
 * earlier node once that one has answered every round for its hold, without
 * an offline poll in between. A node that did not answer is neither
 * distrusted nor sidelined.
 *
 * Two stubbed nodes, A and B, declared in that order, read anonymously; and,
 * for how long a wallet takes to read as offline, one to eight that hang
 * until the read gives up (`READ_TIMEOUT_MS`): one node, two reads' time and
 * a tick (11 s here); any more, three reads' time (15 s), however many.
 *
 * Mutations that bite: poll the active node alone in `node.ts::refreshNow`
 * (first case: reads stay on A and the wallet reads offline; the second and
 * third fail with it); count no failure when no other node answers (second
 * case: the wallet never reads offline); leave a silent node silent for good,
 * dropping `heard` from `peersRound` (third case: reads never go back to A);
 * clear the mark at the first answer, ignoring the hold (third case: back to
 * A before the hold ran out); mark the single node of a one-node network
 * silent (fourth case); ask the other nodes one at a time (the last case:
 * offline comes a read's time later with each node declared).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

import { currentActorId } from '../actors';
import {
    POLL_MS,
    SILENT_HOLD_FIRST_MS,
    activeBase,
    customChainId,
    customNodeUrl,
    customValidatorSet,
    distrustedNodes,
    networkId,
    nodeUp,
    refresh,
    resetSidelineForTests,
    startPolling,
    stopPolling,
    resetSilenceForTests,
    sidelinedNodes,
    silentNodes,
} from '../node';
import { READ_TIMEOUT_MS, knownSet } from '../vouch';
import { viewerChain } from '../viewer';

const CHAIN = 'edet-test';
const A = 'http://a.test';
const B = 'http://b.test';

/** Which nodes answer, which hang until the read gives up, and every `/network` each was asked. */
const up = new Set<string>();
let hanging = false;
let asked: string[] = [];
let height = 10;

function respond(body: unknown): Response {
    const bytes = new TextEncoder().encode(JSON.stringify(body));
    return {
        ok: true,
        status: 200,
        headers: new Headers(),
        json: async () => body,
        text: async () => JSON.stringify(body),
        arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
    } as unknown as Response;
}

function answer(path: string): unknown {
    if (path === '/network') {
        height += 1;
        return { chain_id: CHAIN, epoch: 1, height, moved_at: 10, state_hash: `${height}` };
    }
    if (path === '/members' || path === '/contracts' || path === '/corridors') return [];
    if (path === '/proposals') return { proposals: [], external_seed: 0, theta_adopt: 0.5 };
    if (path === '/params') return { governed: [] };
    return null;
}

beforeEach(async () => {
    window.localStorage.clear();
    networkId.set('custom');
    customNodeUrl.set(`${A}\n${B}`);
    customChainId.set(CHAIN);
    customValidatorSet.set('');
    viewerChain.set(CHAIN);
    knownSet.set(null);
    currentActorId.set(null);
    distrustedNodes.set([]);
    resetSidelineForTests();
    resetSilenceForTests();
    nodeUp.set(true);
    up.clear();
    hanging = false;
    asked = [];
    height = 10;
    vi.useFakeTimers();
    vi.stubGlobal(
        'fetch',
        vi.fn(async (url: string, init?: RequestInit) => {
            const u = new URL(url);
            const node = `${u.protocol}//${u.host}`;
            if (u.pathname === '/network') asked.push(node);
            // A paused node: the connection opens and nothing comes back.
            if (!up.has(node) && hanging) {
                return new Promise<Response>((_, reject) => init?.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError'))));
            }
            // A stopped node: the connection is refused.
            if (!up.has(node)) throw new TypeError('fetch failed');
            const body = answer(u.pathname);
            return body === null ? ({ ok: false, status: 404, headers: new Headers() } as unknown as Response) : respond(body);
        }),
    );
    // Every case starts from a poll that read, whatever the one before left.
    up.add(A);
    await poll();
    up.clear();
    asked = [];
    resetSilenceForTests();
    nodeUp.set(true);
});

afterEach(() => {
    stopPolling();
    vi.useRealTimers();
    vi.unstubAllGlobals();
    resetSilenceForTests();
    nodeUp.set(true);
});

/** One poll, with what it set off landed. */
async function poll(): Promise<void> {
    await refresh();
    await vi.advanceTimersByTimeAsync(0);
}

describe('two declared nodes', () => {
    it('reads from the second when the first does not answer, and never reads as offline', async () => {
        up.add(B);
        await poll();
        expect(get(activeBase)).toBe(B);
        expect(get(nodeUp)).toBe(true);
        await poll();
        await poll();
        expect(get(nodeUp)).toBe(true);
        expect(get(activeBase)).toBe(B);
        // Not answering is not a fault of anything said.
        expect(get(distrustedNodes)).toEqual([]);
        expect(get(sidelinedNodes)).toEqual({});
        expect(get(silentNodes)).toEqual([A]);
    });

    it('reads as offline when neither answers, after two polls as before', async () => {
        await poll();
        expect(get(nodeUp)).toBe(true);
        await poll();
        expect(get(nodeUp)).toBe(false);
        // Every node asked at once in the second poll.
        expect(asked.slice(-2).sort()).toEqual([A, B]);
        // The first to answer is read from, and the wallet is back.
        up.add(B);
        await poll();
        expect(get(nodeUp)).toBe(true);
        expect(get(activeBase)).toBe(B);
    });

    it('goes back to the first once it has answered for its hold, with no offline poll in between', async () => {
        up.add(B);
        await poll();
        expect(get(activeBase)).toBe(B);
        up.add(A);
        const seen: boolean[] = [];
        const stop = nodeUp.subscribe((v) => seen.push(v));
        // Short of the hold, still B.
        for (let t = 0; t < SILENT_HOLD_FIRST_MS - 2_000; t += 1_500) {
            await poll();
            await vi.advanceTimersByTimeAsync(1_500);
        }
        expect(get(activeBase)).toBe(B);
        for (let t = 0; t < 4_000; t += 1_500) {
            await poll();
            await vi.advanceTimersByTimeAsync(1_500);
        }
        expect(get(activeBase)).toBe(A);
        await poll();
        expect(get(activeBase)).toBe(A);
        expect(get(silentNodes)).toEqual([]);
        stop();
        expect(seen.every((v) => v)).toBe(true);
    });
});

describe('one declared node', () => {
    it('is read from as before: offline after two unanswered polls, never marked silent', async () => {
        customNodeUrl.set(A);
        await poll();
        expect(get(nodeUp)).toBe(true);
        await poll();
        expect(get(nodeUp)).toBe(false);
        expect(get(silentNodes)).toEqual([]);
        expect(get(activeBase)).toBe(A);
    });
});

describe('how long until offline, with every declared node paused', () => {
    /** Milliseconds from the first poll until the wallet reads as offline, `n` declared nodes all hanging. */
    async function untilOffline(n: number): Promise<number> {
        const urls = Array.from({ length: n }, (_, i) => `http://n${i}.test`);
        customNodeUrl.set(urls.join('\n'));
        // From a poll that read, so no failure is left over from before.
        for (const u of urls) up.add(u);
        await poll();
        expect(get(nodeUp)).toBe(true);
        up.clear();
        resetSilenceForTests();
        hanging = true;
        const t0 = Date.now();
        startPolling();
        while (get(nodeUp) && Date.now() - t0 < 120_000) await vi.advanceTimersByTimeAsync(100);
        const took = Date.now() - t0;
        stopPolling();
        // What was still waiting gives up, before the next network.
        await vi.advanceTimersByTimeAsync(3 * READ_TIMEOUT_MS);
        return took;
    }

    it('is one read timeout more than a single node, however many nodes are declared', async () => {
        const one = await untilOffline(1);
        const two = await untilOffline(2);
        const four = await untilOffline(4);
        const eight = await untilOffline(8);
        expect(one).toBeLessThanOrEqual(2 * READ_TIMEOUT_MS + POLL_MS + 200);
        expect(two).toBeLessThanOrEqual(one + READ_TIMEOUT_MS + 200);
        expect(four).toBe(two);
        expect(eight).toBe(two);
    });
});
