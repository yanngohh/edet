/**
 * **A wrong passphrase costs time, and the cost survives a restart.**
 *
 * The unlock screen is the one place a passphrase is guessed ONLINE: by
 * whoever holds the phone unlocked with the app shut behind a passphrase.
 * Without a pause the guesses run as fast as scrypt does. So each wrong entry
 * doubles the wait before the next is tried — one second after the first,
 * capped at `UNLOCK_BACKOFF_MAX_MS` — and the count is kept in storage, so
 * killing the app does not reset it. A right entry clears it.
 *
 * What it does not reach: a copy of the app's storage together with the
 * device key, against which a guess runs offline at scrypt's pace
 * (`common/vault.ts`); a hand that rewrites
 * this record; and a device clock set forward, since the wait is read against
 * it (one set back is still owed the whole wait). Against those the
 * passphrase's length is the defence (`passphrase.ts::PASSPHRASE_MIN`); this
 * bounds the hand at the screen.
 */
import { lsGet, lsRemove, lsSet } from '../common/safeStorage';

/** The wait after the first wrong entry. */
export const UNLOCK_BACKOFF_FIRST_MS = 1_000;
/** The longest wait, reached at the tenth wrong entry in a row. */
export const UNLOCK_BACKOFF_MAX_MS = 5 * 60_000;

const KEY = 'edet-unlock-failures';

export interface UnlockFailures {
    /** Wrong entries since the last right one. */
    count: number;
    /** When the last of them was made, in milliseconds. */
    at: number;
}

/** The wait `count` wrong entries in a row impose before the next try. */
export function backoffAfter(count: number): number {
    if (count <= 0) return 0;
    return Math.min(UNLOCK_BACKOFF_MAX_MS, UNLOCK_BACKOFF_FIRST_MS * 2 ** Math.min(count - 1, 20));
}

/** What storage holds; a record that does not read is no failures. */
export function readFailures(): UnlockFailures {
    try {
        const v = JSON.parse(lsGet(KEY) ?? 'null');
        if (v && Number.isInteger(v.count) && v.count > 0 && Number.isFinite(v.at)) return { count: v.count, at: v.at };
    } catch {
        // fall through
    }
    return { count: 0, at: 0 };
}

/**
 * How long until the next entry may be tried, in milliseconds; 0 when it may
 * now. A clock set back does not shorten it: the whole wait is still owed.
 */
export function unlockWaitMs(now = Date.now()): number {
    const f = readFailures();
    const wait = backoffAfter(f.count);
    if (wait === 0) return 0;
    const elapsed = now - f.at;
    if (elapsed < 0) return wait;
    return Math.max(0, wait - elapsed);
}

/** Count one wrong entry, made at `now`. */
export function noteUnlockFailure(now = Date.now()): UnlockFailures {
    const next = { count: readFailures().count + 1, at: now };
    lsSet(KEY, JSON.stringify(next));
    return next;
}

/** A right entry: the count starts again. */
export function clearUnlockFailures(): void {
    lsRemove(KEY);
}

export type UnlockAttempt =
    /** It opened. */
    | { ok: true }
    /** Wrong, or not tried because the wait was not over: `waitMs` until the
     *  next may be. `tried` says whether the passphrase was checked at all. */
    | { ok: false; tried: boolean; waitMs: number };

/**
 * **One entry, under the wait.** Inside it nothing is checked — no scrypt is
 * spent and nothing is learnt — and the caller is told how long is left.
 * `open` is the vault's own check (`common/vault.ts::unlock`).
 */
export async function attemptUnlock(
    passphrase: string,
    open: (passphrase: string) => Promise<boolean>,
    now: () => number = Date.now,
): Promise<UnlockAttempt> {
    const waiting = unlockWaitMs(now());
    if (waiting > 0) return { ok: false, tried: false, waitMs: waiting };
    if (await open(passphrase)) {
        clearUnlockFailures();
        return { ok: true };
    }
    const f = noteUnlockFailure(now());
    return { ok: false, tried: true, waitMs: backoffAfter(f.count) };
}
