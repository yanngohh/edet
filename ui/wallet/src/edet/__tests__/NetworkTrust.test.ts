/**
 * **A validator set past the age limit is re-anchored from Network.** The
 * network status offers "Re-check the validators" over a stale set when a
 * fingerprint is declared; the member is shown the declared fingerprint first
 * (`AnchorOffer`), and the stale set is forgotten only when they accept, so
 * the next round adopts the set a node serves under the declaration.
 *
 * **Re-checking looks first and forgets after**: where no node serves the
 * declared fingerprint (the set moved by signatures since it was declared) the
 * set held stays and the member is told in one line.
 *
 * Mutation that bites: let accepting leave the known set in place (drop
 * `recheckValidatorSet` from the accept handler) and the third case finds the
 * stale set still held; show the button without the confirmation and the
 * second case finds the set gone before anybody was asked; forget the set
 * ahead of the nodes' answers (`knownSet.set(null)` before the search in
 * `recheckValidators`) and the fourth case finds no set held.
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';
import { get } from 'svelte/store';

vi.mock('../../lib/node', async (orig) => ({
    ...(await orig<typeof import('../../lib/node')>()),
    refresh: vi.fn(async () => {}),
}));

import NetworkTrust from '../network/NetworkTrust.svelte';
import { customChainId, customNodeUrl, customValidatorSet, networkId, networkView, refresh } from '../../lib/node';
import { knownSet, SET_MAX_AGE_MS } from '../../lib/vouch';
import { setFingerprint } from '../../lib/attest';

const CHAIN = 'edet-test';
const OLD = ['a', 'b', 'c', 'd'].map((c) => ({ key: c.repeat(64), power: 1 }));
/** d rotated its key to e. */
const MOVED = ['a', 'b', 'c', 'e'].map((c) => ({ key: c.repeat(64), power: 1 }));
const ANCHOR = setFingerprint(OLD);

/** The one declared node, serving `set` under its `/network`. */
const serving = (set: typeof OLD) =>
    vi.stubGlobal(
        'fetch',
        vi.fn(async () => {
            const bytes = new TextEncoder().encode(JSON.stringify({ chain_id: CHAIN, validator_set: set }));
            return {
                ok: true,
                status: 200,
                headers: new Headers(),
                arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
            } as unknown as Response;
        }),
    );
const settle = async () => {
    for (let i = 0; i < 10; i++) await new Promise((r) => setTimeout(r, 0));
};

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    networkId.set('custom');
    customChainId.set(CHAIN);
    customNodeUrl.set('http://n1.test');
    customValidatorSet.set(ANCHOR);
    networkView.set({ chain_id: CHAIN } as any);
    knownSet.set({ chain: CHAIN, fingerprint: ANCHOR, set: OLD, confirmedAt: Date.now() - SET_MAX_AGE_MS - 60_000, anchor: ANCHOR });
});

afterEach(() => vi.unstubAllGlobals());

const button = (container: HTMLElement, text: string) =>
    [...container.querySelectorAll('button')].find((b) => b.textContent?.trim() === text) as HTMLButtonElement | undefined;

describe('a stale validator set under Network', () => {
    it('offers to re-check the validators', () => {
        const { container } = render(NetworkTrust);
        expect(button(container, 'Re-check the validators')).toBeDefined();
    });

    it('shows the declared fingerprint and forgets nothing until the member accepts', async () => {
        const { container } = render(NetworkTrust);
        await fireEvent.click(button(container, 'Re-check the validators')!);
        expect(container.querySelector('.anchor-offer code')?.textContent).toBe(ANCHOR);
        expect(get(knownSet)?.fingerprint).toBe(ANCHOR);
        await fireEvent.click(button(container, 'Not now')!);
        expect(container.querySelector('.anchor-offer')).toBeNull();
        expect(get(knownSet)?.fingerprint).toBe(ANCHOR);
    });

    it('replaces the stale set on accepting when a node serves the declaration', async () => {
        knownSet.set({ chain: CHAIN, fingerprint: setFingerprint(MOVED), set: MOVED, confirmedAt: Date.now() - SET_MAX_AGE_MS - 60_000, anchor: ANCHOR });
        serving(OLD);
        const { container } = render(NetworkTrust);
        await fireEvent.click(button(container, 'Re-check the validators')!);
        await fireEvent.click(button(container, 'Re-check')!);
        await settle();
        expect(get(knownSet)?.fingerprint).toBe(ANCHOR);
        expect(get(knownSet)?.confirmedAt).toBeGreaterThan(Date.now() - 60_000);
        expect(get(customValidatorSet)).toBe(ANCHOR);
        expect(refresh).toHaveBeenCalled();
    });

    it('changes nothing and says so when no node serves the declared fingerprint', async () => {
        const held = { chain: CHAIN, fingerprint: setFingerprint(MOVED), set: MOVED, confirmedAt: Date.now() - SET_MAX_AGE_MS - 60_000, anchor: ANCHOR };
        knownSet.set(held);
        serving(MOVED);
        const { container } = render(NetworkTrust);
        await fireEvent.click(button(container, 'Re-check the validators')!);
        await fireEvent.click(button(container, 'Re-check')!);
        await settle();
        expect(get(knownSet)).toEqual(held);
        expect(container.textContent).toContain('No node serves the fingerprint you declared, so nothing was changed.');
        expect(button(container, 'Re-check the validators')).toBeDefined();
    });

    it('is not offered while the set is usable, or where no fingerprint is declared', () => {
        knownSet.set({ chain: CHAIN, fingerprint: ANCHOR, set: OLD, confirmedAt: Date.now() - 60_000, anchor: ANCHOR });
        expect(button(render(NetworkTrust).container, 'Re-check the validators')).toBeUndefined();
        knownSet.set({ chain: CHAIN, fingerprint: ANCHOR, set: OLD, confirmedAt: Date.now() - SET_MAX_AGE_MS - 60_000, anchor: ANCHOR });
        customValidatorSet.set('');
        expect(button(render(NetworkTrust).container, 'Re-check the validators')).toBeUndefined();
    });
});
