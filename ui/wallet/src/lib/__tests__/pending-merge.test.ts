/**
 * **A request the reading node withholds still reaches the member.** The pool
 * is not ledger state, so no validator's signature can say what belongs in it;
 * what can be done is to read every declared node's queue and take the union.
 * And a request found only elsewhere is signed THERE, where its other
 * signature is — posted to the node that hid it, it would open a second entry
 * with this member's signature alone.
 *
 * Mutation that bites: return the reading node's queue unmerged, or drop the
 * source — the withheld request is missing, or signed at the node that hid it.
 */
import { describe, expect, it } from 'vitest';

import { activeBase, copiesOf, mergePending, pendingHome } from '../node';
import { get } from 'svelte/store';
import type { PendingEntryView } from '../api';
import { evidenceOf, mirrorEntry, mirrorTx, pageOf, sendRow } from './helpers/corridor';

const entry = (digest: string, signed = 1) => ({ digest, signed_by: Array(signed).fill({ Member: 2 }) }) as unknown as PendingEntryView;

describe('mergePending', () => {
    it('shows what another node holds and the reading node left out', () => {
        const own = { awaiting_me: [entry('a')], mine: [] };
        const merged = mergePending(own, [{ url: 'http://b.test', view: { awaiting_me: [entry('a'), entry('hidden')], mine: [entry('m')] } }]);
        expect(merged.awaiting_me.map((e) => e.digest).sort()).toEqual(['a', 'hidden']);
        expect(merged.mine.map((e) => e.digest)).toEqual(['m']);
    });

    it('signs a withheld entry where it was found, and the rest at the reading node', () => {
        mergePending({ awaiting_me: [entry('a')], mine: [] }, [{ url: 'http://b.test', view: { awaiting_me: [entry('hidden')], mine: [] } }]);
        expect(pendingHome('hidden')).toBe('http://b.test');
        expect(pendingHome('a')).toBe(get(activeBase));
    });

    it('keeps the reading node\'s copy of an entry both hold', () => {
        const mineCopy = entry('a', 1);
        const merged = mergePending({ awaiting_me: [mineCopy], mine: [] }, [{ url: 'http://b.test', view: { awaiting_me: [entry('a', 2)], mine: [] } }]);
        expect(merged.awaiting_me[0]).toBe(mineCopy);
        expect(pendingHome('a')).toBe(get(activeBase));
    });

    // **One payment, one request**: each node that runs the corridor service
    // opens its own entry for the partner's send, under its own nonce, and
    // reads its own heights into the evidence; the seller sees it once. An
    // entry that differs in what the signature commits to is another request.
    //
    // Mutation that bites: drop `onePerSend` from the merge; the seller sees
    // the payment three times. Fold by number alone; the made-up copy hides
    // the honest one. Forget the copies; a decline reaches one node of three.
    it('shows a payment from another community once, however many nodes opened it', () => {
        const opened = (digest: string, height: number, row = sendRow()) =>
            ({
                ...mirrorEntry(mirrorTx({ evidence: evidenceOf(pageOf(3, [row]), { attestations: [[Array(32).fill(0xe1), height, Array(64).fill(0x5a)]] }) })),
                digest,
            }) as PendingEntryView;
        const own = opened('node-0', 42);
        const merged = mergePending({ awaiting_me: [own], mine: [] }, [
            { url: 'http://b.test', view: { awaiting_me: [opened('node-1', 43)], mine: [] } },
            { url: 'http://c.test', view: { awaiting_me: [opened('node-2', 44), opened('made-up', 44, sendRow({ amount_minor: 1 }))], mine: [] } },
        ]);
        expect(merged.awaiting_me.map((e) => e.digest)).toEqual(['node-0', 'made-up']);
        expect(merged.awaiting_me[0]).toBe(own);
        // Its copies are kept for a decline, each to be said at its own node.
        expect(copiesOf('node-0').map((e) => [e.digest, pendingHome(e.digest)])).toEqual([
            ['node-1', 'http://b.test'],
            ['node-2', 'http://c.test'],
        ]);
        expect(copiesOf('made-up')).toEqual([]);
    });
});
