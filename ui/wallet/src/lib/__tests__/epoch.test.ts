/**
 * An epoch, as the day it is.
 *
 * The conversion is exact — calendar day N is `kernel::constants::epoch_at`,
 * beginning at `N × EPOCH_SECS` UTC plus `EPOCH_OFFSET_SECS`, and a ledger
 * epoch is that day plus the days the chain did not run before it, served on
 * `/network` as `pauses` — which is the whole reason the client may show a
 * date at all rather than an estimate. What can go wrong is the LENGTH:
 * hardcode it and a client goes on dating every maturity against a clock the
 * chain no longer runs, silently and plausibly. So the node's own
 * `epoch_secs` is what the conversion uses, and the constant here is only for
 * the window before the first poll has answered. And the HALTS: read without
 * them, every date past a halt is shown as many days early as the chain did
 * not run.
 */
import { describe, expect, it } from 'vitest';

import {
    EPOCH_OFFSET_SECS_FALLBACK,
    EPOCH_SECS_FALLBACK,
    calendarEpoch,
    epochIsDay,
    epochOffsetSecs,
    epochsAsDays,
    epochSecs,
    epochStartMs,
    formatEpoch,
    joinedAtGenesis,
    lastPause,
    pausedBefore,
} from '../epoch';
import type { NetworkView } from '../api';

const net = (over: Partial<NetworkView> = {}): NetworkView => ({ epoch_secs: 86_400, ...over }) as NetworkView;

describe('the epoch clock', () => {
    it('is the kernel constant, and one day', () => {
        expect(EPOCH_SECS_FALLBACK).toBe(86_400);
    });

    /**
     * **The length is the node's answer, not a constant in the client.** A
     * chain whose epoch is an hour must date against an hour: reading the
     * fallback instead would put every maturity 24× too far out, with nothing
     * on screen to say so.
     */
    it('reads its length from the node', () => {
        expect(epochSecs(net({ epoch_secs: 3_600 }))).toBe(3_600);
        expect(epochStartMs(2, 3_600, 600)).toBe((2 * 3_600 + 600) * 1000);
    });

    /**
     * **An epoch begins `EPOCH_OFFSET_SECS` after its day**, at least the proposer skew, so no proposer
     * running fast can end a day before midnight. The offset is the node's
     * answer like the length, and zero is a legal one.
     */
    it('reads its offset from the node', () => {
        expect(EPOCH_OFFSET_SECS_FALLBACK).toBe(600);
        expect(epochOffsetSecs(net({ epoch_offset_secs: 0 }))).toBe(0);
        expect(epochOffsetSecs(net({ epoch_offset_secs: 900 }))).toBe(900);
        expect(epochOffsetSecs(null)).toBe(EPOCH_OFFSET_SECS_FALLBACK);
        expect(epochOffsetSecs(net({ epoch_offset_secs: -1 }))).toBe(EPOCH_OFFSET_SECS_FALLBACK);
    });

    it('falls back only where the node has not answered, or answered nonsense', () => {
        expect(epochSecs(null)).toBe(EPOCH_SECS_FALLBACK);
        expect(epochSecs(net({ epoch_secs: 0 }))).toBe(EPOCH_SECS_FALLBACK);
        expect(epochSecs(net({ epoch_secs: -1 }))).toBe(EPOCH_SECS_FALLBACK);
        expect(epochSecs(net({ epoch_secs: NaN }))).toBe(EPOCH_SECS_FALLBACK);
        expect(epochSecs(net({ epoch_secs: 'day' as unknown as number }))).toBe(EPOCH_SECS_FALLBACK);
    });

    /**
     * On a chain that never halted an epoch is days since the Unix epoch, so
     * the day it names is arithmetic and not a guess. Asserted against the
     * same arithmetic in UTC rather than a written-out date, because the
     * formatter renders in the member's own timezone and format preference.
     */
    it('names the day the epoch begins', () => {
        const epoch = 20_704;
        const iso = new Date((epoch * 86_400 + 600) * 1000).toISOString().slice(0, 10);
        const [y, m, d] = iso.split('-');
        const shown = formatEpoch(epoch, net());
        for (const part of [y, m, d]) expect(shown).toContain(part);
    });

    /**
     * A number that is not an epoch comes back as itself. Rendering it as a
     * plausible date would have the summary describing a different obligation
     * than the one on screen — the failure a fallback date cannot be seen to
     * have made.
     */
    it('does not invent a date for what is not an epoch', () => {
        expect(formatEpoch(NaN, net())).toBe('NaN');
        expect(formatEpoch(-1, net())).toBe('-1');
        expect(formatEpoch(Infinity, net())).toBe('Infinity');
    });
});

/**
 * **A ledger epoch is a day the chain ran.** A day with no block is not a
 * ledger day (`State::pauses`), so ledger epoch `e` falls on calendar day `e`
 * plus the days the chain did not run before it: `/network` serves each halt
 * as the first epoch after it and the days paused IN ALL by then. Two halts,
 * of three days and then seven: an epoch before both is its own day, the
 * epoch a halt resumed at is the day it resumed on, one between is three days
 * on, one after both ten, and one not reached yet is projected with every
 * halt so far.
 */
describe('a chain that halted', () => {
    const pauses = [
        { from_epoch: 20_706, days: 3 },
        { from_epoch: 20_711, days: 10 },
    ];

    it('dates each epoch on the day it fell', () => {
        expect(calendarEpoch(20_700, pauses)).toBe(20_700);
        expect(calendarEpoch(20_705, pauses)).toBe(20_705);
        expect(calendarEpoch(20_706, pauses)).toBe(20_709);
        expect(calendarEpoch(20_710, pauses)).toBe(20_713);
        expect(calendarEpoch(20_711, pauses)).toBe(20_721);
        expect(calendarEpoch(20_800, pauses)).toBe(20_810);
        expect(pausedBefore(20_706, [...pauses].reverse())).toBe(3);
    });

    it('is a chain that never halted where nothing is served', () => {
        expect(calendarEpoch(20_710, [])).toBe(20_710);
        expect(calendarEpoch(20_710, null)).toBe(20_710);
        expect(calendarEpoch(20_710, undefined)).toBe(20_710);
        expect(calendarEpoch(20_710, [{ from_epoch: 1, days: NaN }] as never)).toBe(20_710);
    });

    it('formats the day a halt moved the date to', () => {
        const day = (n: number) => new Date((n * 86_400 + 600) * 1000).toISOString().slice(0, 10).split('-');
        const shown = formatEpoch(20_711, net({ pauses }));
        for (const part of day(20_721)) expect(shown).toContain(part);
        expect(epochStartMs(20_711, 86_400, 600, pauses)).toBe((20_721 * 86_400 + 600) * 1000);
        expect(epochStartMs(20_711, 86_400, 600)).toBe((20_711 * 86_400 + 600) * 1000);
    });

    it('names the last halt by the days it alone lasted', () => {
        expect(lastPause(pauses)).toEqual({ from_epoch: 20_711, days: 7 });
        expect(lastPause([{ from_epoch: 20_706, days: 3 }])).toEqual({ from_epoch: 20_706, days: 3 });
        expect(lastPause([])).toBeNull();
        expect(lastPause(undefined)).toBeNull();
    });
});

/**
 * **A count of epochs is a count of days only where an epoch IS a day**, and
 * the served length says whether it is: a form that labelled epochs "days" on
 * a chain whose epoch is an hour would promise a term 24 times too long.
 */
describe('epochs as days', () => {
    it('names epochs days only when an epoch is one', () => {
        expect(epochIsDay(net())).toBe(true);
        expect(epochIsDay(net({ epoch_secs: 3_600 }))).toBe(false);
    });

    it('states a duration in whole days off the served length', () => {
        // The genesis half-life: about 138 epochs of a day each.
        expect(epochsAsDays(138.28, net())).toBe(138);
        expect(epochsAsDays(48, net({ epoch_secs: 3_600 }))).toBe(2);
        // A ratio that never halves is served as null, and says nothing.
        expect(epochsAsDays(null, net())).toBeNull();
        expect(epochsAsDays(Number.POSITIVE_INFINITY, net())).toBeNull();
    });
});

describe('a founding member', () => {
    it('is one seated at epoch 0, which is the genesis and never a date', () => {
        expect(joinedAtGenesis(0)).toBe(true);
        expect(joinedAtGenesis(20730)).toBe(false);
        expect(joinedAtGenesis(null)).toBe(false);
        expect(joinedAtGenesis(undefined)).toBe(false);
    });
});
