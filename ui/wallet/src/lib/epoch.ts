/**
 * The ledger's clock, as a date.
 *
 * **An epoch is a day the chain ran.** The ledger's epoch counts the days on
 * which the chain committed a block: a calendar day with none (a halt) is not
 * a ledger day, so nothing dated in epochs moves while the chain is down
 * (`State::begin_block`). Calendar day N begins at `N × EPOCH_SECS` UTC plus
 * `EPOCH_OFFSET_SECS` (`kernel::constants::epoch_at`; ten minutes, at least
 * the skew a voter accepts in a proposer's clock, so no proposer running fast
 * ends a day before midnight), and ledger epoch N is calendar day N plus the
 * days the chain did not run before it, which `/network` serves as `pauses`
 * (`State::calendar_epoch`). On a chain that never halted the two are one and
 * the conversion is exact; after a halt every date past it falls as many days
 * later as the chain did not run, and an epoch not reached yet is dated as if
 * the chain halts no more, since nobody knows whether it will.
 * That is what makes this worth doing — "due at epoch 20734" is a number
 * nobody can place, and it names one specific day.
 *
 * **The length comes from the node, not from a constant here.** It is served
 * on `/network` as `epoch_secs` (and the offset as `epoch_offset_secs`), so a re-denomination of the clock cannot
 * leave the client quietly dating everything against the old one. The fallback
 * below is only for the window before the first poll has answered, and it
 * mirrors the kernel the way `risk.ts`'s do.
 *
 * Only epochs that NAME a day become dates. A maturity of "30 epochs" is a
 * duration the member types and the ledger reads back in the same unit — days
 * the chain runs — and turning that into a date at one end of the form and
 * not the other would be worse than leaving it alone.
 */

import { derived } from 'svelte/store';

import { formatDate } from '../common/functions';
import { networkView } from './node';
import type { NetworkView } from './api';

/** `kernel::constants::EPOCH_SECS`, and only until `/network` has answered. */
export const EPOCH_SECS_FALLBACK = 86_400;

export function epochSecs(net: { epoch_secs?: number } | null | undefined): number {
    const v = net?.epoch_secs;
    return typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : EPOCH_SECS_FALLBACK;
}

/** `kernel::constants::EPOCH_OFFSET_SECS`, and only until `/network` has answered. */
export const EPOCH_OFFSET_SECS_FALLBACK = 600;

export function epochOffsetSecs(net: NetworkView | null): number {
    const v = net?.epoch_offset_secs;
    return typeof v === 'number' && Number.isFinite(v) && v >= 0 ? v : EPOCH_OFFSET_SECS_FALLBACK;
}

/** A day, the unit a member counts a duration in. */
export const DAY_SECS = 86_400;

/**
 * **Is an epoch a day?** Then a count of epochs IS a count of days, and a
 * form may name it in the word the member uses without converting anything —
 * the number typed is still the number the ledger reads back. Read off the
 * served `epoch_secs`, and the kernel's figure only until it has answered.
 */
export function epochIsDay(net: { epoch_secs?: number } | null | undefined): boolean {
    return epochSecs(net) === DAY_SECS;
}

/**
 * A duration of `epochs`, in whole days, for a sentence that states one — a
 * half-life, a window. Null for a duration that is not a finite count.
 */
export function epochsAsDays(
    epochs: number | null | undefined,
    net: { epoch_secs?: number } | null | undefined,
): number | null {
    if (typeof epochs !== 'number' || !Number.isFinite(epochs) || epochs < 0) return null;
    return Math.round((epochs * epochSecs(net)) / DAY_SECS);
}

/**
 * **A founding member has no joining day.** The ledger starts at epoch 0 and
 * genesis seats its members there, before the first block climbs the clock
 * to today (`State::new_account` writes the epoch it is at), so a joined
 * epoch of 0 is the founding and never a date: read as one it was
 * 1970-01-01 on every founder's wallet.
 */
export function joinedAtGenesis(joinedEpoch: number | null | undefined): boolean {
    return joinedEpoch === 0;
}

/**
 * One halt as `/network` serves it (`State::pauses`): the first ledger epoch
 * after it, and the days the chain did not run IN ALL from genesis to that
 * epoch, this halt's and every earlier one's.
 */
export interface Pause {
    from_epoch: number;
    days: number;
}

function isPause(p: unknown): p is Pause {
    const q = p as Pause | null;
    return (
        !!q &&
        typeof q.from_epoch === 'number' &&
        Number.isFinite(q.from_epoch) &&
        typeof q.days === 'number' &&
        Number.isFinite(q.days) &&
        q.days > 0
    );
}

/**
 * **The days the chain did not run before ledger epoch `epoch`**: the total
 * of the last halt at or before it, or none. An epoch past every halt reads
 * the total so far.
 */
export function pausedBefore(epoch: number, pauses: readonly Pause[] | null | undefined): number {
    let at = -1;
    let days = 0;
    for (const p of Array.isArray(pauses) ? pauses : []) {
        if (isPause(p) && p.from_epoch <= epoch && p.from_epoch > at) {
            at = p.from_epoch;
            days = p.days;
        }
    }
    return days;
}

/** **The calendar day ledger epoch `epoch` falls on** (`State::calendar_epoch`). */
export function calendarEpoch(epoch: number, pauses: readonly Pause[] | null | undefined): number {
    return epoch + pausedBefore(epoch, pauses);
}

/**
 * **The last halt**: the ledger epoch the chain resumed at, and the days that
 * halt alone lasted (its total less the one before it). Null on a chain that
 * never halted.
 */
export function lastPause(pauses: readonly Pause[] | null | undefined): Pause | null {
    const all = (Array.isArray(pauses) ? pauses : []).filter(isPause).sort((a, b) => a.from_epoch - b.from_epoch);
    const last = all[all.length - 1];
    if (!last) return null;
    const before = all.length > 1 ? all[all.length - 2].days : 0;
    return { from_epoch: last.from_epoch, days: Math.max(0, last.days - before) };
}

/** The millisecond at which ledger epoch `epoch` begins: the start of the day it falls on. */
export function epochStartMs(
    epoch: number,
    secs: number,
    offset = EPOCH_OFFSET_SECS_FALLBACK,
    pauses: readonly Pause[] | null | undefined = null,
): number {
    return (calendarEpoch(epoch, pauses) * secs + offset) * 1000;
}

/**
 * The day a ledger epoch is, formatted to the member's own date preference,
 * through the halts `/network` serves.
 *
 * A number that cannot be read as an epoch comes back as itself: a summary
 * that silently rendered an unparseable maturity as a plausible date would be
 * describing a different obligation than the one on screen.
 */
export function formatEpoch(epoch: number, net: NetworkView | null): string {
    if (typeof epoch !== 'number' || !Number.isFinite(epoch) || epoch < 0) return String(epoch);
    return formatDate(epochStartMs(epoch, epochSecs(net), epochOffsetSecs(net), net?.pauses));
}

/** A CALENDAR day (`State::calendar_epoch`, as a corridor send is dated) as the date it is. */
export function formatCalendarDay(day: number, net: NetworkView | null): string {
    if (typeof day !== 'number' || !Number.isFinite(day) || day < 0) return String(day);
    return formatDate((day * epochSecs(net) + epochOffsetSecs(net)) * 1000);
}

/** Reactive: `$calendarDate(20734)` → the date that calendar day begins. */
export const calendarDate = derived(networkView, ($net) => (day: number): string => formatCalendarDay(day, $net));

/** Reactive: `$epochDate(20734)` → the date that epoch begins. */
export const epochDate = derived(networkView, ($net) => (epoch: number): string => formatEpoch(epoch, $net));
