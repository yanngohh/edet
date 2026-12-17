/**
 * The purchase form at rest: who and how much on screen, how it will be paid
 * beside them, and the term and the panel folded behind one line that says
 * what they are.
 */
import { describe, expect, it } from 'vitest';

import { buyOptionsLine, followAuto, pricedOnBook, saleTerm } from '../buyform';
import { paymentLine, type PaymentLine } from '../trade';

/** A purchase of `amount`, read on the buyer's own figures at a 30-epoch term. */
function line(o: { amount: number; owedByIou?: number; balance?: number; capacity?: number }): PaymentLine {
    return paymentLine({
        amount: o.amount,
        owedByIou: o.owedByIou ?? 0,
        balance: o.balance ?? 0,
        capacity: o.capacity ?? 0,
        rounded: false,
        maturityEpochs: 30,
        coverHorizon: 365,
        dust: 0.01,
    });
}

/** Nets entirely against the seller's IOUs to the buyer. */
const netted = line({ amount: 10, owedByIou: 10 });
/** Nets part, and the balance pays the rest. */
const paidFromBalance = line({ amount: 30, owedByIou: 10, balance: 20 });
/** The balance falls short, and the community covers the rest. */
const covered = line({ amount: 30, balance: 10, capacity: 50 });
/** Nothing held and nobody backing: all of it an IOU. */
const iou = line({ amount: 30 });

/**
 * **The maturity follows the network's minimum until the member types one.**
 * Seeded once from the fallback before `/network` answered, the field kept
 * the fallback for good and a purchase went out at a term nobody chose.
 */
describe('a field that follows its default', () => {
    it('takes the default while empty', () => {
        expect(followAuto('', '', '30')).toBe('30');
    });

    it('moves with the default it still holds', () => {
        // The fallback 1 was written before the network answered 30.
        expect(followAuto('1', '1', '30')).toBe('30');
    });

    it('keeps what the member typed', () => {
        expect(followAuto('45', '30', '30')).toBe('45');
        expect(followAuto('45', '30', '31')).toBe('45');
    });
});

describe('the folded options line', () => {
    it('says the date and no panel for a purchase that books', () => {
        expect(buyOptionsLine({ dueDate: '2026-10-28', line: covered, dust: 0.01, withArb: false, arbiters: 0 })).toEqual({
            due: 'date',
            panel: null,
        });
        expect(buyOptionsLine({ dueDate: '2026-10-28', line: iou, dust: 0.01, withArb: false, arbiters: 0 }).due).toBe('date');
    });

    it('says the panel and its size once one is agreed', () => {
        expect(buyOptionsLine({ dueDate: '2026-10-28', line: covered, dust: 0.01, withArb: true, arbiters: 3 })).toEqual({
            due: 'date',
            panel: 3,
        });
    });

    it('says nothing falls due for a purchase that books nothing', () => {
        expect(buyOptionsLine({ dueDate: '2026-10-28', line: netted, dust: 0.01, withArb: false, arbiters: 0 }).due).toBe('nothing');
        expect(buyOptionsLine({ dueDate: '2026-10-28', line: paidFromBalance, dust: 0.01, withArb: false, arbiters: 0 }).due).toBe(
            'nothing',
        );
        // A panel changes nothing about what is booked.
        expect(buyOptionsLine({ dueDate: '2026-10-28', line: paidFromBalance, dust: 0.01, withArb: true, arbiters: 1 }).due).toBe(
            'nothing',
        );
    });

    it('flags a term with no date to show', () => {
        expect(buyOptionsLine({ dueDate: null, line: covered, dust: 0.01, withArb: false, arbiters: 0 }).due).toBe('invalid');
        // Nothing read yet: it may book, so the term is asked for.
        expect(buyOptionsLine({ dueDate: null, line: null, dust: 0.01, withArb: false, arbiters: 0 }).due).toBe('invalid');
    });
});

/**
 * **A purchase that books nothing goes out term-less.** Without a term the
 * ledger refuses one that would book, so it can never become a debt the
 * buyer did not date — whatever the book and the balance are by the time it
 * commits.
 */
describe('the term a purchase is sent with', () => {
    it('is none when netting and the balance pay it whole', () => {
        expect(saleTerm({ line: netted, dust: 0.01, chosen: 30 })).toBe(0);
        expect(saleTerm({ line: paidFromBalance, dust: 0.01, chosen: 30 })).toBe(0);
    });

    it('is the one chosen when any of it books — a covered part or an IOU', () => {
        expect(saleTerm({ line: covered, dust: 0.01, chosen: 30 })).toBe(30);
        expect(saleTerm({ line: iou, dust: 0.01, chosen: 45 })).toBe(45);
    });

    it('is the one chosen while nothing is known, since a term reaches nobody where nothing books', () => {
        expect(saleTerm({ line: null, dust: 0.01, chosen: 30 })).toBe(30);
        const unknownCapacity = paymentLine({
            amount: 30,
            owedByIou: 0,
            balance: 0,
            capacity: undefined,
            rounded: false,
            maturityEpochs: 30,
            coverHorizon: 365,
        });
        expect(saleTerm({ line: unknownCapacity, dust: 0.01, chosen: 30 })).toBe(30);
    });

    it('books nothing for a remainder at or below dust, which the seller forgoes', () => {
        const hair = line({ amount: 30.01, balance: 30 });
        expect(saleTerm({ line: hair, dust: 0.01, chosen: 30 })).toBe(0);
    });
});

/**
 * A purchase paid from the buyer's negative debt is free when all of it pays
 * down what the seller owes (`sale::pays_down`), which the node alone can
 * see. Quoted at an amount of nothing, the node reads an ordinary bonded
 * sale and the notice says a bond is held that the ledger then waives.
 *
 * Mutation that bites: return `o.repayment` alone — the paid-from-balance
 * case goes back to being priced at nothing.
 */
describe('the amount the bond notice prices a purchase at', () => {
    it('is its own where it books nothing and carries no panel', () => {
        expect(pricedOnBook({ repayment: false, withArb: false, line: paidFromBalance, dust: 0.01 })).toBe(true);
        expect(pricedOnBook({ repayment: false, withArb: false, line: netted, dust: 0.01 })).toBe(true);
        expect(pricedOnBook({ repayment: true, withArb: false, line: null, dust: 0.01 })).toBe(true);
    });

    it('is none where it books, carries a panel, or is not read yet', () => {
        expect(pricedOnBook({ repayment: false, withArb: false, line: covered, dust: 0.01 })).toBe(false);
        expect(pricedOnBook({ repayment: false, withArb: false, line: iou, dust: 0.01 })).toBe(false);
        expect(pricedOnBook({ repayment: false, withArb: true, line: paidFromBalance, dust: 0.01 })).toBe(false);
        expect(pricedOnBook({ repayment: false, withArb: false, line: null, dust: 0.01 })).toBe(false);
    });
});
