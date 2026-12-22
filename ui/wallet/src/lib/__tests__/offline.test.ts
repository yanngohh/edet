/**
 * **Offline, and what the device last read.** Offline is the poll's own
 * verdict (`node.ts::nodeUp`), nothing else; the network's view as last read
 * is kept per chain with the time it was read, written again when a figure
 * moved or a minute passed; a purchase signed offline counts its window from
 * that read, by an estimate of the ledger's epoch that is the latest the
 * ledger can be; and a device that opens with no node answering shows the
 * view it kept.
 *
 * Mutations that bite: read `navigator.onLine` instead of `nodeUp`; keep a
 * view of another chain as this chain's; write the view on every poll; let
 * the estimate run behind the read, or forget the halts already read; leave
 * the screens empty when the app opens offline.
 */
import { beforeEach, describe, expect, it } from 'vitest';
import { get } from 'svelte/store';

import type { NetworkView } from '../api';
import { epochStartMs } from '../epoch';
import { DEFAULT_NETWORK, declaredChainId } from '../networks';
import { customChainId, networkId, networkView, nodeUp } from '../node';
import {
    LAST_READ_REWRITE_MS,
    OFFLINE_MIN_WINDOW_EPOCHS,
    estimatedEpoch,
    lastRead,
    lastReadOf,
    offline,
    offlineWindow,
    rememberRead,
    startLastRead,
} from '../offline';
import { NOT_AFTER_WINDOW_EPOCHS } from '../txdigest';

const CHAIN = declaredChainId(DEFAULT_NETWORK)!;
const DAY = 86_400;
const OFFSET = 600;

const view = (over: Partial<NetworkView> = {}): NetworkView =>
    ({
        chain_id: CHAIN,
        epoch: 20_000,
        epoch_secs: DAY,
        epoch_offset_secs: OFFSET,
        pauses: [],
        dust: 0.01,
        min_maturity_epochs: 7,
        cover_horizon_epochs: 365,
        v_base: 1000,
        ...over,
    }) as NetworkView;

/** Noon of the calendar day `day`, in milliseconds. */
const noonOf = (day: number) => (day * DAY + OFFSET + DAY / 2) * 1000;

beforeEach(() => {
    window.localStorage.clear();
    networkId.set(DEFAULT_NETWORK);
    customChainId.set('');
    networkView.set(null);
    nodeUp.set(true);
    lastRead.set(null);
});

describe('offline', () => {
    it('is the poll’s verdict that no node answers, and nothing else', () => {
        expect(get(offline)).toBe(false);
        nodeUp.set(false);
        expect(get(offline)).toBe(true);
        nodeUp.set(true);
        expect(get(offline)).toBe(false);
    });
});

describe('the ledger’s epoch, estimated', () => {
    it('is the calendar day the clock is on, for a chain that never halted', () => {
        expect(estimatedEpoch(view(), noonOf(20_012))).toBe(20_012);
    });

    it('takes off the days the chain did not run, as last read', () => {
        const v = view({ pauses: [{ from_epoch: 19_990, days: 3 }] });
        // Epoch 20,000 began on calendar day 20,003; nine days on, epoch 20,009.
        expect(estimatedEpoch(v, noonOf(20_012))).toBe(20_009);
        expect(epochStartMs(20_009, DAY, OFFSET, v.pauses)).toBeLessThanOrEqual(noonOf(20_012));
    });

    it('never runs behind the epoch read, whatever the clock says', () => {
        expect(estimatedEpoch(view(), noonOf(19_000))).toBe(20_000);
    });
});

describe('the window of a purchase signed offline', () => {
    it('reaches the longest window past the epoch read, and counts its days by the clock', () => {
        const w = offlineWindow(view(), noonOf(20_010));
        expect(w.notAfterEpoch).toBe(20_000 + NOT_AFTER_WINDOW_EPOCHS);
        expect(w.daysLeft).toBe(NOT_AFTER_WINDOW_EPOCHS - 10);
    });

    it('has fewer than the days it needs once the read is old', () => {
        const old = NOT_AFTER_WINDOW_EPOCHS - OFFLINE_MIN_WINDOW_EPOCHS + 1;
        expect(offlineWindow(view(), noonOf(20_000 + old)).daysLeft).toBeLessThan(OFFLINE_MIN_WINDOW_EPOCHS);
        expect(offlineWindow(view(), noonOf(20_000 + old - 1)).daysLeft).toBe(OFFLINE_MIN_WINDOW_EPOCHS);
    });
});

describe('the last read', () => {
    it('is kept per chain, with the time it was read', () => {
        expect(lastReadOf(CHAIN)).toBeNull();
        expect(rememberRead(view(), CHAIN, 1_000)).toBe(true);
        expect(lastReadOf(CHAIN)).toEqual({ chain: CHAIN, view: view(), at: 1_000 });
        expect(get(lastRead)?.at).toBe(1_000);
        expect(lastReadOf('edet-other')).toBeNull();
    });

    it('keeps nothing of a view of another chain', () => {
        expect(rememberRead(view({ chain_id: 'edet-other' }), CHAIN, 1_000)).toBe(false);
        expect(lastReadOf(CHAIN)).toBeNull();
        expect(lastReadOf('edet-other')).toBeNull();
    });

    it('is written again when a figure moves or a minute has passed, and not on every poll', () => {
        rememberRead(view(), CHAIN, 1_000);
        expect(rememberRead(view(), CHAIN, 2_000)).toBe(false);
        expect(lastReadOf(CHAIN)?.at).toBe(1_000);
        // In memory it is the latest read all the same.
        expect(get(lastRead)?.at).toBe(2_000);
        expect(rememberRead(view({ epoch: 20_001 }), CHAIN, 3_000)).toBe(true);
        expect(lastReadOf(CHAIN)?.view.epoch).toBe(20_001);
        expect(rememberRead(view({ epoch: 20_001 }), CHAIN, 3_000 + LAST_READ_REWRITE_MS)).toBe(true);
        expect(lastReadOf(CHAIN)?.at).toBe(3_000 + LAST_READ_REWRITE_MS);
    });

    it('stored malformed is no read at all', () => {
        window.localStorage.setItem('edet.lastRead', JSON.stringify({ [CHAIN]: { chain: CHAIN, at: 'today', view: view() } }));
        expect(lastReadOf(CHAIN)).toBeNull();
        window.localStorage.setItem('edet.lastRead', '[1,2]');
        expect(lastReadOf(CHAIN)).toBeNull();
    });

    it('is shown while offline in place of a view the poll never answered, and replaced by its next answer', () => {
        rememberRead(view({ epoch: 20_005 }), CHAIN, 1_000);
        const stop = startLastRead();
        try {
            expect(get(lastRead)?.view.epoch).toBe(20_005);
            expect(get(networkView)).toBeNull();
            nodeUp.set(false);
            expect(get(networkView)?.epoch).toBe(20_005);
            // The view put back from the device is not a fresh read.
            expect(lastReadOf(CHAIN)?.at).toBe(1_000);
            nodeUp.set(true);
            networkView.set(view({ epoch: 20_006 }));
            expect(lastReadOf(CHAIN)?.view.epoch).toBe(20_006);
        } finally {
            stop();
        }
    });

    it('is not put in place of a view the poll answered', () => {
        rememberRead(view({ epoch: 20_005 }), CHAIN, 1_000);
        const stop = startLastRead();
        try {
            networkView.set(view({ epoch: 20_007 }));
            nodeUp.set(false);
            expect(get(networkView)?.epoch).toBe(20_007);
        } finally {
            stop();
        }
    });
});
