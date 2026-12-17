/**
 * **What a member sold over the last term, beside what it stands behind**
 * (`lib/sales.ts`, `/member`'s `sold`): the guaranteed sale's card says what
 * the seller sold and warns where its open guarantees and this one's cover
 * come to more; a seed amendment's card says what its author sold. Nothing
 * before the chain has run a term whole, which is what keeps a fresh
 * community's invitations free of warnings.
 *
 * Mutations that bite: read `this_term` in `soldLastTerm`; a figure is shown
 * in the first term. Leave this sale's cover out of `guaranteeAgainstSales`;
 * the seller standing behind exactly two terms of sales before it is not
 * warned that this one passes it. Compare with one term of sales rather than
 * `LEG_TERMS` (the leg falls due that many terms after a default); a seller
 * is warned at a figure it has two terms to pay. Count an expired row in `standingBehind`; a
 * guarantee whose loss already landed is counted again.
 */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import type { ContractView, MemberDetail } from '../api';
import { guaranteeAgainstSales, LEG_TERMS, soldLastTerm, standingBehind } from '../sales';

const ME = 4;

const row = (id: number, over: Partial<ContractView> = {}): ContractView => ({
    id,
    debtor: 9,
    creditor: ME,
    guarantor: ME,
    outstanding: 100,
    original: 100,
    status: 'active',
    maturity_epoch: 30,
    created_epoch: 0,
    accepted_epoch: 0,
    owed: 'purchase',
    community_part: 100,
    creditor_part: 0,
    in_kind: 0,
    covered: true,
    uncovered: 0,
    ...over,
});

const seller = (lastTerm: number | null | undefined, owed: ContractView[] = []): Pick<MemberDetail, 'sold' | 'owed'> => ({
    owed,
    ...(lastTerm === undefined ? {} : { sold: { last_term: lastTerm, this_term: 12 } }),
});

describe('what a member sold in the last term', () => {
    it('is the figure the node served, or nothing before a term has run whole', () => {
        expect(soldLastTerm(seller(250))).toBe(250);
        expect(soldLastTerm(seller(0))).toBe(0);
        expect(soldLastTerm(seller(null))).toBeNull();
        expect(soldLastTerm(seller(undefined))).toBeNull();
        expect(soldLastTerm(null)).toBeNull();
    });
});

describe('what an inviter stands behind', () => {
    it('is the covered part of every live row naming it as guarantor', () => {
        const owed = [
            row(1, { outstanding: 100, uncovered: 0 }),
            row(2, { outstanding: 80, uncovered: 30 }),
            row(3, { guarantor: null }),
            row(4, { guarantor: 7 }),
            row(5, { status: 'expired' }),
            row(6, { status: 'settled', outstanding: 0 }),
        ];
        expect(standingBehind(ME, owed)).toBe(150);
        expect(standingBehind(ME, [])).toBe(0);
    });
});

describe('what a member stands behind for a newcomer it bought from', () => {
    // The first purchase of a newcomer the member bought from is owed to
    // somebody else, so it is not in the member's `owed`: it comes from the
    // rows the member is served, as the guarantor it is, and counts once.
    // Mutation that bites: read `owed` alone; the warning misses it.
    it('counts a row owed to another member, and a row in both lists once', () => {
        const owed = [row(1, { outstanding: 100, uncovered: 0 })];
        const served = [row(1, { outstanding: 100, uncovered: 0 }), row(9, { outstanding: 60, uncovered: 20 })];
        expect(standingBehind(ME, owed, served)).toBe(140);
        expect(guaranteeAgainstSales(seller(100, owed), ME, 10, served)).toEqual({ sold: 100, behind: 150, over: false });
        expect(guaranteeAgainstSales(seller(70, owed), ME, 10, served)).toEqual({ sold: 70, behind: 150, over: true });
    });
});

describe('a newcomer’s first purchase, against the seller’s sales', () => {
    /** The leg falls due `LEG_TERMS` terms after a default, so that is how
     *  many terms of sales the seller has to pay it from. */
    it('reads the terms a leg is written out from the kernel', () => {
        const HERE = dirname(fileURLToPath(import.meta.url));
        const src = readFileSync(join(HERE, '..', '..', '..', '..', '..', 'crates', 'kernel', 'src', 'constants.rs'), 'utf8');
        const m = src.match(/pub const LEG_TERMS: \w+ = ([0-9]+);/);
        expect(m, 'LEG_TERMS').not.toBeNull();
        expect(LEG_TERMS).toBe(Number(m![1]));
    });

    it('says what it sold, and warns once what it would stand behind is more than two terms of it', () => {
        const owed = [row(1, { outstanding: 100 })];
        expect(guaranteeAgainstSales(seller(300, owed), ME, 150)).toEqual({ sold: 300, behind: 250, over: false });
        // More than one term of sales, within two: not a warning.
        expect(guaranteeAgainstSales(seller(200, owed), ME, 150)).toEqual({ sold: 200, behind: 250, over: false });
        // Exactly two terms of sales is not over; a cent past it is.
        expect(guaranteeAgainstSales(seller(125, owed), ME, 150)).toEqual({ sold: 125, behind: 250, over: false });
        expect(guaranteeAgainstSales(seller(125, owed), ME, 150.01)).toEqual({ sold: 125, behind: 250.01, over: true });
        expect(guaranteeAgainstSales(seller(100, owed), ME, 150)).toEqual({ sold: 100, behind: 250, over: true });
    });

    it('warns a seller that sold nothing', () => {
        expect(guaranteeAgainstSales(seller(0), ME, 50)).toEqual({ sold: 0, behind: 50, over: true });
    });

    it('says nothing before a term has run whole, nor without the seller or the cover', () => {
        expect(guaranteeAgainstSales(seller(null), ME, 50)).toBeNull();
        expect(guaranteeAgainstSales(seller(undefined), ME, 50)).toBeNull();
        expect(guaranteeAgainstSales(null, ME, 50)).toBeNull();
        expect(guaranteeAgainstSales(seller(300), null, 50)).toBeNull();
        expect(guaranteeAgainstSales(seller(300), ME, null)).toBeNull();
    });
});
