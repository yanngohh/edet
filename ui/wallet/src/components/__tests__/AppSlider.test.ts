/**
 * **A slider mounted disabled moves once it is enabled.** SMUI's `Slider` reads
 * `disabled` into its foundation once, at mount, and passes no later change
 * on, so a slider enabled after mounting ignored every press: the acceptance
 * rule's thresholds stayed put after "Decide incoming requests automatically"
 * was ticked. `AppSlider` mounts it again whenever `disabled` changes.
 *
 * Mutation that bites: drop the `{#key disabled}` around the slider (the press
 * leaves the value where it was).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render } from '@testing-library/svelte';
import { tick } from 'svelte';

import AppSlider from '../AppSlider.svelte';

/** jsdom lays nothing out: give every element a track 100 px wide. */
beforeEach(() => {
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
        x: 0, y: 0, left: 0, top: 0, right: 100, bottom: 48, width: 100, height: 48, toJSON: () => ({}),
    } as DOMRect);
});

/** The slider's update frame must run before the screen unmounts (`EditWallet.test.ts` says why). */
const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
afterEach(async () => {
    for (let i = 0; i < 3; i++) await frame();
    vi.restoreAllMocks();
});

/** jsdom has no `PointerEvent`, so the slider takes the mouse: down on it, up on the page. */
const press = async (container: HTMLElement, x: number) => {
    const root = container.querySelector('.mdc-slider') as HTMLElement;
    await fireEvent.mouseDown(root, { clientX: x, clientY: 24, button: 0 });
    await fireEvent.mouseUp(document.body, { clientX: x, clientY: 24, button: 0 });
    await tick();
};
const value = (container: HTMLElement) => (container.querySelector('.mdc-slider input') as HTMLInputElement).value;

describe('a slider enabled after it mounted', () => {
    it('takes a press, as one mounted enabled does', async () => {
        const { container } = render(AppSlider, { props: { value: 0.5, min: 0, max: 1, step: 0.01 } });
        await frame();
        await press(container, 20);
        expect(value(container)).toBe('0.2');
    });

    it('takes a press', async () => {
        const { container, rerender } = render(AppSlider, { props: { value: 0.5, min: 0, max: 1, step: 0.01, disabled: true } });
        await rerender({ disabled: false });
        await frame();
        await press(container, 20);
        expect(value(container)).toBe('0.2');
    });

    it('still ignores a press while disabled', async () => {
        const { container } = render(AppSlider, { props: { value: 0.5, min: 0, max: 1, step: 0.01, disabled: true } });
        await frame();
        await press(container, 20);
        expect(value(container)).toBe('0.5');
    });
});
