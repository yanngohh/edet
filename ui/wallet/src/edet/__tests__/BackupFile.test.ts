/**
 * **The backup file shows one form at a time, and no file it cannot save.**
 *
 * Export and Import side by side read as one form whose halves did opposite
 * things: a selector below the section's explanation shows one, Export by
 * default, rendered only while it is chosen, and leaving a form clears its
 * passphrases and pasted text, so no secret stays bound while it is out of
 * sight. On Android the WebView has no download handler, so a blob link
 * clicked there saved nothing while the wallet said "Backup file exported.":
 * the Export form offers the copy alone there.
 *
 * Mutations that bite: render both forms (CSS-hide one, or drop the `{#if}`);
 * keep a form's fields when it is left (drop the clearing in `showForm`);
 * offer "Export backup file" whatever `isTauriAndroid` says.
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';

const { android } = vi.hoisted(() => ({ android: { on: false } }));

vi.mock('../../common/vault', async (orig) => ({
    ...(await orig<typeof import('../../common/vault')>()),
    isLocked: vi.fn(async () => false),
    isTauriAndroid: vi.fn(() => android.on),
}));

import BackupSecurity from '../BackupSecurity.svelte';

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    android.on = false;
    window.localStorage.clear();
});

const choice = (container: HTMLElement, name: 'Export' | 'Import') =>
    [...container.querySelectorAll('button[aria-pressed]')].find((b) => b.textContent?.trim() === name) as HTMLButtonElement;
const buttonText = (container: HTMLElement) => [...container.querySelectorAll('button')].map((b) => b.textContent?.trim());
/** The password fields past the vault passphrase's two. */
const formPasswords = (container: HTMLElement) =>
    ([...container.querySelectorAll('input[type="password"]')] as HTMLInputElement[]).slice(2);
const pasted = (container: HTMLElement) => container.querySelector('textarea') as HTMLTextAreaElement | null;

describe('the backup file section', () => {
    it('renders Export alone by default, and Import alone once chosen', async () => {
        const { container } = render(BackupSecurity);
        expect(choice(container, 'Export').getAttribute('aria-pressed')).toBe('true');
        expect(choice(container, 'Import').getAttribute('aria-pressed')).toBe('false');
        expect(formPasswords(container)).toHaveLength(2);
        expect(pasted(container)).toBeNull();
        expect(container.querySelector('input[type="file"]')).toBeNull();
        expect(buttonText(container)).not.toContain('Restore backup');

        await fireEvent.click(choice(container, 'Import'));
        expect(choice(container, 'Import').getAttribute('aria-pressed')).toBe('true');
        expect(formPasswords(container)).toHaveLength(1);
        expect(pasted(container)).not.toBeNull();
        expect(container.querySelector('input[type="file"]')).not.toBeNull();
        expect(buttonText(container)).not.toContain('Copy backup to clipboard');
        expect(buttonText(container)).not.toContain('Export backup file');
    });

    it('clears the inputs of the form it leaves', async () => {
        const { container } = render(BackupSecurity);
        const [one, two] = formPasswords(container);
        await fireEvent.input(one, { target: { value: 'export passphrase' } });
        await fireEvent.input(two, { target: { value: 'export passphrase' } });
        await fireEvent.click(choice(container, 'Import'));
        await fireEvent.input(pasted(container)!, { target: { value: 'EDET-BACKUP pasted text' } });
        await fireEvent.input(formPasswords(container)[0], { target: { value: 'import passphrase' } });

        await fireEvent.click(choice(container, 'Export'));
        expect(formPasswords(container).map((f) => f.value)).toEqual(['', '']);
        await fireEvent.click(choice(container, 'Import'));
        expect(pasted(container)!.value).toBe('');
        expect(formPasswords(container)[0].value).toBe('');
    });

    it('offers the file only where a download is saved', () => {
        const desktop = render(BackupSecurity);
        expect(buttonText(desktop.container)).toEqual(
            expect.arrayContaining(['Export backup file', 'Copy backup to clipboard']),
        );
        desktop.unmount();

        android.on = true;
        const handset = render(BackupSecurity);
        expect(buttonText(handset.container)).not.toContain('Export backup file');
        expect(buttonText(handset.container)).toContain('Copy backup to clipboard');
    });
});
