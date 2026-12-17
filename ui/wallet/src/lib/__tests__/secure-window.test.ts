/**
 * **The window refuses screenshots where a secret is on it, and nowhere else
 * the member is looking.** It was `FLAG_SECURE` whole, so a member could not
 * capture their own pay QR to send it; now the page asks for the flag while a
 * recovery phrase or a backup is on screen, and says at start that the screen
 * is an ordinary one (`lib/secureWindow.ts`), the native side keeping it
 * secure until told and whenever the app is away (`MainActivity`).
 *
 * Mutations that bite: let the last holder's release go unsent (the window
 * stays secure over the pay QR); send a release while another screen still
 * holds the flag (the backup shows on a capturable window); drop the
 * `secureScreen` call from `ActorChoiceStep.enterCreate` (the phrase is drawn
 * before the window is secure); drop `bind:open` from the backup fold.
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render, waitFor } from '@testing-library/svelte';

const invokeMock = vi.fn(async (..._args: unknown[]) => undefined as unknown);
vi.mock('@tauri-apps/api/core', () => ({
    invoke: (...args: unknown[]) => invokeMock(...args),
}));

import { resetSecureWindowForTests, secureHeld, secureScreen, syncSecureWindow } from '../secureWindow';
import { firstLoadDone } from '../node';
import ActorChoiceStep from '../../edet/onboarding/ActorChoiceStep.svelte';
import BackupSecurity from '../../edet/BackupSecurity.svelte';

const ANDROID_UA =
    'Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/120.0 Mobile Safari/537.36; wv';
const DESKTOP_UA = window.navigator.userAgent;

function setUserAgent(ua: string): void {
    Object.defineProperty(window.navigator, 'userAgent', { value: ua, configurable: true });
}

/** The flag each call to the native side asked for, in order. */
const asked = () =>
    invokeMock.mock.calls.filter((c) => c[0] === 'background_secure_window').map((c) => (c[1] as { on: boolean }).on);

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    invokeMock.mockReset();
    invokeMock.mockImplementation(async () => undefined);
    resetSecureWindowForTests();
    (window as any).__TAURI_INTERNALS__ = {};
    setUserAgent(ANDROID_UA);
});

afterEach(() => {
    delete (window as any).__TAURI_INTERNALS__;
    setUserAgent(DESKTOP_UA);
});

describe('the secure window, on Android', () => {
    it('says at start that the screen is an ordinary one, once', async () => {
        await syncSecureWindow();
        await syncSecureWindow();
        expect(asked()).toEqual([false]);
    });

    it('is secure while any screen holds it, and released by the last one', async () => {
        await syncSecureWindow();
        await secureScreen('phrase', true);
        await secureScreen('backup', true);
        expect(asked()).toEqual([false, true]);
        await secureScreen('phrase', false);
        expect(asked()).toEqual([false, true]);
        expect(secureHeld()).toBe(true);
        await secureScreen('backup', false);
        expect(asked()).toEqual([false, true, false]);
        expect(secureHeld()).toBe(false);
    });

    it('asks again after a call that failed, rather than believing it landed', async () => {
        invokeMock.mockImplementationOnce(async () => {
            throw new Error('no such command');
        });
        await secureScreen('phrase', true);
        await secureScreen('phrase', true);
        expect(asked()).toEqual([true, true]);
    });

    it('asks nothing where there is no such flag', async () => {
        delete (window as any).__TAURI_INTERNALS__;
        setUserAgent(DESKTOP_UA);
        await syncSecureWindow();
        await secureScreen('phrase', true);
        expect(asked()).toEqual([]);
    });
});

describe('the screens that show a secret', () => {
    it('secures the window before a new recovery phrase is drawn, and releases it on the way back', async () => {
        firstLoadDone.set(true);
        let grid = false;
        invokeMock.mockImplementation(async (cmd: unknown) => {
            if (cmd === 'background_secure_window') grid = document.querySelector('.phrase-grid') !== null;
            return undefined;
        });
        const { container } = render(ActorChoiceStep);
        await waitFor(() => expect(asked()).toEqual([false]));
        await fireEvent.click(container.querySelector('.path-card') as HTMLButtonElement);
        await waitFor(() => expect(container.querySelector('.phrase-grid')).not.toBeNull());
        expect(asked()).toEqual([false, true]);
        expect(grid).toBe(false);
        const back = [...container.querySelectorAll('button')].find((b) => b.textContent?.includes('Back')) as HTMLButtonElement;
        await fireEvent.click(back);
        await waitFor(() => expect(asked()).toEqual([false, true, false]));
    });

    it('secures the window while the backup fold is open', async () => {
        const { container } = render(BackupSecurity);
        const fold = [...container.querySelectorAll('details')].find((d) => d.textContent?.includes('Backup file')) as HTMLDetailsElement;
        await waitFor(() => expect(asked()).toEqual([false]));
        fold.open = true;
        await fireEvent(fold, new Event('toggle'));
        await waitFor(() => expect(asked()).toEqual([false, true]));
        fold.open = false;
        await fireEvent(fold, new Event('toggle'));
        await waitFor(() => expect(asked()).toEqual([false, true, false]));
    });
});
