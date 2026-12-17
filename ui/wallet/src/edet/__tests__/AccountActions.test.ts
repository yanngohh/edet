/**
 * **Lock now and Change identity warn first, then act.**
 *
 * Lock: the button opens a confirmation saying the passphrase will be asked
 * again, and only its Lock shuts the vault (`relock.ts::relockNow`: the ring
 * dropped, the key half forgotten); Cancel leaves it open. With the
 * acceptance rule on, the confirmation also says the rule stops signing.
 * With no passphrase there is nothing to lock, and the button is off.
 *
 * Change identity: the button asks a fresh proof that names the identity and
 * what cannot be undone; once proved, the identity's secret is gone from the
 * ring, nobody is acting, and "Who are you?" is open. Cancelled, nothing
 * moves. Holding no identity, it opens the choice at once.
 *
 * Mutations that bite: call `relockNow` from the button itself (the vault
 * shuts with nobody warned); drop the `auto` branch (an armed rule stops in
 * silence); enable the button on `'none'` (a vault with no passphrase "locks"
 * into an unlock screen that has nothing to ask); remove the secret before
 * `reauth.ask` (an identity is gone with nobody asked); skip `clearActor`
 * (the app acts as a member whose key it no longer holds).
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render, waitFor } from '@testing-library/svelte';
import { get } from 'svelte/store';

const { dropRing } = vi.hoisted(() => ({ dropRing: vi.fn() }));
vi.mock('../../lib/actors', async (orig) => ({
    ...(await orig<typeof import('../../lib/actors')>()),
    dropRing,
}));

import AccountActions from '../AccountActions.svelte';
import { completeOnboarding, onboardingStep, onboardingActive } from '../../common/onboardingStore';
import { lockState } from '../../common/vault';
import { currentActorId, holdsSecret, keyring, pendingIdentity, rememberSecret, setPendingSecret } from '../../lib/actors';
import { DEFAULT_POLICY, setPolicy } from '../../lib/policy';
import { resetProofForTests } from '../../lib/reauth';

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    dropRing.mockClear();
    window.localStorage.clear();
    resetProofForTests();
    setPolicy({ ...DEFAULT_POLICY, auto: false });
    lockState.set('unlocked');
    keyring.set({});
    currentActorId.set(null);
    completeOnboarding();
});

const button = (container: HTMLElement, text: string) =>
    [...container.querySelectorAll('button')].find((b) => b.textContent?.trim() === text) as HTMLButtonElement;

describe('Lock now', () => {
    it('warns that the passphrase is asked again, and locks only on confirming', async () => {
        const { container } = render(AccountActions);
        await fireEvent.click(button(container, 'Lock now'));
        expect(get(lockState)).toBe('unlocked');
        expect(container.textContent).toContain("You'll have to re-enter your passphrase to open it again.");
        expect(container.textContent).not.toContain('acceptance rule stops');

        await fireEvent.click(button(container, 'Lock'));
        expect(dropRing).toHaveBeenCalledOnce();
        expect(get(lockState)).toBe('locked');
        expect(container.querySelector('[role="alertdialog"]')).toBeNull();
    });

    it('leaves the vault open on Cancel', async () => {
        const { container } = render(AccountActions);
        await fireEvent.click(button(container, 'Lock now'));
        await fireEvent.click(button(container, 'Cancel'));
        expect(dropRing).not.toHaveBeenCalled();
        expect(get(lockState)).toBe('unlocked');
        expect(container.querySelector('[role="alertdialog"]')).toBeNull();
    });

    it('says the acceptance rule stops signing when it is on', async () => {
        // The rule is the acting identity's.
        rememberSecret(1, new Uint8Array(32).fill(1));
        currentActorId.set(1);
        setPolicy({ ...DEFAULT_POLICY, auto: true });
        const { container } = render(AccountActions);
        await fireEvent.click(button(container, 'Lock now'));
        expect(container.textContent).toContain('Your acceptance rule stops signing for you until you do.');
    });

    it('is off with no passphrase set, and says why in the help alone', () => {
        lockState.set('none');
        const { container } = render(AccountActions);
        expect(button(container, 'Lock now').disabled).toBe(true);
        const help = container.querySelector('.detail') as HTMLElement;
        expect(help.textContent).toContain('Locking needs a vault passphrase');
        const outside = (container.textContent ?? '').replace(help.textContent ?? '', '');
        expect(outside).not.toContain('Locking needs a vault passphrase');
    });

    it('says nothing of a passphrase in the help once one is set', () => {
        const { container } = render(AccountActions);
        expect(container.textContent).not.toContain('Locking needs a vault passphrase');
    });
});

describe('Change identity', () => {
    it('asks a fresh proof naming the identity, then removes it and opens the choice', async () => {
        rememberSecret(7, new Uint8Array(32).fill(7));
        currentActorId.set(7);
        const { container } = render(AccountActions);
        await fireEvent.click(button(container, 'Change identity'));
        await waitFor(() => expect(container.textContent).toContain('This removes an identity from this device.'));
        expect(container.textContent).toContain('is removed from this device. Without its recovery phrase it cannot come back here.');
        expect(holdsSecret(7)).toBe(true);

        await fireEvent.click(button(container, 'Confirm'));
        await waitFor(() => expect(holdsSecret(7)).toBe(false));
        expect(get(currentActorId)).toBeNull();
        expect(get(onboardingActive)).toBe(true);
        expect(get(onboardingStep)).toBe('actor-choice');
    });

    it('removes an identity with no account yet by its key', async () => {
        setPendingSecret(new Uint8Array(32).fill(9));
        const { container } = render(AccountActions);
        await fireEvent.click(button(container, 'Change identity'));
        await waitFor(() => expect(container.textContent).toContain('This removes an identity from this device.'));
        expect(container.textContent).toMatch(/[0-9a-f]{8}…[0-9a-f]{4} is removed from this device/);
        await fireEvent.click(button(container, 'Confirm'));
        await waitFor(() => expect(get(pendingIdentity)).toBeNull());
        expect(get(onboardingStep)).toBe('actor-choice');
    });

    it('keeps everything when the proof is cancelled', async () => {
        rememberSecret(7, new Uint8Array(32).fill(7));
        currentActorId.set(7);
        const { container } = render(AccountActions);
        await fireEvent.click(button(container, 'Change identity'));
        await waitFor(() => expect(container.textContent).toContain('This removes an identity from this device.'));
        await fireEvent.click(button(container, 'Cancel'));
        await waitFor(() => expect(container.textContent).not.toContain('This removes an identity from this device.'));
        expect(holdsSecret(7)).toBe(true);
        expect(get(currentActorId)).toBe(7);
        expect(get(onboardingActive)).toBe(false);
    });

    it('holding no identity, opens the choice at once', async () => {
        const { container } = render(AccountActions);
        expect(button(container, 'Change identity')).toBeUndefined();
        await fireEvent.click(button(container, 'Set up an identity'));
        expect(container.textContent).not.toContain('This removes an identity');
        expect(get(onboardingStep)).toBe('actor-choice');
    });
});
