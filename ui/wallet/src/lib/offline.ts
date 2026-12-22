/**
 * **Offline, defined once.**
 *
 * This device is offline when no node it reads from is answering: twice
 * running, the poll found no declared node of the network that answered
 * (`node.ts::nodeUp`), and one answer brings it back. It is read off the reads
 * themselves, never off `navigator.onLine` alone — a phone on a captive
 * portal or a network with no route to the node says it is online and reads
 * nothing — and a single slow answer is not offline: the first failure only
 * counts, the second decides. Every screen that behaves differently offline
 * reads `offline` here and nothing else.
 *
 * The poll reads the node first in the network's list that this device has
 * not set aside (`node.ts::activeBase`). When that node does not answer, the
 * network's other declared nodes are asked at once and reads move to the
 * first that answers, in the same poll (`node.ts::refreshNow`); only when
 * none answers does the poll count a failure. Never a node a node named, and a
 * network of one node is offline whenever that node does not answer.
 *
 * **What the ledger said last stays on the device** (`lastRead`): the
 * network's view as last read, with the time it was read, one per chain this
 * device declared. A purchase signed while offline is dated from it — its
 * window counts from the last epoch read (`submit.ts::defaultNotAfterEpoch`)
 * — and the screens read it in place of a view the poll has not answered
 * since the app opened (`startLastRead`). The acting identity's own figures
 * and history are kept beside it (`kept.ts`), and the app says once, on the
 * offline ribbon, when what is on screen was read (`kept.ts::readAsOf`).
 */
import { derived, get, writable, type Readable } from 'svelte/store';

import type { NetworkView } from './api';
import { lsGet, lsSet } from '../common/safeStorage';
import { epochOffsetSecs, epochSecs, pausedBefore } from './epoch';
import { declaredChainId } from './networks';
import { customChainId, networkId, networkView, nodeUp } from './node';
import { NOT_AFTER_WINDOW_EPOCHS } from './txdigest';

/** True while no node this device reads from is answering. */
export const offline: Readable<boolean> = derived(nodeUp, (up) => !up);

/** The network's view as last read, the time it was read, and the chain it is of. */
export interface LastRead {
    chain: string;
    view: NetworkView;
    /** When it was read, in milliseconds. */
    at: number;
}

const LAST_READ_KEY = 'edet.lastRead';

/**
 * How often an unchanged view is written again, for the time it was read: a
 * device that goes offline says it was read at most this long before it was.
 */
export const LAST_READ_REWRITE_MS = 60_000;

function loadAll(): Record<string, LastRead> {
    try {
        const parsed = JSON.parse(lsGet(LAST_READ_KEY) ?? 'null');
        return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? parsed : {};
    } catch {
        return {};
    }
}

function isLastRead(r: unknown, chain: string): r is LastRead {
    const o = r as Partial<LastRead> | null;
    return (
        !!o &&
        o.chain === chain &&
        typeof o.at === 'number' &&
        Number.isFinite(o.at) &&
        !!o.view &&
        o.view.chain_id === chain &&
        typeof o.view.epoch === 'number' &&
        Number.isInteger(o.view.epoch) &&
        o.view.epoch >= 0
    );
}

/** What this device last read of `chain`, or null where it never read it. */
export function lastReadOf(chain: string | null): LastRead | null {
    if (chain === null) return null;
    const r = loadAll()[chain];
    return isLastRead(r, chain) ? r : null;
}

/** The declared chain's last read, kept as the poll reads it. */
export const lastRead = writable<LastRead | null>(null);

/** The figures a write of the view is worth making for, beside the time. */
function shape(v: NetworkView): string {
    return JSON.stringify([
        v.chain_id,
        v.epoch,
        v.pauses,
        v.epoch_secs,
        v.epoch_offset_secs,
        v.min_maturity_epochs,
        v.cover_horizon_epochs,
        v.dust,
        v.v_base,
    ]);
}

/**
 * **Keep `view` as `chain`'s last read**, read at `now`: in memory every
 * time, and on the device when a figure moved or `LAST_READ_REWRITE_MS`
 * passed since the last write. A view of another chain is not this chain's
 * and keeps nothing. Returns whether it wrote.
 */
export function rememberRead(view: NetworkView, chain: string | null, now = Date.now()): boolean {
    if (chain === null || view.chain_id !== chain) return false;
    const next: LastRead = { chain, view, at: now };
    lastRead.set(next);
    const all = loadAll();
    const prior = all[chain];
    if (isLastRead(prior, chain) && shape(prior.view) === shape(view) && now - prior.at < LAST_READ_REWRITE_MS) return false;
    lsSet(LAST_READ_KEY, JSON.stringify({ ...all, [chain]: next }));
    return true;
}

/**
 * **The ledger's epoch now, as well as this device can tell without asking**:
 * the calendar day the clock is on, less the days the chain did not run as
 * last read (`epoch.ts`), and never before the epoch read. A chain that halts
 * after the read runs behind it, so the estimate is the latest the ledger can
 * be: a window it says is open may have more days left, never fewer.
 */
export function estimatedEpoch(
    view: Pick<NetworkView, 'epoch' | 'epoch_secs' | 'epoch_offset_secs' | 'pauses'>,
    nowMs = Date.now(),
): number {
    const secs = epochSecs(view);
    const offset = epochOffsetSecs(view as NetworkView);
    const day = Math.floor((nowMs / 1000 - offset) / secs);
    return Math.max(view.epoch, day - pausedBefore(view.epoch, view.pauses));
}

/**
 * **The fewest days a purchase signed offline must leave to reach the
 * ledger**, by the estimate above. A code reaches no further than
 * `NOT_AFTER_WINDOW_EPOCHS` past the last epoch read, so the older that read,
 * the less of it is left; below a week a code made now may well be signed and
 * carried and still find no node before it closes, and the device asks to be
 * connected once first instead.
 */
export const OFFLINE_MIN_WINDOW_EPOCHS = 7;

/**
 * The window a purchase signed now from `view` would carry: the last epoch
 * it may apply in, and how many days of it are left by the estimate.
 */
export function offlineWindow(
    view: Pick<NetworkView, 'epoch' | 'epoch_secs' | 'epoch_offset_secs' | 'pauses'>,
    nowMs = Date.now(),
): { notAfterEpoch: number; daysLeft: number } {
    const notAfterEpoch = view.epoch + NOT_AFTER_WINDOW_EPOCHS;
    return { notAfterEpoch, daysLeft: notAfterEpoch - estimatedEpoch(view, nowMs) };
}

let started: (() => void) | null = null;
/** The view put in place from the device, so it is never kept as a fresh read. */
let restored: NetworkView | null = null;

/**
 * **Keep the last read, and read it while offline.** Every view the poll
 * answers is kept (`rememberRead`); while offline, a screen with no view of
 * the declared chain — the app opened with no node answering — is shown the
 * one last read, so the terms, the epoch a date counts from and the chain a
 * signature binds to are the ledger's last word rather than nothing. The
 * poll's next answer replaces it. Idempotent; returns the stop.
 */
export function startLastRead(): () => void {
    if (started) return started;
    const declared = () => declaredChainId(get(networkId), get(customChainId));
    const stopChain = derived([networkId, customChainId], ([$id, $custom]) => declaredChainId($id, $custom)).subscribe(
        (chain) => lastRead.set(lastReadOf(chain)),
    );
    const stopView = networkView.subscribe((v) => {
        if (v && v !== restored) rememberRead(v, declared());
    });
    const stopOffline = derived([offline, networkView], (pair) => pair).subscribe(([off, view]) => {
        if (!off) return;
        const chain = declared();
        if (chain === null || view?.chain_id === chain) return;
        const kept = lastReadOf(chain);
        if (!kept) return;
        restored = kept.view;
        networkView.set(kept.view);
    });
    started = () => {
        stopChain();
        stopView();
        stopOffline();
        started = null;
    };
    return started;
}
