/**
 * The two screens a vault passphrase meets: Settings, where it is set, and
 * the unlock screen, where it is guessed.
 *
 * Mutations that bite: drop the `passphraseTooShort` refusal in
 * `BackupSecurity.svelte` (a seven-character passphrase is applied); call
 * `unlock` from `UnlockVault.svelte` without `attemptUnlock` (no wait is
 * shown, and a second entry is checked inside it); skip `reauth.ask` before
 * the passphrase or the export (the act runs with nobody asked, and its own
 * `requireProof` throws instead of a dialog showing).
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render, waitFor } from '@testing-library/svelte';

vi.mock('../../common/vault', async (orig) => ({
    ...(await orig<typeof import('../../common/vault')>()),
    setPassphrase: vi.fn(async () => {}),
    isLocked: vi.fn(async () => false),
    unlock: vi.fn(async () => false),
}));

vi.mock('../../lib/display', async (orig) => ({
    ...(await orig<typeof import('../../lib/display')>()),
    copyText: vi.fn(async () => true),
}));

import BackupSecurity from '../BackupSecurity.svelte';
import UnlockVault from '../UnlockVault.svelte';
import * as vault from '../../common/vault';
import * as display from '../../lib/display';
import { errorStore } from '../../common/errorStore';
import { resetProofForTests } from '../../lib/reauth';

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    vi.clearAllMocks();
    window.localStorage.clear();
    resetProofForTests();
});

const button = (container: HTMLElement, text: string) =>
    [...container.querySelectorAll('button')].find((b) => b.textContent?.includes(text)) as HTMLButtonElement;

describe('setting a vault passphrase', () => {
    async function apply(passphrase: string): Promise<void> {
        const { container } = render(BackupSecurity);
        const [one, two] = [...container.querySelectorAll('input[type="password"]')].slice(0, 2) as HTMLInputElement[];
        await fireEvent.input(one, { target: { value: passphrase } });
        await fireEvent.input(two, { target: { value: passphrase } });
        await fireEvent.click(button(container, 'Apply'));
    }

    it('refuses one shorter than eight characters, as the backup file does', async () => {
        const said = vi.spyOn(errorStore, 'pushError');
        await apply('seven77');
        expect(vault.setPassphrase).not.toHaveBeenCalled();
        expect(said).toHaveBeenCalledWith('Use a passphrase of at least 8 characters.');
    });

    it('applies one of eight, once the member has confirmed it is them', async () => {
        await apply('eight888');
        // A fresh proof first: with no passphrase set and no screen lock to
        // ask, the dialog says what a confirmation is worth and waits.
        await waitFor(() => expect(document.body.textContent).toContain('This changes what it takes to open your vault.'));
        expect(vault.setPassphrase).not.toHaveBeenCalled();
        await fireEvent.click(button(document.body, 'Confirm'));
        await waitFor(() => expect(vault.setPassphrase).toHaveBeenCalledOnce());
    });

    it('changes nothing when the member cancels the proof', async () => {
        await apply('eight888');
        await waitFor(() => expect(document.body.textContent).toContain('Confirm it is you'));
        await fireEvent.click(button(document.body, 'Cancel'));
        await waitFor(() => expect(document.body.textContent).not.toContain('Confirm it is you'));
        expect(vault.setPassphrase).not.toHaveBeenCalled();
    });
});

describe('exporting a backup', () => {
    it('copies nothing until the member has confirmed it is them', async () => {
        const { container } = render(BackupSecurity);
        const inputs = [...container.querySelectorAll('input[type="password"]')] as HTMLInputElement[];
        // The two vault-passphrase fields come first, then the two export ones.
        await fireEvent.input(inputs[2], { target: { value: 'export passphrase' } });
        await fireEvent.input(inputs[3], { target: { value: 'export passphrase' } });
        await fireEvent.click(button(container, 'Copy backup to clipboard'));
        await waitFor(() => expect(document.body.textContent).toContain('This writes every secret key on this device into a backup file.'));
        expect(display.copyText).not.toHaveBeenCalled();
        await fireEvent.click(button(document.body, 'Confirm'));
        await waitFor(() => expect(display.copyText).toHaveBeenCalledOnce());
        expect(String(vi.mocked(display.copyText).mock.calls[0][0])).toContain('EDET-BACKUP');
    });
});

describe('the unlock screen', () => {
    it('says how long a wrong entry costs, and checks nothing inside the wait', async () => {
        const { container } = render(UnlockVault, { props: { onUnlocked: () => {} } });
        const input = container.querySelector('input[type="password"]') as HTMLInputElement;
        const form = container.querySelector('form') as HTMLFormElement;
        await fireEvent.input(input, { target: { value: 'a guess' } });
        await fireEvent.submit(form);
        await waitFor(() => expect(container.textContent).toContain('Seconds left: 1.'));
        expect(container.textContent).toContain('closing the app does not shorten it');
        expect((container.querySelector('button[type="submit"]') as HTMLButtonElement).disabled).toBe(true);
        await fireEvent.submit(form);
        expect(vault.unlock).toHaveBeenCalledTimes(1);
    });

    it('shows a wait a previous session left', () => {
        window.localStorage.setItem('edet-unlock-failures', JSON.stringify({ count: 5, at: Date.now() }));
        const { container } = render(UnlockVault, { props: { onUnlocked: () => {} } });
        expect(container.textContent).toMatch(/Seconds left: 1[56]\./);
    });
});
