/**
 * An arbitration panel, as the ledger runs it (`apply::arb_attest`,
 * `arb_award`): the window runs from the contract's CREATION, the award is the
 * median of every attestation the window received, minted when it closes, and
 * it is the buyer's remedy against the seller whatever the contract's status.
 *
 * The form that wrote these terms called the window "epochs after maturity"
 * and defaulted it to 10 — closing twenty epochs before a thirty-epoch debt
 * fell due — and sent an empty ceiling as 0, which caps every award at
 * nothing. The inbox listed panel duties only on a default, hiding the panel
 * from the buyer who paid and received nothing.
 */
import { describe, expect, it } from 'vitest';

import {
    arbWindowProblem,
    awardCeiling,
    awardOf,
    decidingFew,
    defaultArbWindow,
    defaultQuorum,
    MAX_WINDOW_EPOCHS,
    panelDuties,
    partyOnPanel,
    windowClosesAt,
    windowOpen,
} from '../arbitration';
import type { ContractView } from '../api';

describe('the quorum a form starts from', () => {
    it('is a majority of the panel, not one', () => {
        expect(defaultQuorum(1)).toBe(1);
        expect(defaultQuorum(3)).toBe(2);
        expect(defaultQuorum(4)).toBe(3);
        expect(defaultQuorum(16)).toBe(9);
        // No panel typed yet: the smallest quorum the ledger accepts.
        expect(defaultQuorum(0)).toBe(1);
    });

    it('does not make a majority of the panel necessary', () => {
        // The award is the median of whoever attests
        // (`a_quorum_below_a_majority_of_the_panel_is_decided_by_whoever_answers`):
        // two of sixteen at a quorum of three, five at a majority quorum.
        expect(decidingFew(1)).toBe(1);
        expect(decidingFew(3)).toBe(2);
        expect(decidingFew(defaultQuorum(16))).toBe(5);
        expect(decidingFew(16)).toBe(9);
    });

    it('names a set that sets the median alone at the smallest attendance', () => {
        const median = (v: number[]) => {
            const s = [...v].sort((a, b) => a - b);
            const n = s.length;
            return n % 2 ? s[(n - 1) / 2] : Math.floor((s[n / 2 - 1] + s[n / 2]) / 2);
        };
        for (let q = 1; q <= 16; q++) {
            const few = decidingFew(q);
            const at = (colluders: number) =>
                median([...Array(colluders).fill(1000), ...Array(q - colluders).fill(0)]);
            expect(at(few)).toBe(1000);
            expect(at(few - 1)).toBeLessThan(1000);
        }
    });
});

describe('the window a form starts from', () => {
    it('outlives the maturity', () => {
        expect(defaultArbWindow(30)).toBe(60);
        expect(defaultArbWindow(365)).toBe(395);
        expect(arbWindowProblem(defaultArbWindow(30), 30)).toBeNull();
    });

    it('stays inside what the ledger accepts', () => {
        expect(defaultArbWindow(MAX_WINDOW_EPOCHS)).toBe(MAX_WINDOW_EPOCHS);
    });
});

describe('a window the form refuses', () => {
    it('is one that closes before the debt falls due', () => {
        // The old default: ten epochs on a thirty-epoch purchase.
        expect(arbWindowProblem(10, 30)).toBe('before-due');
        expect(arbWindowProblem(30, 30)).toBeNull();
    });

    it('is one the ledger would refuse', () => {
        expect(arbWindowProblem(0, 30)).toBe('invalid');
        expect(arbWindowProblem(1.5, 1)).toBe('invalid');
        expect(arbWindowProblem(NaN, 30)).toBe('invalid');
        expect(arbWindowProblem(MAX_WINDOW_EPOCHS + 1, 30)).toBe('too-long');
    });
});

describe('the award ceiling', () => {
    it('is the amount when left empty — never zero', () => {
        expect(awardCeiling(null, 120)).toBe(120);
        expect(awardCeiling(undefined, 120)).toBe(120);
        expect(awardCeiling(0, 120)).toBe(120);
        expect(awardCeiling(NaN, 120)).toBe(120);
    });

    it('is what was typed, up to the amount', () => {
        expect(awardCeiling(50, 120)).toBe(50);
        expect(awardCeiling(500, 120)).toBe(120);
    });
});

const contract = (over: Partial<ContractView> = {}): ContractView => ({
    id: 1,
    debtor: 2,
    creditor: 3,
    outstanding: 100,
    original: 100,
    status: 'active',
    maturity_epoch: 130,
    created_epoch: 100,
    accepted_epoch: 100,
    owed: 'purchase',
    community_part: 0,
    creditor_part: 100,
    in_kind: over.in_kind ?? over.creditor_part ?? 100,
    covered: false,
    uncovered: 100,
    arb: { arbiters: [7, 8, 9], quorum: 2, window_epochs: 60, award_cap: 100 },
    arb_attested: [],
    arb_awarded: false,
    ...over,
});

describe('the window', () => {
    it('is counted from creation', () => {
        expect(windowClosesAt(contract())).toBe(160);
        expect(windowOpen(contract(), 160)).toBe(true);
        expect(windowOpen(contract(), 161)).toBe(false);
    });

    it('is closed once the panel is resolved', () => {
        expect(windowOpen(contract({ arb_awarded: true }), 120)).toBe(false);
    });
});

describe('panel duties', () => {
    it('are listed while the window is open, whatever the status', () => {
        const paid = contract({ id: 1, status: 'settled', outstanding: 0 });
        const open = contract({ id: 2, status: 'active' });
        const defaulted = contract({ id: 3, status: 'expired' });
        expect(panelDuties([paid, open, defaulted], 7, 120).map((c) => c.id)).toEqual([1, 2, 3]);
    });

    it('are only the panels that name me, and only while they are open', () => {
        const elsewhere = contract({ id: 4, arb: { arbiters: [8], quorum: 1, window_epochs: 60, award_cap: 1 } });
        const closed = contract({ id: 5 });
        const none = contract({ id: 6, arb: null });
        expect(panelDuties([elsewhere, none], 7, 120)).toEqual([]);
        expect(panelDuties([closed], 7, 161)).toEqual([]);
        expect(panelDuties([closed], null, 120)).toEqual([]);
    });
});

describe('a party on its own panel', () => {
    it('is found whichever side of the trade it is, and a clean panel has none', () => {
        expect(partyOnPanel([0, 2], [1, 2])).toBe(2);
        expect(partyOnPanel([1, 3], [1, 2])).toBe(1);
        expect(partyOnPanel([0, 3], [1, 2])).toBeNull();
    });

    it('never matches a party still being seated, who has no member id', () => {
        expect(partyOnPanel([0, 3], [null, 2])).toBeNull();
        expect(partyOnPanel([], [1, 2])).toBeNull();
    });
});

/**
 * **An award's row names the panel purchase it came from**: walked on the
 * stamp-9 dev chain, a seller owed 50.00 "to the community" and read a
 * purchase it had never made.
 *
 * Mutations that bite: drop the reversed parties and the buyer's next
 * purchase from the seller reads as an award; drop the epoch and any later
 * row between them does; drop `arb_awarded` and a row is an award before the
 * window closes.
 */
describe('the row an award minted', () => {
    // #1: buyer 2 bought from seller 3, window 30 from epoch 100, awarded 50.
    const panel = contract({ id: 1, created_epoch: 100, arb: { arbiters: [7, 8], quorum: 2, window_epochs: 30, award_cap: 100 }, arb_awarded: true, arb_award: 50 });
    const award = contract({ id: 2, debtor: 3, creditor: 2, original: 50, outstanding: 50, created_epoch: 131, accepted_epoch: 131, arb: undefined });

    it('is the award of the panel purchase it reverses, minted the epoch the window closed into', () => {
        expect(awardOf(award, [panel, award])?.id).toBe(1);
        // Part paid from the seller's balance books less than the award.
        expect(awardOf({ ...award, original: 20, outstanding: 20 }, [panel])?.id).toBe(1);
    });

    it('is no award the other way round, on another epoch, above the award, or before it was made', () => {
        expect(awardOf({ ...award, debtor: 2, creditor: 3 }, [panel])).toBeNull();
        expect(awardOf({ ...award, created_epoch: 140 }, [panel])).toBeNull();
        expect(awardOf({ ...award, original: 60 }, [panel])).toBeNull();
        expect(awardOf(award, [{ ...panel, arb_awarded: false, arb_award: undefined }])).toBeNull();
        expect(awardOf(award, [{ ...panel, arb_award: 0 }])).toBeNull();
        expect(awardOf(panel, [panel, award])).toBeNull();
    });

    it('says nothing where the parties are sealed', () => {
        expect(awardOf({ ...award, debtor: undefined, creditor: undefined }, [panel])).toBeNull();
    });
});
