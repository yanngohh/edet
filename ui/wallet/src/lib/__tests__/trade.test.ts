/**
 * How a purchase is paid, and which party each part is about — the
 * client-copy audit.
 *
 * A purchase pays the seller at once, in the ledger's order: what the seller
 * owes the buyer by IOU nets, then the BUYER's balance, then the community
 * covers the BUYER as far as their capacity reaches, and only the rest is an
 * IOU the seller holds alone. Every figure here is the buyer's — read on the
 * seller's capacity, a page would promise a cover the ledger never books — and
 * the one part that is the seller's risk is the last. The one exception is a
 * first purchase on a member's invitation: the buyer holds no row, and the
 * ledger covers it on the SELLER's standing (`sale::guarantee`), so the line
 * read on the buyer's zero capacity promised an IOU nobody covers where the
 * ledger booked the whole purchase to the community.
 */

import { describe, expect, it } from 'vitest';

import { asMember, asKey, type ContractView } from '../api';
import {
    beyondCoverHorizon,
    booksDebt,
    counterpartyIsUnbacked,
    directionOf,
    guaranteeReach,
    paymentLine,
    stoodBehind,
    tradeParties,
    tradeTermsOf,
} from '../trade';

const DUST = 0.01;

/** The buyer's own reading: every figure exact. */
function own(o: { amount: number; owedByIou?: number; balance?: number; capacity?: number; term?: number; horizon?: number }) {
    return paymentLine({
        amount: o.amount,
        owedByIou: o.owedByIou ?? 0,
        balance: o.balance ?? 0,
        capacity: o.capacity ?? 0,
        rounded: false,
        maturityEpochs: o.term ?? 30,
        coverHorizon: o.horizon ?? 365,
        dust: DUST,
    });
}

/**
 * **The three-way line**, after netting: the balance, the community's cover,
 * and the IOU — in that order, each taking what the one before it left.
 */
describe('how a purchase is paid, on the buyer’s own figures', () => {
    it('nets first, then the balance, then the cover, then an IOU', () => {
        const l = own({ amount: 100, owedByIou: 10, balance: 20, capacity: 50 });
        expect(l).toMatchObject({ nets: 10, rest: 90, fromBalance: 20, covered: 50, iou: 20, term: 'covered', bounds: false });
        // Every unit is accounted for, exactly once.
        expect(l.nets + (l.fromBalance ?? 0) + (l.covered ?? 0) + (l.iou ?? 0)).toBeCloseTo(100, 9);
    });

    it('is paid whole by the balance when it reaches, and books nothing', () => {
        const l = own({ amount: 40, balance: 100, capacity: 500 });
        expect(l).toMatchObject({ fromBalance: 40, covered: 0, iou: 0 });
        expect(booksDebt(l, DUST)).toBe(false);
    });

    it('nets whole against the seller’s IOUs, and moves no balance', () => {
        const l = own({ amount: 40, owedByIou: 60, balance: 100 });
        expect(l).toMatchObject({ nets: 40, rest: 0, fromBalance: 0, covered: 0, iou: 0 });
        expect(booksDebt(l, DUST)).toBe(false);
    });

    it('is covered whole where the capacity carries what the balance leaves', () => {
        const l = own({ amount: 100, balance: 30, capacity: 70 });
        expect(l).toMatchObject({ fromBalance: 30, covered: 70, iou: 0 });
        expect(booksDebt(l, DUST)).toBe(true);
    });

    it('is all an IOU for a key that holds nothing and that nobody backs', () => {
        const l = own({ amount: 25 });
        expect(l).toMatchObject({ nets: 0, fromBalance: 0, covered: 0, iou: 25 });
        expect(booksDebt(l, DUST)).toBe(true);
    });

    it('is covered by nobody past the cover horizon, however well the buyer is backed', () => {
        const l = own({ amount: 100, balance: 10, capacity: 10_000, term: 366, horizon: 365 });
        expect(l).toMatchObject({ term: 'beyond-horizon', fromBalance: 10, covered: 0, iou: 90 });
        // At the horizon itself the cover stands.
        expect(own({ amount: 100, capacity: 10_000, term: 365, horizon: 365 })).toMatchObject({ covered: 100, iou: 0 });
    });

    /**
     * **A purchase sent with no term books nothing**: the ledger refuses one
     * that netting and the balance do not pay whole. So it leaves no IOU,
     * whatever the buyer holds — the seller is paid in full or not at all.
     */
    it('leaves no cover and no IOU when it carries no term', () => {
        const l = own({ amount: 100, balance: 30, capacity: 500, term: 0 });
        expect(l).toMatchObject({ term: 'none', fromBalance: 30, covered: 0, iou: 0 });
    });

    it('books nothing for a remainder at or below dust, which the seller forgoes', () => {
        const l = own({ amount: 30.01, balance: 30, capacity: 500 });
        expect(l).toMatchObject({ fromBalance: 30, covered: 0, iou: 0 });
    });

    it('says nothing about the cover while the capacity is unknown', () => {
        const l = paymentLine({
            amount: 50,
            owedByIou: 0,
            balance: 10,
            capacity: undefined,
            rounded: false,
            maturityEpochs: 30,
            coverHorizon: 365,
        });
        expect(l).toMatchObject({ fromBalance: 10, covered: null, iou: null });
        // Past the horizon it needs no capacity to know: nothing is covered.
        const beyond = paymentLine({
            amount: 50,
            owedByIou: 0,
            balance: 10,
            capacity: undefined,
            rounded: false,
            maturityEpochs: 400,
            coverHorizon: 365,
        });
        expect(beyond).toMatchObject({ covered: 0, iou: 40 });
    });
});

/**
 * **The seller's reading is a bound**: a members row carries no balance, and
 * where amounts are sealed its capacity is rounded UP to a power of two, so
 * the true one lies in `(c/2, c]`. The IOU the seller is shown is the most it
 * could be left holding — never less than what the ledger books.
 */
describe('a first purchase on an invitation, covered on the seller’s standing', () => {
    it('is unknown to the buyer, and said to be the seller’s standing, never an IOU', () => {
        const l = paymentLine({
            amount: 100,
            owedByIou: 0,
            balance: 0,
            capacity: undefined,
            rounded: false,
            maturityEpochs: 30,
            coverHorizon: 365,
            dust: DUST,
            guarantor: true,
        });
        expect(l).toMatchObject({ rest: 100, covered: null, iou: null, guaranteed: true, term: 'covered' });
        expect(booksDebt(l, DUST)).toBe(true);
    });
    it('is read exactly by the seller on what they may confer, the rest an IOU', () => {
        const l = paymentLine({
            amount: 100,
            owedByIou: 0,
            balance: 0,
            capacity: 1250,
            rounded: false,
            maturityEpochs: 30,
            coverHorizon: 365,
            dust: DUST,
            guarantor: true,
        });
        expect(l).toMatchObject({ covered: 100, iou: 0, bounds: false, guaranteed: true });
        const short = paymentLine({
            amount: 100,
            owedByIou: 0,
            balance: 0,
            capacity: 60,
            rounded: false,
            maturityEpochs: 30,
            coverHorizon: 365,
            dust: DUST,
            guarantor: true,
        });
        expect(short).toMatchObject({ covered: 60, iou: 40, guaranteed: true });
    });
    it('covers nothing past the cover horizon, invitation or not', () => {
        const l = paymentLine({
            amount: 100,
            owedByIou: 0,
            balance: 0,
            capacity: 1250,
            rounded: false,
            maturityEpochs: 400,
            coverHorizon: 365,
            dust: DUST,
            guarantor: true,
        });
        expect(l).toMatchObject({ covered: 0, iou: 100, term: 'beyond-horizon', guaranteed: true });
    });
    it('is an ordinary purchase without the flag, so an existing reading is unchanged', () => {
        expect(own({ amount: 100 })).toMatchObject({ covered: 0, iou: 100, guaranteed: false });
    });
});

/**
 * **A first purchase another member stands behind**: a newcomer seated by
 * selling to a member, whose first purchase that member covers on its own
 * standing up to what it paid (`sale::stood_behind`). Read on the newcomer's
 * zero capacity, the line promised an IOU the ledger never books.
 *
 * Mutation that bites: drop the stood branch from `paymentLine`; the
 * newcomer is promised an IOU of the whole purchase.
 */
describe('a first purchase stood behind by the member that bought from the buyer', () => {
    const stoodLine = (o: { capacity?: number; conferrable?: number; term?: number; balance?: number }) =>
        paymentLine({
            amount: 100,
            owedByIou: 0,
            balance: o.balance ?? 0,
            capacity: o.capacity ?? 0,
            rounded: false,
            maturityEpochs: o.term ?? 30,
            coverHorizon: 365,
            dust: DUST,
            stood: { by: 7, upTo: 60, conferrable: o.conferrable },
        });
    it('is unknown to the newcomer and named as that member’s standing, never an IOU', () => {
        expect(stoodLine({})).toMatchObject({
            covered: null,
            iou: null,
            guaranteed: true,
            stoodBy: 7,
            stoodUpTo: 60,
            term: 'covered',
        });
        expect(booksDebt(stoodLine({}), DUST)).toBe(true);
    });
    it('is read by the member standing behind it up to the seating and what it may confer', () => {
        expect(stoodLine({ conferrable: 1000 })).toMatchObject({ covered: 60, iou: 40, guaranteed: true });
        expect(stoodLine({ conferrable: 25 })).toMatchObject({ covered: 25, iou: 75 });
        expect(stoodLine({ conferrable: 1000, balance: 50 })).toMatchObject({ fromBalance: 50, covered: 50, iou: 0 });
    });
    it('covers nothing past the cover horizon, and gives way to cover of the buyer’s own', () => {
        expect(stoodLine({ term: 400 })).toMatchObject({ covered: 0, iou: 100, term: 'beyond-horizon' });
        expect(stoodLine({ capacity: 30 })).toMatchObject({ covered: 30, iou: 70, guaranteed: false, stoodBy: null });
    });
    it('stands while the window does and its member is active, the figure the member’s own', () => {
        const window = { by: 7, until: 40, up_to: 60 };
        const active = () => 'active' as const;
        expect(stoodBehind(window, 40, active, null)).toEqual({ by: 7, upTo: 60, conferrable: undefined });
        expect(stoodBehind(window, 41, active, null)).toBeNull();
        expect(stoodBehind(window, 40, () => 'exited', null)).toBeNull();
        expect(stoodBehind(window, 40, () => 'suspended', null)).toBeNull();
        expect(stoodBehind(window, 40, () => undefined, null)).toMatchObject({ by: 7 });
        expect(stoodBehind(window, 40, active, { id: 7, conferrable: 500 })).toMatchObject({ conferrable: 500 });
        expect(stoodBehind(window, 40, active, { id: 8, conferrable: 500 })).toMatchObject({ conferrable: undefined });
        expect(stoodBehind(null, 40, active, null)).toBeNull();
    });
});

describe('how a purchase is paid, as the seller reads it', () => {
    function seller(o: { amount: number; owedByIou?: number; capacity?: number; rounded?: boolean; term?: number }) {
        return paymentLine({
            amount: o.amount,
            owedByIou: o.owedByIou ?? 0,
            balance: null,
            capacity: o.capacity,
            rounded: o.rounded ?? false,
            maturityEpochs: o.term ?? 30,
            coverHorizon: 365,
            dust: DUST,
        });
    }

    it('cannot see the balance, so reads the IOU as if the buyer paid none of it', () => {
        const l = seller({ amount: 100, capacity: 60 });
        expect(l).toMatchObject({ fromBalance: null, covered: 60, iou: 40, bounds: true });
    });

    it('reads a rounded capacity at half for the IOU, and whole for the cover', () => {
        // Served 64: the true capacity is above 32 and at most 64.
        const l = seller({ amount: 100, capacity: 64, rounded: true });
        expect(l.covered).toBe(64);
        expect(l.iou).toBe(68);
        // The bound holds for every capacity the bucket could stand for.
        for (const truth of [32.01, 40, 64]) {
            const exact = own({ amount: 100, capacity: truth });
            expect(exact.iou!).toBeLessThanOrEqual(l.iou!);
            expect(exact.covered!).toBeLessThanOrEqual(l.covered!);
        }
    });

    it('never tells a seller less IOU than any balance the buyer might hold', () => {
        const bound = seller({ amount: 100, capacity: 30 });
        for (const balance of [0, 10, 70, 100, 150]) {
            expect(own({ amount: 100, balance, capacity: 30 }).iou!).toBeLessThanOrEqual(bound.iou!);
        }
    });

    it('nets exactly, since both parties hold the rows netted', () => {
        const l = seller({ amount: 100, owedByIou: 30, capacity: 0 });
        expect(l).toMatchObject({ nets: 30, rest: 70, iou: 70 });
    });

    it('is paid in full or refused when the purchase carries no term', () => {
        expect(seller({ amount: 100, capacity: 0, term: 0 })).toMatchObject({ covered: 0, iou: 0, term: 'none' });
    });
});

describe('whether a counterparty has anything behind them', () => {
    it('is a separate question, and only about arbitration', () => {
        expect(counterpartyIsUnbacked(0, DUST)).toBe(true);
        expect(counterpartyIsUnbacked(DUST, DUST)).toBe(true);
        expect(counterpartyIsUnbacked(DUST * 2, DUST)).toBe(false);
    });

    it('never says it of a seed member, whose own declaration binds them', () => {
        // A founder's backing excludes their own seed, so it reads zero.
        expect(counterpartyIsUnbacked(0, DUST, 1250)).toBe(false);
        expect(counterpartyIsUnbacked(0, DUST, 0)).toBe(true);
        expect(counterpartyIsUnbacked(0, DUST, undefined)).toBe(true);
    });

    it('is unknown rather than true before their row has arrived', () => {
        expect(counterpartyIsUnbacked(undefined, DUST)).toBe(false);
    });

    /**
     * A defaulter whose leg its seed member paid is served no backing (the
     * seed no longer stands behind its piece), and its zero is a record: it is
     * never told "no standing yet, not a mark against them".
     */
    it('never says it of a member with an open default', () => {
        expect(counterpartyIsUnbacked(0, DUST, undefined, 600)).toBe(false);
        expect(counterpartyIsUnbacked(0, DUST, undefined, DUST)).toBe(true);
        expect(counterpartyIsUnbacked(0, DUST, undefined, 0)).toBe(true);
    });
});

describe('which party is which', () => {
    const me = asMember(1);
    const them = asMember(2);

    it('makes the member the buyer when they bought', () => {
        expect(tradeParties('buy', me, them)).toEqual({ buyer: me, seller: them });
    });

    it('makes the counterparty the buyer when the member sold', () => {
        expect(tradeParties('sell', me, them)).toEqual({ buyer: them, seller: me });
    });

    it('carries a counterparty named by KEY through either direction', () => {
        // A party with no member id is named by key on whichever side it
        // stands: the newcomer a member sells to, or the seller a keyed buyer
        // names when it cannot look the id up. The trade is what seats the
        // key's row.
        const key = asKey(new Array(32).fill(7));
        expect(tradeParties('sell', me, key).buyer).toEqual(key);
        expect(tradeParties('buy', me, key).seller).toEqual(key);
    });

    it('never puts the same party on both sides', () => {
        for (const d of ['buy', 'sell'] as const) {
            const p = tradeParties(d, me, them);
            expect(p.buyer).not.toEqual(p.seller);
        }
    });
});

/**
 * **What a request binds its signer to**, read off the transaction itself —
 * the terms a seller never saw before signing: the due date's term and the
 * panel it pins.
 */
describe('tradeTermsOf', () => {
    const arb = { arbiters: [7], quorum: 1, window_epochs: 60, award_cap: 30 };

    it('reads a purchase as the buyer paying the seller', () => {
        const t = tradeTermsOf({ Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 30, arb: null } });
        expect(t).toEqual({ buyer: { Member: 2 }, seller: { Member: 1 }, amount: 30, maturityEpochs: 30, arb: null });
    });

    it('carries the panel a purchase pins', () => {
        const t = tradeTermsOf({ Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 30, arb } });
        expect(t?.arb).toEqual(arb);
    });

    it('answers null for what is not a readable purchase', () => {
        expect(tradeTermsOf({ Extend: { contract: 1, new_maturity_epoch: 3 } })).toBeNull();
        expect(tradeTermsOf({ Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30 } })).toBeNull();
    });

    /**
     * **A sale that only nets is not a purchase that pays anything.** Read as
     * one, the creditor reviewing it would be told how they pay — the buyer
     * of a sale is the one paying — when it only nets what is owed them.
     * Nothing on the wire says so: it is read off the book.
     */
    it('answers null for a sale that only nets what the seller owes by IOU, read off the book', () => {
        const owed: ContractView[] = [
            {
                id: 4,
                debtor: 1,
                creditor: 2,
                outstanding: 30,
                original: 30,
                status: 'active',
                maturity_epoch: 130,
                created_epoch: 100,
                accepted_epoch: 100,
                owed: 'purchase',
                community_part: 0,
                creditor_part: 30,
                in_kind: 30,
                covered: false,
                uncovered: 30,
            },
        ];
        const paying = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 0, arb: null } };
        expect(tradeTermsOf(paying, owed, 0.01)).toBeNull();
        // Without the book it reads as the purchase it is on the wire…
        expect(tradeTermsOf(paying)?.amount).toBe(30);
        // …and a purchase past what is owed pays the rest, so it has terms.
        const more = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 45, maturity_epochs: 30, arb: null } };
        expect(tradeTermsOf(more, owed, 0.01)?.amount).toBe(45);
        // A debt owed to the COMMUNITY is not the buyer's to net: the same
        // row covered whole nets nothing, and the sale reads as a purchase.
        const covered = [{ ...owed[0], community_part: 30, creditor_part: 0, in_kind: 0, covered: true, uncovered: 0 }];
        expect(tradeTermsOf(paying, covered, 0.01)?.amount).toBe(30);
    });

    it('says which side the viewer is on', () => {
        const t = tradeTermsOf({ Sale: { seller: { Member: 1 }, buyer: { Key: [7, 7] }, amount: 30, maturity_epochs: 30, arb: null } })!;
        expect(directionOf(t, { Member: 1 })).toBe('sell');
        expect(directionOf(t, { Key: [7, 7] })).toBe('buy');
        expect(directionOf(t, { Member: 9 })).toBeNull();
        expect(directionOf(t, null)).toBeNull();
    });
});

describe('beyondCoverHorizon', () => {
    it('flags a term past the horizon, and says nothing while it is unknown', () => {
        expect(beyondCoverHorizon(366, 365)).toBe(true);
        expect(beyondCoverHorizon(365, 365)).toBe(false);
        expect(beyondCoverHorizon(10_000, undefined)).toBe(false);
    });
});

/**
 * **How the cover splits the price**: on the covered part `c` the buyer owes
 * the community exactly `c`, and the seller is paid `c` whole, as any
 * receipt. So the room carries the cover, `min(room, what is left)`, the IOU
 * is the rest of the price, and the line names no cost at all.
 *
 * Mutation that bites: hold back any part of the room for a charge on the
 * cover and the room of exactly the price leaves an IOU.
 */
describe('how the cover splits the price', () => {
    function split(o: { amount: number; balance?: number | null; capacity?: number; term?: number; rounded?: boolean }) {
        return paymentLine({
            amount: o.amount,
            owedByIou: 0,
            balance: o.balance === undefined ? 0 : o.balance,
            capacity: o.capacity,
            rounded: o.rounded ?? false,
            maturityEpochs: o.term ?? 30,
            coverHorizon: 365,
            dust: DUST,
        });
    }

    it('covers the price as far as the room reaches, and the rest is an IOU', () => {
        const l = split({ amount: 100, capacity: 95.5 });
        expect(l).toMatchObject({ covered: 95.5, iou: 4.5, booked: false });
        // The price is accounted for once, and nothing beside it.
        expect((l.fromBalance ?? 0) + (l.covered ?? 0) + (l.iou ?? 0)).toBeCloseTo(100, 9);
        expect(l).not.toHaveProperty('fee');
    });

    it('covers the whole price for a buyer backed for exactly the price, with no IOU', () => {
        // Backed for 1,000 and buying 1,000: the buyer owes the community
        // 1,000.00 and the seller is paid all of it.
        const l = split({ amount: 1000, capacity: 1000 });
        expect(l).toMatchObject({ covered: 1000, iou: 0 });
        expect(booksDebt(l, DUST)).toBe(true);
        // A year's term covers the same: cover is not priced by time.
        expect(split({ amount: 1000, capacity: 1000, term: 365 })).toMatchObject({ covered: 1000, iou: 0 });
    });

    it('covers what the negative debt leaves, and the IOU only past the room', () => {
        expect(split({ amount: 100, balance: 40, capacity: 1000 })).toMatchObject({ fromBalance: 40, covered: 60, iou: 0 });
        expect(split({ amount: 100, balance: 29.9, capacity: 20 })).toMatchObject({ fromBalance: 29.9, covered: 20, iou: 50.1 });
    });

    it('covers nothing past the horizon or with no term', () => {
        expect(split({ amount: 100, capacity: 1000, term: 400 })).toMatchObject({ covered: 0, iou: 100 });
        expect(split({ amount: 100, capacity: 1000, term: 0 })).toMatchObject({ covered: 0, iou: 0 });
        expect(split({ amount: 100, capacity: undefined, term: 90 })).toMatchObject({ covered: null, iou: null });
    });

    it('bounds a seller’s reading: never less IOU than the ledger books', () => {
        // Served 64, rounded: the true capacity is in (32, 64].
        const bound = split({ amount: 100, balance: null, capacity: 64, rounded: true });
        expect(bound).toMatchObject({ covered: 64, iou: 68 });
        for (const truth of [32.01, 40, 64]) {
            const exact = split({ amount: 100, capacity: truth });
            expect(exact.iou!).toBeLessThanOrEqual(bound.iou!);
            expect(exact.covered!).toBeLessThanOrEqual(bound.covered!);
        }
    });

    it('takes a dry run’s figures as exact, in place of every bound', () => {
        // A seller reading a sealed row, and the node's dry run of this very
        // envelope: what it books is exact, and the balance's part follows.
        const l = paymentLine({
            amount: 100,
            owedByIou: 0,
            balance: null,
            capacity: 64,
            rounded: true,
            maturityEpochs: 30,
            coverHorizon: 365,
            dust: DUST,
            booked: { covered: 60, uncovered: 10 },
        });
        expect(l).toMatchObject({ fromBalance: 30, covered: 60, iou: 10, bounds: false, booked: true });
    });
});

describe('how far a guarantee reaches, read by the member that gives it', () => {
    const params = (value: number) => ({
        governed: [{ key: 'StakeFraction', value, min: 0.1, max: 1, last_amend_epoch: null }],
        v_base: 1,
        dust: 0.01,
    });
    // The ledger stakes the purchase as far as φ of the guarantor's
    // conferrable (`Params::stake_cap`); read whole, an inviter at φ ½ was
    // promised twice the cover the ledger books.
    it('is φ of the conferrable, floored to the minor unit', () => {
        expect(guaranteeReach(200, params(0.5) as never)).toBe(100);
        expect(guaranteeReach(100.01, params(0.5) as never)).toBe(50);
    });
    it('is the conferrable whole at φ 1, and φ is clamped to its range', () => {
        expect(guaranteeReach(200, params(1) as never)).toBe(200);
        expect(guaranteeReach(200, params(0.01) as never)).toBe(20);
    });
    it('is unknown while φ or the conferrable is', () => {
        expect(guaranteeReach(200, null)).toBeUndefined();
        expect(guaranteeReach(undefined, params(0.5) as never)).toBeUndefined();
    });
});
