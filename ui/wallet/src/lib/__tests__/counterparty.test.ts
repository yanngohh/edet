/**
 * **Which account a request puts its signer opposite**, and whether the signer
 * pays it. Read from what a node served, so read defensively.
 *
 * Mutations that bite: `seller` follows the wrong side (the first two cases
 * swap); the guard that the signer is on exactly one side goes (the case of a
 * request that names the signer on both sides, or neither, reads a member).
 */
import { describe, expect, it } from 'vitest';

import { asKey, asMember } from '../api';
import { oppositeOf } from '../counterparty';

const sale = (seller: unknown, buyer: unknown) => ({ Sale: { seller, buyer, amount: 5, maturity_epochs: 3, arb: null } });
const ME = asMember(1);

describe('oppositeOf', () => {
    it('is the seller, to a buyer', () => {
        expect(oppositeOf(sale(asMember(2), ME), ME)).toEqual({ member: 2, seller: true });
    });

    it('is the buyer, to a seller', () => {
        expect(oppositeOf(sale(ME, asMember(3)), ME)).toEqual({ member: 3, seller: false });
    });

    it('reads a key as its holder reads it', () => {
        const mine = asKey(Array(32).fill(4));
        expect(oppositeOf(sale(asMember(2), mine), mine)).toEqual({ member: 2, seller: true });
    });

    it('names nobody for a counterparty named by key, which is its own name', () => {
        expect(oppositeOf(sale(asKey(Array(32).fill(9)), ME), ME)).toBeNull();
    });

    it('names nobody when the signer is on neither side, or on both', () => {
        expect(oppositeOf(sale(asMember(2), asMember(3)), ME)).toBeNull();
        expect(oppositeOf(sale(ME, ME), ME)).toBeNull();
    });

    it('names nobody for anything that is not a sale, or a signer that is nobody', () => {
        expect(oppositeOf({ Exit: { member: 1 } }, ME)).toBeNull();
        expect(oppositeOf(sale(asMember(2), ME), null)).toBeNull();
    });

    it('survives what a node might serve', () => {
        for (const junk of [null, undefined, 7, 'x', {}, { Sale: null }, { Sale: {} }, sale(null, ME), sale(asMember(2), null), sale({ Member: 'x' }, ME), sale({ Member: -1 }, ME)]) {
            expect(oppositeOf(junk, ME)).toBeNull();
        }
    });
});
