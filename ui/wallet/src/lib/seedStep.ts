/**
 * **Which lowering of a seed is free** (`bond::bond_multiple`'s `DeclareSeed`
 * arm). A lowering is the seed member accepting less liability, so it is
 * never priced out; but a lowering of one minor unit is a durable write like
 * any other, so only a STEP is free: a lowering by at least a
 * `MAX_INSTALLMENTS`th of the current declaration (`bond::lowers_by_a_step`),
 * or one onto the committed floor, where no larger one is left to make. A
 * smaller step is bonded. Withdrawing is a step of the whole declaration.
 *
 * The ledger compares on the minor grid, `(current - want) * MAX_INSTALLMENTS
 * >= current`, so the least free step is `current / MAX_INSTALLMENTS` rounded
 * UP to the minor unit: the installment floor's shape, read with the same
 * constant and conversion (`repay.ts`), which are pinned to the Rust source.
 * Pure: the declaration is the caller's.
 */

import { MAX_INSTALLMENTS, MINOR, toMinor } from './repay';

/** `bond::lowers_by_a_step`, on minor units: `want` lowers `current` by at
 *  least a `MAX_INSTALLMENTS`th of it. */
export function lowersByAStep(currentMinor: number, wantMinor: number): boolean {
    return wantMinor < currentMinor && (currentMinor - wantMinor) * MAX_INSTALLMENTS >= currentMinor;
}

/** The least lowering of `declared` that is free as a step, in major units,
 *  rounded UP to the minor grid. Zero for no declaration. */
export function freeSeedStep(declared: number): number {
    return Math.ceil(toMinor(declared) / MAX_INSTALLMENTS) / MINOR;
}
