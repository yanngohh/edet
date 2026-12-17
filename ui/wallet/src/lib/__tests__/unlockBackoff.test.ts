/**
 * **A wrong passphrase costs time, and the cost survives a restart.** Each
 * wrong entry doubles the wait before the next is tried, from one second to
 * five minutes; inside the wait nothing is checked; the count lives in
 * storage, so a killed app owes the same wait; a right entry clears it.
 *
 * Mutations that bite: check the passphrase before reading the wait (the
 * second case sees `open` called inside it); keep the count in memory (the
 * restart case starts at zero); read a clock set back as time served.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';

import {
    attemptUnlock,
    backoffAfter,
    clearUnlockFailures,
    readFailures,
    UNLOCK_BACKOFF_FIRST_MS,
    UNLOCK_BACKOFF_MAX_MS,
    unlockWaitMs,
} from '../unlockBackoff';

beforeEach(() => {
    window.localStorage.clear();
});

describe('the wait', () => {
    it('doubles from one second and stops at five minutes', () => {
        expect(backoffAfter(0)).toBe(0);
        expect(backoffAfter(1)).toBe(UNLOCK_BACKOFF_FIRST_MS);
        expect(backoffAfter(2)).toBe(2_000);
        expect(backoffAfter(9)).toBe(256_000);
        expect(backoffAfter(10)).toBe(UNLOCK_BACKOFF_MAX_MS);
        expect(backoffAfter(1_000)).toBe(UNLOCK_BACKOFF_MAX_MS);
    });
});

describe('an attempt', () => {
    it('opens with the right passphrase and owes nothing after', async () => {
        const open = vi.fn(async (p: string) => p === 'right one');
        expect(await attemptUnlock('right one', open, () => 1_000)).toEqual({ ok: true });
        expect(unlockWaitMs(1_000)).toBe(0);
    });

    it('checks nothing inside the wait a wrong one earned', async () => {
        const open = vi.fn(async () => false);
        expect(await attemptUnlock('guess 1', open, () => 10_000)).toEqual({ ok: false, tried: true, waitMs: 1_000 });
        expect(await attemptUnlock('guess 2', open, () => 10_500)).toEqual({ ok: false, tried: false, waitMs: 500 });
        expect(open).toHaveBeenCalledTimes(1);
        expect(await attemptUnlock('guess 3', open, () => 11_000)).toEqual({ ok: false, tried: true, waitMs: 2_000 });
        expect(open).toHaveBeenCalledTimes(2);
    });

    it('owes the same wait after a restart, since the count is in storage', async () => {
        await attemptUnlock('guess', async () => false, () => 0);
        await attemptUnlock('guess', async () => false, () => 1_000);
        await attemptUnlock('guess', async () => false, () => 3_000);
        // A fresh page reads what the last one left.
        expect(readFailures()).toEqual({ count: 3, at: 3_000 });
        expect(unlockWaitMs(3_000)).toBe(4_000);
    });

    it('does not count a clock set back as time served', async () => {
        await attemptUnlock('guess', async () => false, () => 50_000);
        expect(unlockWaitMs(10_000)).toBe(1_000);
    });

    it('starts again at the right passphrase', async () => {
        for (let t = 0; t < 4; t++) await attemptUnlock('guess', async () => false, () => t * 100_000);
        expect(await attemptUnlock('right', async () => true, () => 1_000_000)).toEqual({ ok: true });
        expect(readFailures().count).toBe(0);
        clearUnlockFailures();
        expect(unlockWaitMs(1_000_000)).toBe(0);
    });
});
