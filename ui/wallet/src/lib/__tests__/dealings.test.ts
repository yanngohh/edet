/** How another member has dealt with me, read off my own contracts only. */
import { describe, expect, it } from 'vitest';
import { dealingsWith, hasDealings } from '../dealings';
import type { ContractView } from '../api';

/** A row between two members: an IOU by default, or covered when `iou` is 0. */
const c = (id: number, debtor: number, creditor: number, status: ContractView['status'], iou = 10): ContractView => {
    const open = !(status === 'settled' || status === 'cured');
    return {
        id,
        debtor,
        creditor,
        outstanding: open ? 10 : 0,
        original: 10,
        status,
        maturity_epoch: 30,
        created_epoch: 0,
        accepted_epoch: 0,
        owed: 'purchase',
        community_part: open ? 10 - iou : 0,
        creditor_part: open ? iou : 0,
        in_kind: open ? iou : 0,
        covered: iou < 10,
        uncovered: open ? iou : 0,
    };
};

describe('dealings with a member', () => {
    it('counts what they paid off, what is past due to me, what stands open, and the same the other way', () => {
        const list = [
            c(1, 2, 1, 'settled'),
            c(2, 2, 1, 'cured'),
            c(3, 2, 1, 'expired'),
            c(4, 2, 1, 'active'),
            c(5, 1, 2, 'settled'),
            c(6, 1, 2, 'active'),
            c(7, 1, 2, 'expired'),
            // Somebody else's, and a debt between two others: never counted.
            c(9, 3, 1, 'settled'),
            c(10, 2, 3, 'expired'),
        ];
        const d = dealingsWith(list, 1, 2);
        expect(d).toEqual({ contracts: 7, paidMe: 2, pastDueToMe: 1, owedToMeOpen: 1, iPaid: 1, iOweOpen: 2 });
        expect(hasDealings(d)).toBe(true);
    });

    /**
     * **Owed only by IOU.** A purchase covered whole is owed to the
     * community — the seller was paid for it at once — so it is a contract
     * between the two and nothing either owes the other.
     */
    it('counts an open row as owed between the two only while it carries an IOU', () => {
        const covered = [c(1, 2, 1, 'active', 0), c(2, 2, 1, 'expired', 0), c(3, 1, 2, 'active', 0)];
        const d = dealingsWith(covered, 1, 2);
        expect(d).toEqual({ contracts: 3, paidMe: 0, pastDueToMe: 0, owedToMeOpen: 0, iPaid: 0, iOweOpen: 0 });
        // They traded, so there is something to say — the contracts between them.
        expect(hasDealings(d)).toBe(true);
        // A row partly covered still carries its IOU.
        expect(dealingsWith([c(4, 2, 1, 'active', 3)], 1, 2).owedToMeOpen).toBe(1);
    });

    it('says so when there is nothing', () => {
        const d = dealingsWith([c(1, 3, 1, 'settled')], 1, 2);
        expect(hasDealings(d)).toBe(false);
    });
});
