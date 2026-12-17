/**
 * **The seed card names the least free lowering in the member's own figure**,
 * and the figure is the ledger's: a lowering is free as a step when
 * `(current - want) * MAX_INSTALLMENTS >= current` on the minor grid
 * (`bond::lowers_by_a_step`), so the least such step is the declaration over
 * `MAX_INSTALLMENTS`, rounded UP to the minor unit. A figure rounded down
 * would name a lowering the ledger bonds.
 *
 * The comparison is pinned by READING the Rust source, as `repay.test.ts`
 * pins the constants: a copied rule is pinned to whatever was last pasted.
 */

import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import { MAX_INSTALLMENTS, toMinor } from '../repay';
import { freeSeedStep, lowersByAStep } from '../seedStep';

const HERE = dirname(fileURLToPath(import.meta.url));
const BOND_RS = join(HERE, '..', '..', '..', '..', '..', 'crates', 'state', 'src', 'bond.rs');

describe('the least free lowering of a seed', () => {
    it('is the ledger’s comparison', () => {
        const src = readFileSync(BOND_RS, 'utf8');
        expect(src, 'lowers_by_a_step no longer reads as this mirrors it').toContain(
            'want < current && ((current - want) as u128) * (edet_kernel::constants::MAX_INSTALLMENTS as u128) >= current as u128',
        );
    });

    /**
     * The ledger's own case (`the_recovery_path_is_free`): a seed of 2500 is
     * lowered free to 2400 and bonded to 2499.99. Its step is 250000 / 128 =
     * 1953.125 minor units, so 19.54: lowering by 19.54 is free and by 19.53
     * is bonded.
     *
     * Mutation that bites: `Math.floor` or `Math.round` in place of
     * `Math.ceil`; the card names 19.53, a lowering the ledger bonds.
     */
    it('rounds up to the minor unit, so the figure named is free', () => {
        expect(freeSeedStep(2500)).toBe(19.54);
        const current = toMinor(2500);
        expect(lowersByAStep(current, toMinor(2500 - 19.54))).toBe(true);
        expect(lowersByAStep(current, toMinor(2500 - 19.53))).toBe(false);
        expect(lowersByAStep(current, toMinor(2400))).toBe(true);
        expect(lowersByAStep(current, toMinor(2499.99))).toBe(false);
    });

    it('is the whole step at a multiple, and a minor unit at the smallest seed', () => {
        expect(freeSeedStep(1280)).toBe(10);
        expect(lowersByAStep(toMinor(1280), toMinor(1270))).toBe(true);
        expect(lowersByAStep(toMinor(1280), toMinor(1270.01))).toBe(false);
        expect(freeSeedStep(0.01)).toBe(0.01);
        expect(freeSeedStep(1)).toBe(0.01);
        expect(freeSeedStep(0)).toBe(0);
    });

    it('agrees with the ledger’s test at every declaration it names', () => {
        for (const declared of [0.01, 0.5, 1.27, 1.28, 1.29, 99.99, 1000, 2500, 123_456.78]) {
            const current = toMinor(declared);
            const step = toMinor(freeSeedStep(declared));
            expect(lowersByAStep(current, current - step), `${declared}: the step named is free`).toBe(true);
            if (step > 1) {
                expect(lowersByAStep(current, current - step + 1), `${declared}: a minor unit less is bonded`).toBe(false);
            }
            expect(lowersByAStep(current, 0), `${declared}: withdrawing is a step`).toBe(true);
            expect(lowersByAStep(current, current), `${declared}: restating is no step`).toBe(false);
        }
        expect(MAX_INSTALLMENTS).toBe(128);
    });
});
