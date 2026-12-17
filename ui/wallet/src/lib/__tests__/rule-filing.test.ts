/**
 * **The acceptance rule is the acting identity's, not the device's.** A rule
 * armed and a trusted name written by one identity are read by that identity
 * alone: not by another key seated under the same member number, nor by the
 * same key under its number on another chain. The identity that wrote it,
 * back, reads it unchanged, whatever another identity saved meanwhile; a rule
 * stored filed under nobody arms nobody; and the background mode, which keeps
 * an armed rule deciding behind the member, is disarmed the moment another
 * identity acts.
 *
 * The real ring, the real network declaration, the real rule and the real
 * arming, with the platform's side observed.
 *
 * Mutations that bite: drop the key from `filing.ts::sameFiling` (B reads A's
 * rule, and stays armed); drop the chain (the other chain reads it); file one
 * rule in place of one per filing in `fileUnder` (A, back, reads B's); read
 * the rule once and not as the identity moves (`policy.ts::acceptancePolicy`:
 * every case).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';
import { addMessages, init } from 'svelte-i18n';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }));
vi.mock('@tauri-apps/plugin-notification', () => ({
    isPermissionGranted: vi.fn(async () => true),
    requestPermission: vi.fn(async () => 'granted'),
    sendNotification: vi.fn(),
    createChannel: vi.fn(async () => {}),
    Importance: { None: 0, Min: 1, Low: 2, Default: 3, High: 4 },
    Visibility: { Secret: -1, Private: 0, Public: 1 },
}));

import en from '../../locales/en.json';
import { invoke } from '@tauri-apps/api/core';
import { chooseActor, clearActor, keyring, rememberSecret } from '../actors';
import { armState, backgroundArmed, resetBackgroundForTests, startBackground, stopBackground } from '../background';
import { lockState } from '../../common/vault';
import { setMemberKeyCheck } from '../memberKeys';
import { DEFAULT_NETWORK } from '../networks';
import { customChainId, networkId } from '../node';
import { acceptancePolicy, DEFAULT_POLICY, setPolicy, trustedCeiling } from '../policy';

addMessages('en', en as never);
init({ fallbackLocale: 'en', initialLocale: 'en' });

const A = new Uint8Array(32).fill(1);
const B = new Uint8Array(32).fill(2);
const ARMED = { ...DEFAULT_POLICY, auto: true, background: true, maxAmount: 100, trusted: [{ member: 2, maxAmount: 50 }] };

/** Let the arming's promise chain run to its end. */
const settled = (): Promise<void> => new Promise((r) => setTimeout(r, 0));

/** The member acting now, as `armState` reads it. */
const armedNow = () => armState(get(acceptancePolicy), 1, get(lockState));

beforeEach(() => {
    vi.mocked(invoke).mockClear();
    setMemberKeyCheck(() => null);
    window.localStorage.clear();
    keyring.set({});
    clearActor();
    networkId.set(DEFAULT_NETWORK);
    customChainId.set('');
    lockState.set('none');
    resetBackgroundForTests();
    // Identity A: member 1, its key, the declared chain. Its rule armed.
    rememberSecret(1, A);
    chooseActor(1);
    setPolicy(ARMED);
});

afterEach(() => {
    stopBackground();
    resetBackgroundForTests();
    delete (window as any).__TAURI_INTERNALS__;
});

describe('whose rule the device applies', () => {
    it('is not read by another key holding the same member number', () => {
        expect(get(acceptancePolicy).auto).toBe(true);
        rememberSecret(1, B);
        expect(get(acceptancePolicy)).toEqual(DEFAULT_POLICY);
        expect(trustedCeiling(get(acceptancePolicy), 2)).toBeNull();
        expect(armedNow()).toBe('off');
    });

    it('is not read by the same key and member number on another chain', () => {
        networkId.set('custom');
        customChainId.set('edet-other');
        expect(get(acceptancePolicy)).toEqual(DEFAULT_POLICY);
        expect(armedNow()).toBe('off');
    });

    it('is read again, unchanged, by the identity that wrote it, after another saved its own', () => {
        rememberSecret(1, B);
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 7 });
        expect(get(acceptancePolicy).maxAmount).toBe(7);
        rememberSecret(1, A);
        expect(get(acceptancePolicy)).toEqual(ARMED);
        rememberSecret(1, B);
        expect(get(acceptancePolicy).maxAmount).toBe(7);
    });

    it('arms nobody when it is stored filed under nobody', () => {
        window.localStorage.setItem('edet-acceptance-policy', JSON.stringify(ARMED));
        keyring.set({});
        rememberSecret(1, A);
        expect(get(acceptancePolicy)).toEqual(DEFAULT_POLICY);
        expect(armedNow()).toBe('off');
    });

    it('disarms the background mode the moment another identity acts', async () => {
        (window as any).__TAURI_INTERNALS__ = {};
        rememberSecret(2, B);
        startBackground();
        await vi.waitFor(() => expect(get(backgroundArmed)).toBe(true));

        // Another key under the same number.
        vi.mocked(invoke).mockClear();
        rememberSecret(1, B);
        await vi.waitFor(() => expect(get(backgroundArmed)).toBe(false));
        expect(invoke).toHaveBeenCalledWith('background_disarm');

        // A again, then another member's identity on this device.
        rememberSecret(1, A);
        await vi.waitFor(() => expect(get(backgroundArmed)).toBe(true));
        vi.mocked(invoke).mockClear();
        chooseActor(2);
        await settled();
        await settled();
        expect(invoke).not.toHaveBeenCalledWith('background_arm', expect.anything());
        expect(get(backgroundArmed)).toBe(false);
    });
});
