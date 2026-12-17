/**
 * The federation verdict is taken at a height, never at a moment.
 *
 * Mutation that bites: compare each node's LATEST answer instead of the
 * heights they share. Two honest nodes caught a block apart then read as
 * diverged — which is what the panel reported for 3 of 38 polls of a live
 * four-node chain with 0–150 ms between answers.
 */
import { describe, expect, it } from 'vitest';

import { compareRoots, remember, ROOTS_KEPT } from '../roots';

const hist = (...pairs: [number, string][]) => new Map(pairs);

describe('compareRoots', () => {
    it('does not call two honest nodes a block apart diverged', () => {
        expect(compareRoots([hist([10, 'a10']), hist([11, 'a11'])]).verdict).toBe('pending');
    });

    it('agrees at the highest height two nodes both reported', () => {
        const v = compareRoots([hist([10, 'a10'], [12, 'a12']), hist([11, 'a11'], [12, 'a12']), hist([10, 'a10'])]);
        expect(v).toEqual({ verdict: 'agree', height: 12, nodes: 2 });
    });

    it('reports a divergence at the height two nodes disagree on', () => {
        const v = compareRoots([hist([10, 'a10'], [11, 'a11']), hist([11, 'b11'], [12, 'b12'])]);
        expect(v).toEqual({ verdict: 'diverged', height: 11, nodes: 2 });
    });

    it('with one node, has nothing to compare', () => {
        expect(compareRoots([hist([10, 'a10'])]).verdict).toBe('pending');
    });
});

describe('remember', () => {
    it('keeps the most recent answers and drops the oldest', () => {
        let h = new Map<number, string>();
        for (let i = 0; i < ROOTS_KEPT + 5; i++) h = remember(h, i, `r${i}`);
        expect(h.size).toBe(ROOTS_KEPT);
        expect(h.has(4)).toBe(false);
        expect(h.get(ROOTS_KEPT + 4)).toBe(`r${ROOTS_KEPT + 4}`);
    });
});
