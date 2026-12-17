/**
 * **A vault left open with the rule off shuts behind the member.**
 *
 * The claim is narrow and stated by `relockDue`: a passphrase is set and
 * entered, nobody is looking, and the acceptance rule is not armed. Each
 * probe removes one of the three and expects the vault to stay open, and the
 * last one holds the page's own report of being away on Android, where the
 * document's visibility is a lie on purpose.
 *
 * Mutations that bite: skip the second `relockDue` at the deadline, and a
 * member who armed the rule while away loses it mid-decision; read `'none'` as
 * open, and a vault with no passphrase is "locked" into a screen that cannot
 * open it; drop the clock check in `check` (re-arm a fresh timer on every
 * event, as a timer alone does), and a phone pocketed for twenty minutes, its
 * page's timers stopped, wakes with the vault open.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

const { dropRing } = vi.hoisted(() => ({ dropRing: vi.fn() }));

vi.mock('../actors', async () => {
    const { writable } = await import('svelte/store');
    return {
        currentActorId: writable<number | null>(1),
        keyring: writable({}),
        holdsSecret: (id: number) => id === 1,
        heldSecret: () => new Uint8Array(32),
        setNickname: () => {},
        dropRing,
    };
});

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }));

vi.mock('@tauri-apps/plugin-notification', () => ({
    isPermissionGranted: vi.fn(async () => true),
    requestPermission: vi.fn(async () => 'granted'),
    sendNotification: vi.fn(),
    createChannel: vi.fn(async () => {}),
    Importance: { None: 0, Min: 1, Low: 2, Default: 3, High: 4 },
    Visibility: { Secret: -1, Private: 0, Public: 1 },
}));

vi.mock('../node', async (importOriginal) => {
    const actual = await importOriginal<typeof import('../node')>();
    return { ...actual, setPollInterval: vi.fn() };
});

import { lockState } from '../../common/vault';
import { currentActorId } from '../actors';
import { networkView } from '../node';
import { DEFAULT_POLICY, setPolicy } from '../policy';
import { RELOCK_AFTER_MS, relockDue, startRelock, stopRelock } from '../relock';

const ON = { ...DEFAULT_POLICY, auto: true, background: true, maxAmount: 1_000 };

/** jsdom reports `visible`; the property is read-only, so it is redefined. */
function setVisibility(state: 'visible' | 'hidden'): void {
    Object.defineProperty(document, 'visibilityState', { value: state, configurable: true });
    document.dispatchEvent(new Event('visibilitychange'));
}

beforeEach(() => {
    vi.useFakeTimers();
    dropRing.mockClear();
    currentActorId.set(1);
    setPolicy(DEFAULT_POLICY);
    delete (window as any).__edetAway;
    setVisibility('visible');
    lockState.set('unlocked');
    startRelock();
});

afterEach(() => {
    stopRelock();
    vi.useRealTimers();
});

describe('a vault left open', () => {
    it('shuts once the page has been away long enough with the rule off', () => {
        setVisibility('hidden');
        expect(relockDue()).toBe(true);
        vi.advanceTimersByTime(RELOCK_AFTER_MS - 1);
        expect(get(lockState)).toBe('unlocked');
        vi.advanceTimersByTime(1);
        expect(get(lockState)).toBe('locked');
        expect(dropRing).toHaveBeenCalledTimes(1);
    });

    it('stays open while the rule is armed, and shuts once it is turned off away', () => {
        setPolicy(ON);
        setVisibility('hidden');
        expect(relockDue()).toBe(false);
        vi.advanceTimersByTime(RELOCK_AFTER_MS * 2);
        expect(get(lockState)).toBe('unlocked');
        setPolicy(DEFAULT_POLICY);
        vi.advanceTimersByTime(RELOCK_AFTER_MS);
        expect(get(lockState)).toBe('locked');
    });

    it('is asked again at the deadline: a rule armed meanwhile keeps it open', () => {
        setVisibility('hidden');
        vi.advanceTimersByTime(RELOCK_AFTER_MS / 2);
        // Armed without the page saying anything: the subscription reschedules,
        // and the deadline re-reads the rule either way.
        setPolicy(ON);
        vi.advanceTimersByTime(RELOCK_AFTER_MS);
        expect(get(lockState)).toBe('unlocked');
        expect(dropRing).not.toHaveBeenCalled();
    });

    it('stays open when the member comes back in time', () => {
        setVisibility('hidden');
        vi.advanceTimersByTime(RELOCK_AFTER_MS / 2);
        setVisibility('visible');
        vi.advanceTimersByTime(RELOCK_AFTER_MS);
        expect(get(lockState)).toBe('unlocked');
        expect(dropRing).not.toHaveBeenCalled();
    });

    it('with no passphrase has nothing to shut', () => {
        lockState.set('none');
        setVisibility('hidden');
        expect(relockDue()).toBe(false);
        vi.advanceTimersByTime(RELOCK_AFTER_MS);
        expect(get(lockState)).toBe('none');
        expect(dropRing).not.toHaveBeenCalled();
    });

    it("reads the native side's away flag where the document's visibility lies", () => {
        (window as any).__edetAway = true;
        window.dispatchEvent(new Event('edet-away'));
        expect(relockDue()).toBe(true);
        vi.advanceTimersByTime(RELOCK_AFTER_MS);
        expect(get(lockState)).toBe('locked');
    });

    it('shuts on waking past the deadline, though no timer fired and the page first hears it still away', () => {
        // Away the Android way: the native flag, then the page hidden.
        (window as any).__edetAway = true;
        window.dispatchEvent(new Event('edet-away'));
        setVisibility('hidden');
        // Twenty minutes in a pocket: the clock moves, the page's timers do not.
        vi.setSystemTime(Date.now() + 20 * 60_000);
        expect(get(lockState)).toBe('unlocked');
        // `MainActivity.onResume`: the WebView resumes, so the page turns
        // visible, BEFORE the native side says the app is back.
        setVisibility('visible');
        expect(get(lockState)).toBe('locked');
        delete (window as any).__edetAway;
        window.dispatchEvent(new Event('edet-away'));
        expect(get(lockState)).toBe('locked');
        expect(dropRing).toHaveBeenCalledTimes(1);
    });

    it('stays open on waking inside the deadline', () => {
        setVisibility('hidden');
        vi.setSystemTime(Date.now() + RELOCK_AFTER_MS - 1_000);
        setVisibility('visible');
        expect(get(lockState)).toBe('unlocked');
        // And the time away is forgotten once it is back.
        setVisibility('hidden');
        vi.setSystemTime(Date.now() + 2_000);
        window.dispatchEvent(new Event('focus'));
        expect(get(lockState)).toBe('unlocked');
    });

    it("counts a poll's answer as a wake-up", () => {
        setVisibility('hidden');
        vi.setSystemTime(Date.now() + RELOCK_AFTER_MS + 1);
        networkView.set({ epoch: 100 } as any);
        expect(get(lockState)).toBe('locked');
    });
});
