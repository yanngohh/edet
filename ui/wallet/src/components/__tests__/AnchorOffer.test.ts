/**
 * **A pay QR's validator set is asked about, never obeyed.** A wallet on a
 * `custom` network with no set of its own is shown what the seller's code
 * declares, and writes it only when the member says so: a hostile seller's
 * `v=` would otherwise pin the wallet to a fingerprint no honest node serves.
 *
 * Mutations that bite: hand `offerAnchor` the store's own setter again
 * (`(v) => customValidatorSet.set(v)`) and the first case finds the
 * fingerprint written before anybody was asked; drop the stale branch of
 * `vouch.ts::offerAnchor` and a wallet whose set is past the age limit is
 * offered nothing, the dead end the network status would send it into.
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';
import { get } from 'svelte/store';

// Nobody to look the address up with: the anchor is the subject here.
vi.mock('../../lib/resolve', async (orig) => ({
    ...(await orig<typeof import('../../lib/resolve')>()),
    resolveCounterparty: vi.fn(async () => ({ kind: 'unknown' })),
}));

import AddressInput from '../AddressInput.svelte';
import { customChainId, customValidatorSet, networkId } from '../../lib/node';
import { knownSet, SET_MAX_AGE_MS } from '../../lib/vouch';
import { setFingerprint } from '../../lib/attest';

const CHAIN = 'edet-test';
const SET = 'ab'.repeat(32);
const PAY = `edet://pay?a=0x${'12'.repeat(20)}&c=${CHAIN}&v=${SET}`;

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    networkId.set('custom');
    customChainId.set(CHAIN);
    customValidatorSet.set('');
    knownSet.set(null);
});

async function scanPay(): Promise<HTMLElement> {
    const { container } = render(AddressInput, { props: { label: 'Seller' } });
    const input = container.querySelector('input') as HTMLInputElement;
    await fireEvent.input(input, { target: { value: PAY } });
    return container;
}

const button = (container: HTMLElement, text: string) =>
    [...container.querySelectorAll('button')].find((b) => b.textContent?.includes(text)) as HTMLButtonElement;

describe('a pay QR declaring the validator set', () => {
    it('shows the fingerprint and writes nothing until the member accepts', async () => {
        const container = await scanPay();
        expect(get(customValidatorSet)).toBe('');
        expect(container.querySelector('.anchor-offer code')?.textContent).toBe(SET);
        expect(container.textContent).toContain('Settings beside the chain id');
        await fireEvent.click(button(container, 'Use this set'));
        expect(get(customValidatorSet)).toBe(SET);
        expect(container.querySelector('.anchor-offer')).toBeNull();
    });

    it('writes nothing when the member declines', async () => {
        const container = await scanPay();
        await fireEvent.click(button(container, 'Not now'));
        expect(get(customValidatorSet)).toBe('');
        expect(container.querySelector('.anchor-offer')).toBeNull();
    });

    it('is not offered over a set the member declared', async () => {
        customValidatorSet.set('cd'.repeat(32));
        const container = await scanPay();
        expect(container.querySelector('.anchor-offer')).toBeNull();
        expect(get(customValidatorSet)).toBe('cd'.repeat(32));
    });

    it('does not overwrite a set declared while it was on screen', async () => {
        const container = await scanPay();
        customValidatorSet.set('cd'.repeat(32));
        await fireEvent.click(button(container, 'Use this set'));
        expect(get(customValidatorSet)).toBe('cd'.repeat(32));
    });

    describe('over a set the wallet already holds', () => {
        const OLD = ['a', 'b', 'c', 'd'].map((c) => ({ key: c.repeat(64), power: 1 }));
        const held = (confirmedAt: number) => {
            const anchor = setFingerprint(OLD);
            knownSet.set({ chain: CHAIN, fingerprint: anchor, set: OLD, confirmedAt, anchor });
            customValidatorSet.set(anchor);
        };

        it('is offered when that set is past the age limit, and accepting forgets it', async () => {
            held(Date.now() - SET_MAX_AGE_MS - 60_000);
            const container = await scanPay();
            expect(container.querySelector('.anchor-offer code')?.textContent).toBe(SET);
            expect(container.textContent).toContain('last confirmed more than a month ago');
            expect(get(customValidatorSet)).toBe(setFingerprint(OLD));
            await fireEvent.click(button(container, 'Use this set'));
            expect(get(customValidatorSet)).toBe(SET);
            expect(get(knownSet)).toBeNull();
        });

        it('is not offered while that set is usable', async () => {
            held(Date.now() - 60_000);
            const container = await scanPay();
            expect(container.querySelector('.anchor-offer')).toBeNull();
            expect(get(customValidatorSet)).toBe(setFingerprint(OLD));
            expect(get(knownSet)?.fingerprint).toBe(setFingerprint(OLD));
        });
    });
});
