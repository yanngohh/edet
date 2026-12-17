/**
 * **Settings lists the keys the vault keeps besides the one it acts with**,
 * under the count, by the short form of each key, and removes one behind a
 * fresh proof whose confirmation says only its recovery phrase brings it
 * back. The acting identity's key is not listed. Cancelled, nothing moves.
 *
 * Mutations that bite: drop the list (a kept key is counted and never
 * shown); list the acting key (it is offered here, beside Leave, change or
 * lock); remove before `reauth.ask` (a key goes with nobody asked).
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render, waitFor } from '@testing-library/svelte';
import { get } from 'svelte/store';

vi.mock('../../common/vault', async (orig) => ({
    ...(await orig<typeof import('../../common/vault')>()),
    isLocked: vi.fn(async () => false),
}));

import BackupSecurity from '../BackupSecurity.svelte';
import { chooseActor, clearActor, keyring, rememberSecret } from '../../lib/actors';
import { bytesToHex, derivePublicKey } from '../../lib/crypto';
import { shortAddress } from '../../lib/display';
import { setMemberKeyCheck } from '../../lib/memberKeys';
import { resetProofForTests } from '../../lib/reauth';

const A = new Uint8Array(32).fill(1);
const B = new Uint8Array(32).fill(2);
const short = (s: Uint8Array) => shortAddress(bytesToHex(derivePublicKey(s))) as string;

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    window.localStorage.clear();
    setMemberKeyCheck(() => null);
    resetProofForTests();
    keyring.set({});
    clearActor();
    // Acting as B, which was written over A's slot: A is kept under its key.
    rememberSecret(1, A);
    rememberSecret(1, B);
    chooseActor(1);
});

const button = (container: HTMLElement, text: string) =>
    [...container.querySelectorAll('button')].find((b) => b.textContent?.trim() === text) as HTMLButtonElement;

describe('the keys kept besides the acting one', () => {
    it('are listed under the count, by their short form, and the acting key is not', () => {
        const { container } = render(BackupSecurity);
        expect(container.textContent).toContain('Keys in it: 2.');
        const kept = [...container.querySelectorAll('.kept-key')].map((li) => li.textContent?.replace(/\s+/g, ' ').trim());
        expect(kept).toEqual([`${short(A)} Remove`]);
        expect(container.textContent).not.toContain(short(B));
    });

    it('is removed once the member confirms, the confirmation saying only its phrase brings it back', async () => {
        const { container } = render(BackupSecurity);
        await fireEvent.click(container.querySelector('.kept-key button') as HTMLButtonElement);
        await waitFor(() => expect(document.body.textContent).toContain('This removes an identity from this device.'));
        expect(document.body.textContent).toContain(`${short(A)} is removed from this device. Only its recovery phrase brings it back.`);
        expect(Object.keys(get(keyring))).toHaveLength(2);
        await fireEvent.click(button(document.body, 'Confirm'));
        await waitFor(() => expect(Object.keys(get(keyring))).toEqual(['1']));
        expect(get(keyring)['1']).toEqual(Array.from(B));
        await waitFor(() => expect(container.querySelector('.kept-key')).toBeNull());
    });

    it('is kept when the member cancels', async () => {
        const { container } = render(BackupSecurity);
        await fireEvent.click(container.querySelector('.kept-key button') as HTMLButtonElement);
        await waitFor(() => expect(document.body.textContent).toContain('Only its recovery phrase brings it back.'));
        await fireEvent.click(button(document.body, 'Cancel'));
        expect(Object.keys(get(keyring))).toHaveLength(2);
    });
});
