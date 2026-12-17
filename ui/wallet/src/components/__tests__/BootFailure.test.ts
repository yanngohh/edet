/**
 * **A boot the OS key store did not answer says so, and offers trying again
 * first.** A vault sealed under the OS key cannot be opened by any key in
 * browser storage, so where the key store errs or never answers the boot
 * throws `custody-unavailable` and writes nothing. That is a fault that
 * clears on its own; the generic "could not be opened … start this device
 * over from your recovery phrase" would send a member to discard a vault that
 * the next try opens.
 *
 * Mutations that bite: do not set `custodyUnavailable` where `ensureDeviceKey`
 * throws (the screen shows the generic text), or show the generic branch
 * first in `BootFailure.svelte`.
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render } from '@testing-library/svelte';

const invokeMock = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({
    invoke: (...args: unknown[]) => invokeMock(...args),
}));

import BootFailure from '../BootFailure.svelte';
import { clearVaultForTests, loadVault, lock, persistVault } from '../../common/vault';
import { bytesToHex } from '../../lib/crypto';
import en from '../../locales/en.json';

const RING = { 3: Array(32).fill(7) };
const K = bytesToHex(new Uint8Array(32).fill(5));
const GENERIC = 'The identity vault on this device could not be opened.';
const UNAVAILABLE = 'The key store on this device did not answer, so your vault could not be opened.';

function setTauriAndroid() {
    (window as any).__TAURI_INTERNALS__ = {};
    Object.defineProperty(window.navigator, 'userAgent', {
        value: 'Mozilla/5.0 (Linux; Android 13; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/116.0 Mobile Safari/537.36; wv',
        configurable: true,
    });
}

beforeAll(() => {
    addMessages('en', en as any);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(async () => {
    await clearVaultForTests();
    window.localStorage.clear();
    invokeMock.mockReset();
    setTauriAndroid();
});

afterEach(() => {
    delete (window as any).__TAURI_INTERNALS__;
    vi.useRealTimers();
});

const buttons = (container: HTMLElement) => [...container.querySelectorAll('button')].map((b) => b.textContent?.trim());

describe('a boot that could not open the vault', () => {
    it('says the key store did not answer where it timed out over a sealed vault, and puts Try again first', async () => {
        let hang = false;
        invokeMock.mockImplementation((cmd: string) => {
            if (cmd !== 'keystore_get_device_key') return Promise.reject(new Error(`unexpected invoke: ${cmd}`));
            return hang ? new Promise(() => {}) : Promise.resolve(K);
        });
        await persistVault(RING); // sealed under the OS key
        lock(); // the next boot
        hang = true;
        vi.useFakeTimers();
        const opened = loadVault();
        const failed = expect(opened).rejects.toThrow('custody-unavailable');
        await vi.advanceTimersByTimeAsync(6_000);
        await failed;
        vi.useRealTimers();

        const { container } = render(BootFailure, { props: { onRetry: () => {}, onStartOver: () => {} } });
        const text = container.textContent ?? '';
        expect(text).toContain(UNAVAILABLE);
        expect(text).toContain('Nothing has been changed');
        expect(text).not.toContain(GENERIC);
        expect(buttons(container)[0]).toBe('Try again');
        const retry = [...container.querySelectorAll('button')][0];
        expect(retry.className).toContain('mdc-button--raised');
    });

    it('keeps the generic text for a vault that will not open under the key it has', async () => {
        const { container } = render(BootFailure, { props: { onRetry: () => {}, onStartOver: () => {} } });
        expect(container.textContent).toContain(GENERIC);
        expect(container.textContent).not.toContain(UNAVAILABLE);
    });
});
