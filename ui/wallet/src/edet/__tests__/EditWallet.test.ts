/**
 * **Saving the acceptance rule asks a fresh proof, and a cancelled proof saves
 * nothing.** The rule signs credit in the member's name while the vault is
 * open, so the Save button opens the proof dialog naming the act, and the
 * stored rule moves only once the proof is minted (`guarded.ts::savePolicy`
 * spends it). A save that changes nothing asks nothing.
 *
 * Mutations that bite: write the rule before `reauth.ask` in `save` (a
 * cancelled dialog leaves the rule on); call `setPolicy` in place of
 * `savePolicy` (the rule is written with the proof unspent); ask on every save
 * (the unchanged save opens the dialog).
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render, waitFor } from '@testing-library/svelte';
import { get } from 'svelte/store';

import EditWallet from '../wallet/EditWallet.svelte';
import { chooseActor, keyring, rememberSecret } from '../../lib/actors';
import { acceptancePolicy, DEFAULT_POLICY, setPolicy } from '../../lib/policy';
import { consumeProof, resetProofForTests } from '../../lib/reauth';
import { resetPricing, setPricing, subjectivePricing } from '../../lib/pricing';

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    window.localStorage.clear();
    resetProofForTests();
    // The rule and the price are the acting identity's.
    keyring.set({});
    rememberSecret(1, new Uint8Array(32).fill(1));
    chooseActor(1);
    setPolicy(DEFAULT_POLICY);
    resetPricing();
});

/**
 * **SMUI's slider leaves a frame pending past its `destroy()`**: its foundation
 * never cancels it, and the frame throws once the element is gone. The longest
 * chain is three frames: `AppSlider` measures its track two frames after it
 * mounts, and the slider's update runs a frame after that. Each test lets those
 * three run before testing-library unmounts the screen; after-hooks unwind in
 * stack order, so this one runs before that cleanup.
 */
const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
afterEach(async () => {
    for (let i = 0; i < 3; i++) await frame();
});

const button = (container: HTMLElement, text: string) =>
    [...container.querySelectorAll('button')].find((b) => b.textContent?.trim() === text) as HTMLButtonElement;

const ACT = 'This changes what this device signs for you, without asking, while the app is open.';

/** Switching the rule on mounts the thresholds slider again (`AppSlider`): the
 * one the screen mounted settles first, as it has long before a member taps. */
async function switchOn(container: HTMLElement) {
    for (let i = 0; i < 3; i++) await frame();
    const box = container.querySelector('input[type="checkbox"]') as HTMLInputElement;
    await fireEvent.click(box);
    expect(box.checked).toBe(true);
}

describe('Save on the acceptance rule', () => {
    it('writes a changed rule only once the proof is given', async () => {
        const { container } = render(EditWallet);
        await switchOn(container);
        await fireEvent.click(button(container, 'Save'));
        await waitFor(() => expect(container.textContent).toContain(ACT));
        expect(get(acceptancePolicy).auto).toBe(false);

        await fireEvent.click(button(container, 'Confirm'));
        await waitFor(() => expect(get(acceptancePolicy).auto).toBe(true));
        // The act spent the proof.
        expect(consumeProof('policy')).toBe(false);
    });

    it('saves nothing when the proof is cancelled', async () => {
        const { container } = render(EditWallet);
        await switchOn(container);
        await fireEvent.click(button(container, 'Save'));
        await waitFor(() => expect(container.textContent).toContain(ACT));
        // The dialog's own Cancel, not the form's.
        const dialog = [...container.querySelectorAll('[role="alertdialog"], [role="dialog"]')].find((d) =>
            d.textContent?.includes(ACT),
        ) as HTMLElement;
        await fireEvent.click(button(dialog, 'Cancel'));
        await waitFor(() => expect(dialog.closest('.mdc-dialog--open')).toBeNull());
        expect(get(acceptancePolicy)).toEqual(DEFAULT_POLICY);
    });

    it('asks nothing for a rule left as it was', async () => {
        const { container } = render(EditWallet);
        await fireEvent.click(button(container, 'Save'));
        await new Promise((r) => setTimeout(r, 20));
        expect(container.textContent).not.toContain(ACT);
        expect(get(acceptancePolicy)).toEqual(DEFAULT_POLICY);
    });
});

/**
 * **The member's own K widens what the rule signs when it goes down**: a lower
 * K reads every account as safer (`risk.ts::confidence`), so a request moves
 * from held into signed. Saving it is the same act as saving the rule, on the
 * same proof, and a Save that moves only K still asks.
 *
 * Mutations that bite: write `setPricing` outside `savePolicy` (the K lands
 * with the proof unspent or never asked); compare only the rule in `save`
 * (a K-only Save asks nothing).
 */
describe('Save with only the personal K moved', () => {
    const kSlider = (container: HTMLElement) =>
        [...container.querySelectorAll('input[type="range"]')].find((i) => (i as HTMLInputElement).max === '5') as HTMLInputElement;

    it('asks the proof, and writes the K only once it is given', async () => {
        setPricing({ personalK: 3, adjustments: {} });
        const { container } = render(EditWallet);
        await fireEvent.input(kSlider(container), { target: { value: '1.5' } });
        await fireEvent.click(button(container, 'Save'));
        await waitFor(() => expect(container.textContent).toContain(ACT));
        expect(get(subjectivePricing).personalK).toBe(3);

        await fireEvent.click(button(container, 'Confirm'));
        await waitFor(() => expect(get(subjectivePricing).personalK).toBe(1.5));
        expect(consumeProof('policy')).toBe(false);
    });

    it('saves neither the K nor the rule when the proof is cancelled', async () => {
        setPricing({ personalK: 3, adjustments: {} });
        const { container } = render(EditWallet);
        await fireEvent.input(kSlider(container), { target: { value: '1.5' } });
        await fireEvent.click(button(container, 'Save'));
        await waitFor(() => expect(container.textContent).toContain(ACT));
        const dialog = [...container.querySelectorAll('[role="alertdialog"], [role="dialog"]')].find((d) =>
            d.textContent?.includes(ACT),
        ) as HTMLElement;
        await fireEvent.click(button(dialog, 'Cancel'));
        await waitFor(() => expect(dialog.closest('.mdc-dialog--open')).toBeNull());
        expect(get(subjectivePricing).personalK).toBe(3);
        expect(get(acceptancePolicy)).toEqual(DEFAULT_POLICY);
    });

    it('asks nothing when the K stays where it was', async () => {
        setPricing({ personalK: 3, adjustments: {} });
        const { container } = render(EditWallet);
        await fireEvent.click(button(container, 'Save'));
        await new Promise((r) => setTimeout(r, 20));
        expect(container.textContent).not.toContain(ACT);
        expect(get(subjectivePricing).personalK).toBe(3);
    });
});
