/**
 * **Which sale is a repayment is the ledger's reading of the book**
 * (`sale::repays`), and the wallet reads the same book the same way: the
 * purchase form says what a purchase from one's debtor nets and sends one that
 * books nothing term-less, and the acceptance rule signs a repayment of its
 * own member's IOU and nothing else that only nets. Nothing on the wire marks
 * one.
 *
 * **Only an IOU nets.** A row's covered part is owed to the COMMUNITY, so a
 * purchase between its debtor and its creditor pays it no more than any other
 * purchase does; what nets is the creditor's part (`creditor_part`).
 *
 * The two constants the check reads are pinned by READING the Rust source,
 * the way `error-codes.test.ts` reads `errors.rs`: a copied number is pinned
 * to whatever was last pasted.
 */

import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import type { ContractView } from '../api';
import {
    iousHeldBy,
    installmentFloor,
    isRepayment,
    saleOutcomeOf,
    MAX_INSTALLMENTS,
    MINOR,
    nettable,
    netsEntirely,
    owedTo,
    repays,
    saleOutcome,
    toMinor,
    totalOwed,
} from '../repay';

const HERE = dirname(fileURLToPath(import.meta.url));
const CONSTANTS_RS = join(HERE, '..', '..', '..', '..', '..', 'crates', 'kernel', 'src', 'constants.rs');

/** An IOU: the whole row owed to its creditor, unless `over` says otherwise. */
const row = (id: number, over: Partial<ContractView> = {}): ContractView => {
    const outstanding = over.outstanding ?? 40;
    return {
        id,
        debtor: 1,
        creditor: 2,
        outstanding,
        original: 40,
        status: 'active',
        maturity_epoch: 100 + id,
        created_epoch: 0,
        accepted_epoch: 0,
        owed: 'creditor',
        community_part: 0,
        creditor_part: outstanding,
        in_kind: over.in_kind ?? over.creditor_part ?? outstanding,
        covered: false,
        uncovered: outstanding,
        ...over,
    };
};

const DUST = 0.01;

/**
 * **What leaving gives up**: the IOU part of every open row owed to the
 * member by somebody else, whose payments go to the reserve once it has
 * exited. Never a row's community part, a leg naming the member itself, or a
 * closed row.
 *
 * Mutation that bites: sum `outstanding` instead of `creditor_part`; the
 * purchase's covered part is counted as given up.
 */
describe('the IOUs an exit gives up', () => {
    it('sums the IOU part of every open row others owe the member', () => {
        const rows = [
            row(1, { debtor: 3, creditor: 1 }),
            row(2, { debtor: 4, creditor: 1, owed: 'purchase', community_part: 30, creditor_part: 10, status: 'expired' }),
            row(3, { debtor: 1, creditor: 1, owed: 'community', community_part: 40, creditor_part: 0 }),
            row(4, { debtor: 1, creditor: 1, owed: 'levy', community_part: 0, creditor_part: 40, status: 'expired' }),
            row(5, { debtor: 3, creditor: 1, status: 'settled' }),
            row(6, { debtor: 3, creditor: 2 }),
        ];
        expect(iousHeldBy(rows, 1)).toBe(50);
        expect(iousHeldBy(rows, 9)).toBe(0);
        expect(iousHeldBy(rows, null)).toBe(0);
        expect(iousHeldBy(undefined, 1)).toBe(0);
    });
});

describe('the constants a repayment reads', () => {
    it('are the ledger’s own', () => {
        const src = readFileSync(CONSTANTS_RS, 'utf8');
        const minor = src.match(/pub const MINOR: f64 = ([0-9.]+);/);
        const installments = src.match(/pub const MAX_INSTALLMENTS: u64 = (\d+);/);
        expect(minor, 'MINOR is no longer declared where this reads it').not.toBeNull();
        expect(installments, 'MAX_INSTALLMENTS is no longer declared where this reads it').not.toBeNull();
        expect(Number(minor![1])).toBe(MINOR);
        expect(Number(installments![1])).toBe(MAX_INSTALLMENTS);
    });
});

describe('the book a sale nets against', () => {
    /**
     * **Due-date first, not id first.** A debtor owing one creditor a long
     * IOU booked early and a short one booked later pays the short one when
     * it falls due; a defaulted row is past its date, so it comes first.
     */
    it('walks the pair’s IOUs in the order the ledger nets them', () => {
        const rows = [
            row(1, { maturity_epoch: 300 }),
            row(2, { maturity_epoch: 120 }),
            row(3, { maturity_epoch: 90, status: 'expired' }),
            row(4, { maturity_epoch: 120 }),
            row(5, { creditor: 9 }),
            row(6, { status: 'settled', outstanding: 0 }),
            row(7, { debtor: 9 }),
            // Owed to the community: not the buyer's to net.
            row(8, { owed: 'purchase', community_part: 40, creditor_part: 0, covered: true, uncovered: 0 }),
            // One minor unit to its creditor still nets: netting forgives nothing.
            row(9, { outstanding: 0.01, maturity_epoch: 500 }),
        ];
        expect(owedTo(rows, 1, 2).map((c) => c.id)).toEqual([3, 2, 4, 1, 9]);
        expect(totalOwed(owedTo(rows, 1, 2))).toBe(160.01);
    });

    it('counts only the creditor’s part of a purchase that is partly covered', () => {
        const mixed = row(1, { owed: 'purchase', outstanding: 100, original: 100, community_part: 70, creditor_part: 30, covered: true, uncovered: 30 });
        expect(owedTo([mixed], 1, 2)).toHaveLength(1);
        expect(totalOwed([mixed])).toBe(30);
        expect(nettable([mixed], 100)).toBe(30);
    });

    it('reads an amount onto the minor grid the way the ledger does', () => {
        expect(toMinor(0.1 + 0.2)).toBe(30);
        expect(toMinor(12.345)).toBe(1234);
        expect(toMinor(-1)).toBe(0);
        expect(toMinor(Number.NaN)).toBe(0);
    });
});

/**
 * `sale::repays`, clause by clause: the whole amount nets, every row it
 * reaches but the last closes, the last takes at least its floor, and nothing
 * at or below dust is left over.
 */
describe('a repayment', () => {
    const rows = owedTo([row(1, { outstanding: 5, original: 5 }), row(2, { outstanding: 1280, original: 1280 })], 1, 2);

    it('is a sale whose whole amount nets', () => {
        expect(repays(rows, 5, DUST)).toBe(true); // closes row 1 exactly
        expect(repays(rows, 1285, DUST)).toBe(true); // closes both
        expect(repays(rows, 15, DUST)).toBe(true); // closes 1, takes the floor of 2
        expect(repays(rows, 1285.01, DUST)).toBe(false); // more than is owed
        expect(repays([], 5, DUST)).toBe(false); // nothing owed
    });

    /** The floor binds only the row the payment STOPS on, and only when it
     *  leaves that row open: a payment that closes a row is never below it. */
    it('takes at least the installment floor of the row it leaves open', () => {
        // 5 closes row 1, then 9.99 would be left on a row whose floor is 10.
        expect(repays(rows, 14.99, DUST)).toBe(false);
        const out = saleOutcome(rows, 14.99, DUST);
        expect(out.kind).toBe('nets');
        if (out.kind === 'nets') expect(out.floor).toEqual({ row: rows[1], min: 10 });
    });

    /** A floor that is not a whole minor unit rounds UP: the ledger compares
     *  `take × 128 < original`, so the least that passes is the ceiling. */
    it('rounds the floor up to the next minor unit', () => {
        const one = owedTo([row(1, { outstanding: 100, original: 100 })], 1, 2);
        expect(repays(one, 0.78)).toBe(false);
        expect(repays(one, 0.79)).toBe(true);
        expect(installmentFloor(one[0])).toBe(0.79);
        const out = saleOutcome(one, 0.78);
        if (out.kind === 'nets') expect(out.floor?.min).toBe(0.79);
    });

    /** A remainder at or below dust is one the ledger's repayment stops short
     *  of, so it is no repayment — even where the next row's floor would take
     *  it — and the reason named is not a floor. */
    it('leaves nothing at or below dust over', () => {
        const two = owedTo([row(1, { outstanding: 10, original: 10 }), row(2, { outstanding: 1, original: 1 })], 1, 2);
        expect(repays(two, 10.01, DUST)).toBe(false);
        const out = saleOutcome(two, 10.01, DUST);
        expect(out).toEqual({ kind: 'nets', owed: 11, floor: null });
        // An ordinary sale nets all of it: netting forgives nothing.
        expect(nettable(two, 10.01)).toBe(10.01);
        expect(repays(two, 10.02, DUST)).toBe(true);
    });

    it('is nothing at or below dust', () => {
        expect(saleOutcome(rows, 0.01, DUST).kind).toBe('nothing');
        expect(saleOutcome(rows, 0, DUST).kind).toBe('nothing');
    });
});

describe('an ordinary purchase from one’s debtor', () => {
    const rows = owedTo([row(1, { outstanding: 30, original: 30 }), row(2, { outstanding: 10, original: 1280 })], 1, 2);

    /** Past what is owed by IOU it nets everything, with no floor, and the
     *  rest is paid like any purchase. */
    it('nets what it can and leaves the rest to be paid', () => {
        expect(saleOutcome(rows, 55, DUST)).toEqual({ kind: 'rest', owed: 40, nets: 40, rest: 15 });
    });

    /** Below the floor it is not refused: it nets, and pays its bond. */
    it('still nets all of a part payment under the floor', () => {
        // 30 closes row 1; 5 on row 2 is under its floor of 10.
        const out = saleOutcome(rows, 35, DUST);
        expect(out.kind).toBe('nets');
        expect(nettable(rows, 35)).toBe(35);
    });
});

describe('a transaction read against the book', () => {
    const book = [row(1, { outstanding: 30, original: 30 })];
    const sale = (amount: number, seller: unknown = { Member: 1 }, buyer: unknown = { Member: 2 }) => ({
        Sale: { seller, buyer, amount, maturity_epochs: 0, arb: null },
    });

    it('is no free repayment once the sale carries a panel, though it still nets all of it', () => {
        const withPanel = {
            Sale: { ...sale(30).Sale, arb: { arbiters: [3, 4], quorum: 2, window_epochs: 60, award_cap: 30 } },
        };
        expect(isRepayment(withPanel, book, DUST)).toBe(false);
        expect(netsEntirely(withPanel, book, DUST)).toBe(true);
        expect(saleOutcomeOf(withPanel, book, DUST)?.kind).toBe('nets');
    });

    it('is a repayment where the ledger would find one, and not otherwise', () => {
        expect(isRepayment(sale(30), book, DUST)).toBe(true);
        expect(isRepayment(sale(31), book, DUST)).toBe(false);
        // The other direction owes nothing.
        expect(isRepayment(sale(30, { Member: 2 }, { Member: 1 }), book, DUST)).toBe(false);
        // A party named by key is one the wallet cannot place in the book.
        expect(isRepayment(sale(30, { Member: 1 }, { Key: [1, 2] }), book, DUST)).toBe(false);
        // Rows the caller does not hold read as nothing owed.
        expect(isRepayment(sale(30), [], DUST)).toBe(false);
        expect(isRepayment({ Extend: { contract: 1, new_maturity_epoch: 2 } }, book, DUST)).toBe(false);
        expect(isRepayment(null, book, DUST)).toBe(false);
    });

    it('is no repayment of a debt owed to the community', () => {
        const covered = [row(1, { owed: 'purchase', outstanding: 30, original: 30, community_part: 30, creditor_part: 0, covered: true, uncovered: 0 })];
        expect(isRepayment(sale(30), covered, DUST)).toBe(false);
        expect(netsEntirely(sale(30), covered, DUST)).toBe(false);
    });

    it('nets entirely for a repayment and for a part payment under the floor, never for one that pays more', () => {
        const big = [row(1, { outstanding: 30, original: 12_800 })];
        expect(netsEntirely(sale(30), book, DUST)).toBe(true);
        expect(netsEntirely(sale(20), big, DUST)).toBe(true); // under the floor of 100: bonded, still moves no balance
        expect(isRepayment(sale(20), big, DUST)).toBe(false);
        expect(netsEntirely(sale(31), book, DUST)).toBe(false);
    });
});
