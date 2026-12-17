/**
 * **The drawer says the chain this device declares and the protocol the node
 * speaks beside the app's version**, "0.8.1 · protocol 11 · edet-dev", and the stamp is a figure like any other: confirmed
 * by the validators (`confirm.ts`, `protocol`) and marked where it is not, or
 * where they signed another. Nothing is said of it while no network answers.
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render } from '@testing-library/svelte';
import { tick } from 'svelte';

vi.mock('../../lib/node', async () => {
    const { writable } = await import('svelte/store');
    return {
        networkView: writable(null),
        nodeUp: writable(true),
        unconfirmedCause: writable(null),
        networkId: writable('local'),
        customChainId: writable(''),
    };
});
vi.mock('../../lib/confirm', () => ({ confirmPublic: vi.fn(async () => 'confirmed') }));

import ProtocolStamp from '../ProtocolStamp.svelte';
import { customChainId, networkId, networkView, nodeUp } from '../../lib/node';
import { confirmPublic } from '../../lib/confirm';
import en from '../../locales/en.json';

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    vi.mocked(confirmPublic).mockClear();
    vi.mocked(confirmPublic).mockResolvedValue('confirmed');
    (networkView as any).set(null);
    (nodeUp as any).set(true);
    (networkId as any).set('local');
    (customChainId as any).set('');
});

async function shown(): Promise<string> {
    const { container } = render(ProtocolStamp, { props: { version: '0.8.1' } });
    // The confirmation resolves after the first render.
    await tick();
    await Promise.resolve();
    await tick();
    return container.textContent?.replace(/\s+/g, ' ').trim() ?? '';
}

describe('the drawer stamp', () => {
    it('shows the version and the protocol, unmarked once the validators signed it', async () => {
        (networkView as any).set({ chain_id: 'edet-dev', protocol: 11 });
        expect(await shown()).toBe('0.8.1 · protocol 11 · edet-dev');
        expect(confirmPublic).toHaveBeenCalledWith('protocol', { chain_id: 'edet-dev', protocol: 11 });
    });

    it('marks a stamp the validators did not confirm, or contradicted', async () => {
        (networkView as any).set({ chain_id: 'edet-dev', protocol: 11 });
        vi.mocked(confirmPublic).mockResolvedValue('unconfirmed');
        expect(await shown()).toBe('0.8.1 · protocol 11 · edet-dev Not confirmed by the validators');
        vi.mocked(confirmPublic).mockResolvedValue('contradicted');
        expect(await shown()).toContain('edet-dev ⚠ The validators signed different figures');
    });

    it('says nothing of the protocol while no network answers, the declared chain still named', async () => {
        expect(await shown()).toBe('0.8.1 · edet-dev');
        (networkView as any).set({ chain_id: 'edet-dev', protocol: 11 });
        (nodeUp as any).set(false);
        expect(await shown()).toBe('0.8.1 · edet-dev');
        // A node that predates the stamp serves none.
        (nodeUp as any).set(true);
        (networkView as any).set({ chain_id: 'edet-dev' });
        expect(await shown()).toBe('0.8.1 · edet-dev');
        expect(confirmPublic).not.toHaveBeenCalled();
    });

    it('names the custom chain the member typed, and the node’s own only while nothing is declared', async () => {
        (networkId as any).set('custom');
        (customChainId as any).set('edet-lan-c');
        (networkView as any).set({ chain_id: 'edet-lan-c', protocol: 13 });
        expect(await shown()).toBe('0.8.1 · protocol 13 · edet-lan-c');
        (customChainId as any).set('');
        expect(await shown()).toBe('0.8.1 · protocol 13 · edet-lan-c');
        (networkView as any).set(null);
        expect(await shown()).toBe('0.8.1');
    });
});
