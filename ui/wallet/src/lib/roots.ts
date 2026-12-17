/**
 * **Two nodes' state commitments are compared AT A HEIGHT, never at a moment.**
 *
 * Every block changes the commitment (the ledger leaf carries the block's
 * time), and the declared nodes are polled together but answer a beat apart:
 * on a chain committing a block a second, a poll with 0–150 ms of spread
 * between its answers caught the nodes at different heights in 3 of 38 polls,
 * and a panel comparing whatever each node said last reported every one of
 * them as a divergence. A real divergence then reads like that noise.
 *
 * So each node's recent `(height, commitment)` answers are kept, and only a
 * height two nodes both reported is compared — the rule the engine harness
 * holds its own clusters to (`crates/node/tests/common::observe`).
 */

/** Answers kept per node: enough for a few polls to share a height. */
export const ROOTS_KEPT = 32;

/** Record one answer in a node's history, dropping the oldest past the cap. */
export function remember(history: Map<number, string>, height: number, hash: string): Map<number, string> {
    const next = new Map(history);
    next.set(height, hash);
    while (next.size > ROOTS_KEPT) {
        const oldest = Math.min(...next.keys());
        next.delete(oldest);
    }
    return next;
}

export interface RootsVerdict {
    /** `diverged` once two nodes reported different commitments at one
     *  height; `agree` once they share a height and none differs; `pending`
     *  while no two nodes have reported the same height yet. */
    verdict: 'agree' | 'diverged' | 'pending';
    /** The highest height at which two or more nodes were compared. */
    height: number | null;
    /** How many nodes reported that height. */
    nodes: number;
}

/** Compare the histories of every reachable node at every height they share. */
export function compareRoots(histories: Map<number, string>[]): RootsVerdict {
    const at = new Map<number, string[]>();
    for (const h of histories) {
        for (const [height, hash] of h) {
            const list = at.get(height) ?? [];
            list.push(hash);
            at.set(height, list);
        }
    }
    let top: number | null = null;
    for (const [height, hashes] of at) {
        if (hashes.length < 2) continue;
        if (hashes.some((x) => x !== hashes[0])) {
            return { verdict: 'diverged', height, nodes: hashes.length };
        }
        if (top === null || height > top) top = height;
    }
    return top === null
        ? { verdict: 'pending', height: null, nodes: 0 }
        : { verdict: 'agree', height: top, nodes: at.get(top)!.length };
}
