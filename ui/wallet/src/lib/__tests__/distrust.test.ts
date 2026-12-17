/**
 * **A node caught misreporting is read from no more**, and every read asks to
 * be signed, so the reading node cannot tell a checked read from a shown one.
 *
 * Mutation that bites: derive `activeBase` from the declared list alone — the
 * wallet goes on reading the node it caught; or drop the nonce from ordinary
 * reads — a node signs only what it knows is checked.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

import * as api from '../api';
import { activeBase, customNodeUrl, distrust, distrustedNodes, networkId, strike, STRIKE_GAP_MS, STRIKES, trustAgain } from '../node';

const A = 'http://a.test';
const B = 'http://b.test';

beforeEach(() => {
    networkId.set('custom');
    customNodeUrl.set(`${A} ${B}`);
    distrustedNodes.set([]);
});

describe('the reading node', () => {
    it('is the first declared node the wallet has not stopped reading from', () => {
        expect(get(activeBase)).toBe(A);
        expect(distrust(A, '/member/2')).toBe(true);
        expect(get(activeBase)).toBe(B);
        expect(distrust(A, '/member/2')).toBe(false);
        trustAgain(A);
        expect(get(activeBase)).toBe(A);
    });

    it('falls back to the first when every declared node is distrusted', () => {
        distrust(A, '/x');
        distrust(B, '/x');
        expect(get(activeBase)).toBe(A);
    });
});

describe('every read', () => {
    const seen: Record<string, string>[] = [];
    beforeEach(() => {
        seen.length = 0;
        vi.stubGlobal(
            'fetch',
            vi.fn(async (_url: string, init?: RequestInit) => {
                seen.push((init?.headers ?? {}) as Record<string, string>);
                return { ok: true, status: 200, json: async () => ({ awaiting_me: [], mine: [] }) } as Response;
            }),
        );
    });
    afterEach(() => vi.unstubAllGlobals());

    it('asks to be signed, public and authenticated alike', async () => {
        await api.network(A);
        await api.memberDetail(A, 1);
        await api.pendingList(A, 1);
        expect(seen).toHaveLength(3);
        for (const h of seen) expect(h['x-edet-attest-nonce']).toMatch(/^[0-9a-f]{32}$/);
        expect(new Set(seen.map((h) => h['x-edet-attest-nonce'])).size).toBe(3);
    });
});

describe('an answer this device cannot open', () => {
    /** **A strike, not a verdict**, like a figure the validators did not sign:
     *  a node is called contradicted at the `STRIKES`th, and strikes closer
     *  together than `STRIKE_GAP_MS` count once, so one bad poll is not three.
     *
     *  Mutation that bites: count every call; the burst below distrusts at
     *  once. */
    it('strikes a node, and calls it contradicted only at the third strike spread over time', () => {
        const C = 'http://c.test';
        const t0 = 1_000_000;
        expect(strike(C, t0)).toBe(false);
        expect(strike(C, t0 + 1)).toBe(false);
        expect(strike(C, t0 + 2)).toBe(false);
        let at = t0;
        let called = false;
        for (let n = 1; n < STRIKES; n++) {
            at += STRIKE_GAP_MS;
            called = strike(C, at);
        }
        expect(called).toBe(true);
        expect(strike(C, at + 1)).toBe(false);
    });
});
