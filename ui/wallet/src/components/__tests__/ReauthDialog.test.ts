/**
 * **The screen lock is asked when the member presses Confirm, never when the
 * dialog opens.** Opened with the dialog, the system prompt covered the act's
 * line and Cancel: the member met a fingerprint request for something not yet
 * read, and could refuse it only by failing it.
 *
 * Mutations that bite: call `askDevice()` from `ask` (the prompt is invoked
 * before Confirm, and Cancel never gets a chance); let Cancel fall through to
 * `askDevice` (the prompt opens on the way out).
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render, waitFor } from '@testing-library/svelte';

const invokeMock = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({
    invoke: (...args: unknown[]) => invokeMock(...args),
}));

import ReauthDialog from '../ReauthDialog.svelte';
import { clearVaultForTests } from '../../common/vault';
import { resetProofForTests } from '../../lib/reauth';

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(async () => {
    window.localStorage.clear();
    await clearVaultForTests();
    resetProofForTests();
    invokeMock.mockReset();
    (window as any).__TAURI_INTERNALS__ = {};
    Object.defineProperty(window.navigator, 'userAgent', {
        value: 'Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/120.0 Mobile Safari/537.36; wv',
        configurable: true,
    });
});

afterEach(() => {
    delete (window as any).__TAURI_INTERNALS__;
});

const button = (container: HTMLElement, text: string) =>
    [...container.querySelectorAll('button')].find((b) => b.textContent?.trim() === text) as HTMLButtonElement;

const deviceCalls = () => invokeMock.mock.calls.filter(([cmd]) => cmd === 'device_confirm');
/** Long enough for a prompt opened with the dialog to have been invoked: it awaits the vault's lock record first. */
const settle = () => new Promise((r) => setTimeout(r, 100));

describe('the proof dialog on a device with a screen lock', () => {
    it('shows the act and asks the screen lock only on Confirm', async () => {
        invokeMock.mockResolvedValue(true);
        const { component, container } = render(ReauthDialog);
        const answer = (component as unknown as ReauthDialog).ask('forget', 'af9aac22…203a is removed from this device.');
        await waitFor(() => expect(container.textContent).toContain('This removes an identity from this device.'));
        expect(container.textContent).toContain('af9aac22…203a is removed from this device.');
        expect(container.textContent).toContain('Confirm opens your screen lock.');
        await settle();
        expect(deviceCalls()).toHaveLength(0);

        await fireEvent.click(button(container, 'Confirm'));
        expect(await answer).toBe(true);
        expect(deviceCalls()).toHaveLength(1);
    });

    it('cancels without ever asking the screen lock', async () => {
        invokeMock.mockResolvedValue(true);
        const { component, container } = render(ReauthDialog);
        const answer = (component as unknown as ReauthDialog).ask('exit');
        await waitFor(() => expect(container.textContent).toContain('You leave the community'));
        await settle();
        expect(deviceCalls()).toHaveLength(0);
        await fireEvent.click(button(container, 'Cancel'));
        expect(await answer).toBe(false);
        expect(deviceCalls()).toHaveLength(0);
    });
});
