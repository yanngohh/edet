/**
 * The allowance cliff and the founder's banner — the client-copy audit —
 * and the quantity underneath both.
 *
 * A wallet asking `capacity` where the ledger asks `conferrable` tells a
 * member whose backing has been withdrawn "32 of 32 free actions" in the good
 * tone, and every founding seed member "nobody has backed you yet" while
 * carrying the community. And a wallet re-deriving the ledger's test drifts
 * from it: the gate reads that quantity GROSS of live credit, because a
 * residual reading makes the qualification a statement about how busy a
 * member's backers are — measured on the node, a full allowance to zero at 20%
 * community utilisation for a member who had borrowed nothing. So the client
 * does not re-derive it: `operation_bond.established` is the ledger's own
 * answer, and these cases are about what the wallet SAYS.
 */

import { describe, expect, it } from 'vitest';

import { allowanceState, bondNotice, bondNoticeLine, hasNoStanding, type BondNoticeState } from '../allowance';
import type { MemberDetail, OperationBondView, TxBondView } from '../api';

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
        conferrable: 300,
        joined_epoch: 0,
        is_validator: false,
        owes: [],
        owed: [],
        operation_bond: bond(),
        ...over,
    } as MemberDetail;
}

describe('the write allowance, as the wallet should report it', () => {
    it('is ok for a backed member with free actions left', () => {
        expect(allowanceState(member(), DUST)).toBe('ok');
    });

    it("is spent when the epoch's free actions are used and standing remains", () => {
        const m = member({ operation_bond: bond({ encumbered: 40, headroom: 260, free_remaining: 0 }) });
        expect(allowanceState(m, DUST)).toBe('spent');
    });

    it('is no-standing once the ledger says so, whatever the counter says', () => {
        // The cliff. Waiting for the next epoch does not help here and the
        // "spent" message would say it does, so the two must not collapse.
        const m = member({ capacity: 0, conferrable: 0, operation_bond: bond({ established: false, headroom: 0 }) });
        expect(allowanceState(m, DUST)).toBe('no-standing');
        const stillCounting = member({
            capacity: 0,
            conferrable: 0,
            operation_bond: bond({ established: false, headroom: 0, free_remaining: 32 }),
        });
        expect(allowanceState(stillCounting, DUST)).toBe('no-standing');
    });

    it('is NOT no-standing for a member whose backers are merely fully drawn', () => {
        // The gross reading, from the wallet's side. Their capacity is
        // zero because the community's ceiling binds — that is the cut doing
        // its job — and the community has still put 300 behind them, so the
        // one thing the wallet must not say is "nobody is backing you".
        const drawn = member({ capacity: 0, conferrable: 0, operation_bond: bond({ headroom: 300 }) });
        expect(allowanceState(drawn, DUST)).toBe('ok');
        expect(hasNoStanding(drawn, DUST)).toBe(false);
    });

    it('is defaulted while a default is open, which is not "spent"', () => {
        // A default costs the allowance, and it does not come back with the
        // epoch — it comes back with the cure. "You have used every free action
        // this epoch" would be a promise about tomorrow.
        const d = member({ open_default: 100, operation_bond: bond({ free_remaining: 0 }) });
        expect(allowanceState(d, DUST)).toBe('defaulted');
        expect(hasNoStanding(d, DUST)).toBe(false);
        expect(allowanceState(member({ open_default: DUST / 2 }), DUST)).toBe('ok');
    });

    it('says nothing at all without full access, rather than saying zero', () => {
        expect(allowanceState(null, DUST)).toBe('unknown');
        expect(allowanceState(member({ operation_bond: undefined }), DUST)).toBe('unknown');
    });
});

describe('who is told nobody is backing them', () => {
    it('a newcomer, and a member whose backing lapsed — the same message', () => {
        expect(hasNoStanding(member({ capacity: 0, conferrable: 0, operation_bond: bond({ established: false }) }), DUST)).toBe(
            true,
        );
    });

    it('NOT a founding seed member, whose capacity is zero and standing is not', () => {
        // A cut into a seed member draws on the OTHER seed members, and at
        // genesis nobody has backed anybody — so `capacity` is 0 for the one
        // member who has demonstrably accepted a real liability. Keying the
        // banner on capacity told every founder they were new here; the ledger
        // answers `established` for them because a declared seed is what they
        // may confer.
        const founder = member({ capacity: 0, conferrable: 2500, seed: { declared: 2500, committed: 0 } });
        expect(hasNoStanding(founder, DUST)).toBe(false);
        expect(allowanceState(founder, DUST)).toBe('ok');
    });

    it('NOT a backed member', () => {
        expect(hasNoStanding(member(), DUST)).toBe(false);
    });

    it('NOT a suspended or exited account, which is a different sentence', () => {
        const gone = bond({ established: false, headroom: 0 });
        expect(hasNoStanding(member({ capacity: 0, status: 'suspended', operation_bond: gone }), DUST)).toBe(false);
        expect(hasNoStanding(member({ capacity: 0, status: 'exited', operation_bond: gone }), DUST)).toBe(false);
    });
});

describe('bondNotice', () => {
    const quote = (over: Partial<TxBondView> = {}): TxBondView => ({ amount: 20, release_epochs: 3, ...over });

    it('says nothing before the quote lands, and says free where the class is free', () => {
        expect(bondNotice(null, bond())).toBe('unknown');
        expect(bondNotice(quote({ amount: 0 }), bond())).toBe('always-free');
    });

    it('covers an ordinary write from the allowance', () => {
        expect(bondNotice(quote(), bond({ free_remaining: 32 }))).toBe('covered');
    });

    it('never calls a seating trade free, however much allowance is left', () => {
        // The ledger consults the allowance only where nothing is seated, so
        // "32 of 32 free actions" is true and irrelevant: this one is charged.
        expect(bondNotice(quote({ allowance_applies: false }), bond({ free_remaining: 32, headroom: 300 }))).toBe(
            'seats',
        );
    });

    it('names the binding constraint when the capacity is not there', () => {
        // The tape's own case: established, 32 free actions showing, headroom
        // 0, refused ET-BND-001. The member needs the number, not the reason.
        expect(bondNotice(quote({ allowance_applies: false }), bond({ free_remaining: 32, headroom: 0 }))).toBe(
            'short',
        );
    });

    it('keeps what it always said where the node does not answer', () => {
        // A node predating the field, or a read that is not a party: unknown
        // must not invent a warning.
        expect(bondNotice(quote(), bond({ free_remaining: 32 }))).toBe('covered');
        expect(bondNotice(quote(), undefined)).toBe('reserves');
    });

    it('never calls a draft naming a key free when the node did not say', () => {
        // The quote the node did not answer as a party: a draft naming no
        // key seats nothing, so it is covered by the gate's own rule; one
        // naming a key is the seating trade the page treats it as.
        expect(bondNotice(quote(), bond({ free_remaining: 32 }), false)).toBe('covered');
        expect(bondNotice(quote(), bond({ free_remaining: 32, headroom: 300 }), true)).toBe('seats');
        // The node's own answer wins over the reading off the draft.
        expect(bondNotice(quote({ allowance_applies: true }), bond({ free_remaining: 32 }), true)).toBe('covered');
    });

    /**
     * **A seat the member cannot sponsor is held on a member who owes them**
     * (`Due::Drawn`): no work bond, nothing of theirs set aside. Called
     * "short" there, the notice named a shortfall that refuses nothing.
     */
    it('says a drawn seat sets nothing of the member aside', () => {
        const seating = quote({ allowance_applies: false });
        // No room for the work bond, a buyer who can carry the seat.
        expect(bondNotice(seating, bond({ headroom: 0, seats_drawable: 1 }))).toBe('drawn');
        // No seat on their own reach, the same.
        expect(bondNotice(seating, bond({ seat_reach: 0, seats_drawable: 1 }))).toBe('drawn');
        // Nobody to draw on: the shortfall is real.
        expect(bondNotice(seating, bond({ headroom: 0, seats_drawable: 0 }))).toBe('short');
        // A member who can sponsor it pays for it, whoever else could.
        expect(bondNotice(seating, bond({ seats_drawable: 3 }))).toBe('seats');
        // And a draft that seats nobody is never drawn.
        expect(bondNotice(quote(), bond({ headroom: 0, free_remaining: 0, seats_drawable: 1 }))).toBe('short');
    });

    it('falls to the plain reservation when the allowance is spent and there is room', () => {
        expect(bondNotice(quote(), bond({ free_remaining: 0, headroom: 300 }))).toBe('reserves');
        expect(bondNotice(quote(), bond({ free_remaining: 0, headroom: 5 }))).toBe('short');
    });

    /**
     * **A ceiling is neither a price nor a promise.** A buyer pre-flighting a
     * purchase that may only pay the seller's debts down is quoted the class's
     * price, marked `at_most`, until the seller signs: whether it is free reads
     * the seller's book, which the node will not read to the buyer before
     * then. Read as a price, a member short of one bond unit was told the
     * write would be refused; the ledger made it free.
     *
     * Mutation that bites: drop the `at_most` branch; the first case below
     * reads `short`.
     */
    it('says a ceiling is at most, never short and never free', () => {
        const ceiling = quote({ at_most: true, allowance_applies: true });
        expect(bondNotice(ceiling, bond({ free_remaining: 0, headroom: 5 }))).toBe('at-most');
        expect(bondNotice(ceiling, bond({ free_remaining: 0, headroom: 300 }))).toBe('at-most');
        expect(bondNotice(ceiling, undefined)).toBe('at-most');
        // The allowance covers it whichever the ledger decides: nothing to say.
        expect(bondNotice(ceiling, bond({ free_remaining: 32 }))).toBe('covered');
    });
});

/**
 * **The notice is silent unless the draft blocks or holds something.** Free
 * for ever, covered by the allowance and seated on a buyer's reach hold
 * nothing of the signer's, and a line under every form saying so is the line
 * a member learns to skip. A device with no account is never billed — the
 * member who signs its first trade is — so it is told nothing either.
 */
describe('bondNoticeLine', () => {
    const states: BondNoticeState[] = [
        'unknown',
        'always-free',
        'covered',
        'seats',
        'drawn',
        'short',
        'reserves',
        'at-most',
    ];

    it('renders only what blocks or holds, for a member', () => {
        const shown = states.filter((s) => bondNoticeLine(s, true) !== null);
        expect(shown).toEqual(['seats', 'short', 'reserves', 'at-most']);
        expect(bondNoticeLine('short', true)).toBe('short');
        expect(bondNoticeLine('reserves', true)).toBe('reserves');
        expect(bondNoticeLine('seats', true)).toBe('seats');
        expect(bondNoticeLine('at-most', true)).toBe('at-most');
    });

    it('promises no refusal where another member signs too', () => {
        // The ledger sets it aside on the first signer that can
        // (`bond::bonded_party`), and the other's room is sealed to this device.
        expect(bondNoticeLine('short', true, true)).toBe('short-shared');
        expect(bondNoticeLine('short', true, false)).toBe('short');
        // What holds or is silent reads the same either way.
        for (const s of states.filter((s) => s !== 'short')) {
            expect(bondNoticeLine(s, true, true)).toBe(bondNoticeLine(s, true));
        }
        expect(bondNoticeLine('short', false, true)).toBeNull();
    });

    it('says nothing to a device with no account, whatever the quote', () => {
        for (const s of states) expect(bondNoticeLine(s, false)).toBeNull();
    });

    it('stays silent on what holds nothing of the signer', () => {
        expect(bondNoticeLine('always-free', true)).toBeNull();
        expect(bondNoticeLine('covered', true)).toBeNull();
        expect(bondNoticeLine('drawn', true)).toBeNull();
        expect(bondNoticeLine('unknown', true)).toBeNull();
    });
});
