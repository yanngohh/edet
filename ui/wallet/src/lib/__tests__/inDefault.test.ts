/**
 * **What this device can truthfully say of another member's default**
 * (`lib/inDefault.ts`): the open default its row serves, exact or rounded as
 * served, and the day it has been unpaid since only where the rows this device
 * holds of it are the whole of it.
 *
 * Mutations that bite: date a default off the rows this device holds without
 * holding them to the amount (the partial case is dated); date a rounded one
 * (the sealed case is dated); count a row twice (the list and the book both
 * carry it, and the sum misses); drop the debtor test (another member's row
 * dates it).
 */
import { describe, expect, it } from 'vitest';

import type { ContractView } from '../api';
import { inDefaultOf, inDefaultPhrase, storedInDefault } from '../inDefault';

const DUST = 0.01;

const row = (id: number, over: Partial<ContractView> = {}): ContractView => ({
    id,
    debtor: 2,
    creditor: 1,
    outstanding: 10,
    original: 10,
    status: 'expired',
    maturity_epoch: 50,
    created_epoch: 0,
    accepted_epoch: 0,
    owed: 'creditor',
    community_part: 0,
    creditor_part: 10,
    in_kind: 10,
    covered: false,
    uncovered: 10,
    ...over,
});

describe('inDefaultOf', () => {
    it('is nothing for a member with no open default above dust', () => {
        expect(inDefaultOf(2, { open_default: 0 }, false, DUST, [])).toBeNull();
        expect(inDefaultOf(2, { open_default: DUST }, false, DUST, [])).toBeNull();
        expect(inDefaultOf(2, {}, false, DUST, [])).toBeNull();
        expect(inDefaultOf(2, null, false, DUST, [])).toBeNull();
    });

    it('dates a default by its earliest row where the rows held add up to it', () => {
        const rows = [row(1, { outstanding: 25.5, maturity_epoch: 80 }), row(2, { outstanding: 14.5, maturity_epoch: 70 })];
        expect(inDefaultOf(2, { open_default: 40 }, false, DUST, rows)).toEqual({ amount: 40, rounded: false, since: 70 });
    });

    it('says no day where the rows held are not the whole of it', () => {
        expect(inDefaultOf(2, { open_default: 40 }, false, DUST, [row(1, { outstanding: 25 })])).toEqual({ amount: 40, rounded: false, since: null });
    });

    it('says no day of a rounded default, whatever the rows held add up to', () => {
        expect(inDefaultOf(2, { open_default: 64 }, true, DUST, [row(1, { outstanding: 64 })])).toEqual({ amount: 64, rounded: true, since: null });
    });

    it('counts a row once, and only the member’s own rows in default', () => {
        const own = row(1, { outstanding: 40, maturity_epoch: 60 });
        const rows = [own, { ...own }, row(2, { debtor: 3, maturity_epoch: 10 }), row(3, { status: 'active', maturity_epoch: 20 })];
        expect(inDefaultOf(2, { open_default: 40 }, false, DUST, rows)?.since).toBe(60);
        // A row whose debtor this device is not told dates nothing.
        expect(inDefaultOf(2, { open_default: 40 }, false, DUST, [row(1, { debtor: undefined, outstanding: 40 })])?.since).toBeNull();
    });
});

describe('inDefaultPhrase', () => {
    const t = (_k: string, o?: { default?: string }) => o?.default ?? _k;
    const fmt = (n: number) => n.toFixed(2);
    const dateOf = (e: number) => `day ${e}`;

    it('says the day where it is known, and none where it is not', () => {
        expect(inDefaultPhrase('Ada', { amount: 40, rounded: false, since: 70 }, t, fmt, dateOf)).toBe('Ada is in default: 40.00 unpaid since day 70.');
        expect(inDefaultPhrase('Ada', { amount: 40, rounded: false, since: null }, t, fmt, dateOf)).toBe('Ada is in default: 40.00 unpaid.');
        expect(inDefaultPhrase('Ada', { amount: 64, rounded: true, since: null }, t, fmt, dateOf)).toBe('Ada is in default: ≈ 64.00 unpaid.');
    });
});

describe('storedInDefault', () => {
    it('reads only the shape this device writes', () => {
        expect(storedInDefault({ amount: 40, rounded: false, since: 70 })).toEqual({ amount: 40, rounded: false, since: 70 });
        expect(storedInDefault({ amount: 40, rounded: true, since: null })).not.toBeNull();
        expect(storedInDefault(undefined)).toBeNull();
        expect(storedInDefault({ amount: 40, since: 70 })).toBeNull();
        expect(storedInDefault({ amount: -1, rounded: false, since: null })).toBeNull();
        expect(storedInDefault({ amount: 40, rounded: false, since: 1.5 })).toBeNull();
    });
});
