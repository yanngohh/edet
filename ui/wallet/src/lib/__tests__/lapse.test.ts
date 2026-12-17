/**
 * **A negative debt keeps its value.** Nothing is taken from a part day by
 * day, whatever its stamp, unless a seed member's leg left unpaid is lent from
 * it — after the reserve and the seed members' balances, the parts past their
 * stamp ahead of any balance in proportion — or its holder lists
 * beneficiaries, whose listing runs each part down to nothing by its stamp.
 * The wallet lists the parts earliest stamp first, and dates a part only for
 * a member whose listing runs it down: without one, a date would say a part
 * ends that never does. The window a listing takes is said off the one
 * `/network` serves (`fade_epochs`); the wallet keeps no factor of its own to
 * drift from the ledger's.
 */
import { describe, expect, it } from 'vitest';

import { fadeDays, hasPartPastStamp, listsBeneficiaries, owedBack, partRows, partsOldestFirst, runsDownBy } from '../lapse';
import type { BalancePartView } from '../api';

/** A part stamped `stamp`, as the node serves it. */
const part = (stamp: number, amount = 10): BalancePartView => ({ amount, gone_epoch: stamp });

describe('the window a listing runs a part created now down over', () => {
    it('is the served window, in days off the served epoch length', () => {
        expect(fadeDays(60, { epoch_secs: 86_400 })).toBe(60);
        // A half-day epoch: sixty epochs are thirty days.
        expect(fadeDays(60, { epoch_secs: 43_200 })).toBe(30);
        // A window a vote set to one term.
        expect(fadeDays(30, { epoch_secs: 86_400 })).toBe(30);
        // The kernel's day until `/network` has answered.
        expect(fadeDays(60, null)).toBe(60);
    });

    it('is not said where the window is not served', () => {
        expect(fadeDays(undefined, { epoch_secs: 86_400 })).toBeNull();
        expect(fadeDays(null, { epoch_secs: 86_400 })).toBeNull();
        expect(fadeDays(Number.NaN, { epoch_secs: 86_400 })).toBeNull();
    });
});

describe('the parts My Wallet lists', () => {
    it('come earliest stamp first, the order a listing runs them down in', () => {
        expect(partsOldestFirst([part(150), part(140), part(145)]).map((p) => p.gone_epoch)).toEqual([140, 145, 150]);
    });

    it('leave out a part with nothing left, and say nothing of a balance not served', () => {
        expect(partsOldestFirst([part(140, 0), part(145)]).map((p) => p.gone_epoch)).toEqual([145]);
        expect(partsOldestFirst([])).toEqual([]);
        expect(partsOldestFirst(undefined)).toEqual([]);
        expect(partsOldestFirst(null)).toEqual([]);
    });

    it('never reorder what the node served', () => {
        const served = [part(150), part(140)];
        partsOldestFirst(served);
        expect(served.map((p) => p.gone_epoch)).toEqual([150, 140]);
    });
});

describe('a date beside a part', () => {
    it('is named for nobody who lists no beneficiary, however near or past the stamp', () => {
        // A part past its stamp keeps its whole value without a listing, so no
        // row may say it ends.
        const rows = partRows([part(150), part(90), part(121)], false, 120);
        expect(rows.map((r) => r.part.gone_epoch)).toEqual([90, 121, 150]);
        expect(rows.every((r) => r.runsDownBy === null)).toBe(true);
    });

    it('is named for nobody whose listing is not served', () => {
        expect(partRows([part(150), part(140)], null, 120).map((r) => r.runsDownBy)).toEqual([null, null]);
    });

    it('is the stamp for a member whose listing runs the part down', () => {
        expect(partRows([part(150), part(140)], true, 120).map((r) => r.runsDownBy)).toEqual([140, 150]);
    });

    it('is the next boundary for a part already past its stamp, which that boundary offers whole', () => {
        expect(runsDownBy(part(90), 120)).toBe(121);
        expect(runsDownBy(part(120), 120)).toBe(121);
        expect(runsDownBy(part(121), 120)).toBe(121);
        // The stamp until `/network` has served the epoch.
        expect(runsDownBy(part(90), undefined)).toBe(90);
        expect(runsDownBy(part(90), null)).toBe(90);
    });
});

describe('a listing', () => {
    it('is one naming at least one beneficiary', () => {
        expect(listsBeneficiaries({ beneficiaries: [{ member: 4, share: 0.5 }] })).toBe(true);
        expect(listsBeneficiaries({ beneficiaries: [] })).toBe(false);
    });

    it('is not known where it is not served, never read as none', () => {
        // "Keeps its value" beside a listing nobody served could be false.
        expect(listsBeneficiaries({})).toBeNull();
        expect(listsBeneficiaries(null)).toBeNull();
        expect(listsBeneficiaries(undefined)).toBeNull();
    });
});

describe('what the levy owes back', () => {
    it('is shown only above zero', () => {
        expect(owedBack({ levied: 12.5 })).toBe(12.5);
        expect(owedBack({ levied: 0 })).toBeNull();
        expect(owedBack({ levied: -1 })).toBeNull();
    });

    it('is not shown where it is not served', () => {
        expect(owedBack({ levied: null })).toBeNull();
        expect(owedBack({})).toBeNull();
        expect(owedBack({ levied: Number.NaN })).toBeNull();
        expect(owedBack(null)).toBeNull();
        expect(owedBack(undefined)).toBeNull();
    });
});

/**
 * **A balance that has stood its window is said once** (`hasPartPastStamp`):
 * any part holding something whose stamp is at or before the epoch the wallet
 * knows. Mutation that bites: compare with `<` rather than `<=` (a part
 * stamped today reads young); count an emptied part.
 */
describe('a part past its stamp', () => {
    it('is any part with something in it stamped at or before the epoch', () => {
        expect(hasPartPastStamp([part(100), part(300)], 200)).toBe(true);
        expect(hasPartPastStamp([part(200)], 200)).toBe(true);
        expect(hasPartPastStamp([part(201), part(300)], 200)).toBe(false);
    });

    it('is not an emptied part, nor an unknown epoch or unserved parts', () => {
        expect(hasPartPastStamp([part(100, 0)], 200)).toBe(false);
        expect(hasPartPastStamp([part(100)], null)).toBe(false);
        expect(hasPartPastStamp([part(100)], undefined)).toBe(false);
        expect(hasPartPastStamp(undefined, 200)).toBe(false);
        expect(hasPartPastStamp([], 200)).toBe(false);
    });
});
