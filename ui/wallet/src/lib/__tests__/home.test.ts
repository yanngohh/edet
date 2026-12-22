/**
 * The wallet's home: three figures a member reads every day, and nothing that
 * decides nothing. What they hold is not a card: it is the debt below zero. An open default and a spent allowance are alerts, not
 * cards reading zero in the good tone; who backs a member is a clause of the
 * capacity card's help; what a seed member may confer sits on the seed card.
 */
import { describe, expect, it } from 'vitest';

import { homeCards, isSeedMember, proposedAsValidator, standing, validatorKeyPlace } from '../home';
import type { MemberDetail, OperationBondView, ProposalView } from '../api';

const DUST = 0.01;

function bond(over: Partial<OperationBondView> = {}): OperationBondView {
    return { encumbered: 0, headroom: 300, unit: 20, free_remaining: 32, saturated_epochs: 0, established: true, seat_reach: 300, seat_slot: false, seats_drawable: 0, seats_drawn_on_you: 0, ...over };
}

function member(over: Partial<MemberDetail> = {}): MemberDetail {
    return {
        id: 1,
        address: '0x' + '11'.repeat(20),
        keys: [],
        status: 'active',
        capacity: 300,
        debt: 0,
        balance: 0,
        conferrable: 300,
        joined_epoch: 0,
        is_validator: false,
        owes: [],
        owed: [],
        operation_bond: bond(),
        ...over,
    } as MemberDetail;
}

function proposal(over: Partial<ProposalView> = {}): ProposalView {
    return {
        id: 1,
        author: 2,
        kind: { type: 'validator_power', member: 1, power: 1 },
        assents: [],
        assented_seed: 0,
        threshold: 2 / 3,
        enacted: false,
        ...over,
    };
}

describe('the home cards', () => {
    it('are the debt, capacity and the newcomers the standing carries', () => {
        expect(homeCards(member())).toEqual(['debt', 'capacity', 'newcomers']);
        // The debt is a card at zero too: an empty one is a figure, not an
        // alert.
        expect(homeCards(member({ debt: 0 }))[0]).toBe('debt');
        // And for a member the community owes: the same card, below zero,
        // and no second card for the balance beside it.
        expect(homeCards(member({ balance: 120 }))).toEqual(['debt', 'capacity', 'newcomers']);
    });

    it('show no newcomer count the node did not serve', () => {
        // A read without the bond position: the count is unknown, and a zero
        // would say the member's standing carries nobody.
        expect(homeCards(member({ operation_bond: undefined }))).toEqual(['debt', 'capacity']);
        expect(homeCards(null)).toEqual(['debt', 'capacity']);
    });

    it('never carry an open default, the allowance, the backers or what may be conferred', () => {
        // A defaulter with a spent allowance, many backers, and a seed: the
        // alerts say the first two, the help and the seed card the others.
        const busy = member({
            open_default: 50,
            backers: [{ member: 2, amount: 10 }, { member: 3, amount: 10 }],
            seed: { declared: 500, committed: 20 } as MemberDetail['seed'],
            operation_bond: bond({ free_remaining: 0, saturated_epochs: 9 }),
        });
        expect(homeCards(busy)).toEqual(['debt', 'capacity', 'newcomers']);
    });
});

describe('who is a seed member', () => {
    it('is a declared seed above dust', () => {
        expect(isSeedMember(member({ seed: { declared: 500, committed: 0 } as MemberDetail['seed'] }), DUST)).toBe(true);
        expect(isSeedMember(member({ seed: { declared: 0.005, committed: 0 } as MemberDetail['seed'] }), DUST)).toBe(false);
        expect(isSeedMember(member(), DUST)).toBe(false);
        expect(isSeedMember(null, DUST)).toBe(false);
    });
});

describe('proposed as a validator', () => {
    it('reads an open grant of power to this member', () => {
        expect(proposedAsValidator([proposal()], 1)).toBe(true);
    });
    it('ignores an enacted one, a removal, another member and nobody', () => {
        expect(proposedAsValidator([proposal({ enacted: true })], 1)).toBe(false);
        expect(proposedAsValidator([proposal({ kind: { type: 'validator_power', member: 1, power: 0 } })], 1)).toBe(false);
        expect(proposedAsValidator([proposal()], 2)).toBe(false);
        expect(proposedAsValidator([proposal()], null)).toBe(false);
        expect(proposedAsValidator(null, 1)).toBe(false);
    });
});

/**
 * **The consensus-key card is on the home only for a member it concerns**: a
 * validator, one a proposal would seat, one with a key registered. Everybody
 * else whose standing can pay for the write finds the one line that registers
 * a key under Settings; a member nobody backs, nowhere.
 */
describe('where the validator key card renders', () => {
    const base = { isValidator: false, proposed: false, registeredKey: null, hasStanding: true };

    it('is on the home for a validator, a proposed one, and a registered key', () => {
        expect(validatorKeyPlace({ ...base, isValidator: true })).toBe('wallet');
        expect(validatorKeyPlace({ ...base, proposed: true })).toBe('wallet');
        expect(validatorKeyPlace({ ...base, registeredKey: 'ab'.repeat(32) })).toBe('wallet');
        // Whatever the standing: a validator nobody backs still has a key to see.
        expect(validatorKeyPlace({ ...base, isValidator: true, hasStanding: false })).toBe('wallet');
    });

    it('is under Settings for any other member with standing', () => {
        expect(validatorKeyPlace(base)).toBe('settings');
    });

    it('is nowhere for a member nobody is backing', () => {
        expect(validatorKeyPlace({ ...base, hasStanding: false })).toBeNull();
    });
});

/**
 * The sentence the home and the buy form lead with: the Debt card's two
 * readings — the signed figure and the first date — in words, never a third.
 */
describe('the standing sentence', () => {
    const first = (outstanding: number, maturity_epoch: number, past = false) => ({ contract: { outstanding, maturity_epoch }, past });

    it('says the community owes a member below zero', () => {
        expect(standing(-120, null, 100)).toEqual({ kind: 'owed', amount: 120 });
    });

    it('says nothing is owed either way at zero', () => {
        expect(standing(0, null, 100)).toEqual({ kind: 'clear' });
    });

    it('says what is owed, and the days until the whole of it is due', () => {
        expect(standing(80, first(80, 112), 100)).toEqual({ kind: 'due', amount: 80, due: 80, whole: true, maturity: 112, left: 12 });
    });

    it('names only the part the first row holds when more is owed', () => {
        expect(standing(80, first(30, 112), 100)).toMatchObject({ kind: 'due', due: 30, whole: false });
    });

    it('names every row falling due that day, not the first one alone', () => {
        // "You owe 15.00; 8.00 of it is due in 30 days" where all three rows fall due that day.
        expect(standing(15, { ...first(8, 130), dueTotal: 15 }, 100)).toEqual({
            kind: 'due',
            amount: 15,
            due: 15,
            whole: true,
            maturity: 130,
            left: 30,
        });
        expect(standing(20, { ...first(8, 130), dueTotal: 12 }, 100)).toMatchObject({ kind: 'due', due: 12, whole: false });
    });

    it('is past due on the reading nextDue gives it', () => {
        expect(standing(80, first(80, 90, true), 100)).toEqual({ kind: 'past', amount: 80, due: 80, whole: true });
        expect(standing(80, first(20, 90, true), 100)).toMatchObject({ kind: 'past', whole: false });
    });

    it('counts every row past its date as past due, not the first one alone', () => {
        // Three rows past due, the earliest 48.80: all 60.35 is past due.
        expect(standing(60.35, { ...first(48.8, 90, true), pastTotal: 60.35 }, 100)).toEqual({
            kind: 'past',
            amount: 60.35,
            due: 60.35,
            whole: true,
        });
        expect(standing(80, { ...first(20, 90, true), pastTotal: 30 }, 100)).toMatchObject({ kind: 'past', due: 30, whole: false });
    });

    it('leaves the days unknown without a clock, and dates nothing it cannot', () => {
        expect(standing(80, first(80, 112), undefined)).toMatchObject({ kind: 'due', left: null, maturity: 112 });
        expect(standing(80, null, 100)).toEqual({ kind: 'owes', amount: 80 });
    });
});
