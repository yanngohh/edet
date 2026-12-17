/**
 * Which network this device acts in, and what counts as having CHOSEN one.
 *
 * The distinction is the whole test. `networkId` is a svelte store that
 * persists on subscription, so merely importing this module writes its
 * default to storage — before any member has seen a wizard. A first-run gate
 * that asks "is a network stored?" is therefore answered `yes` on a device
 * that has never been asked, and the step never appears. It is a separate
 * flag for that reason, written only by the step's own Continue.
 *
 * That matters more here than for the other first-run steps: the network
 * decides which ledger a member's standing lives on, founding is
 * irreversible, and there is no merge. A member who is never asked has the
 * default chosen for them, permanently, without being told.
 */
import { get } from 'svelte/store';
import { beforeEach, describe, expect, it, vi } from 'vitest';

// Imported once, at collection, for the transform alone: `node.ts` pulls the
// client's whole store graph, and a graph imported cold inside a test spends
// that test's time limit on the box's load. The tests below still import it
// afresh after the reset, because the module reads storage when it is
// evaluated, and evaluating an already transformed graph is what is left.
import '../node';
import { resolveNodes } from '../networks';

beforeEach(() => {
    window.localStorage.clear();
    vi.resetModules();
});

describe('the first-run network gate', () => {
    // The timeout is explicit because what this awaits is a module IMPORT,
    // evaluated on a box that runs every other suite beside it. A gate that
    // goes red for how busy the machine is teaches a reader to ignore it.
    it('does not count the store\'s own default as a member\'s choice', { timeout: 30_000 }, async () => {
        const { networkId } = await import('../node');
        // Subscribing is what the app does; the default lands in storage.
        const stop = networkId.subscribe(() => {});
        stop();
        expect(window.localStorage.getItem('edet-network')).toBe('local');
        // ...and yet nobody has chosen anything. This is the flag App.svelte
        // reads, and it must still be unset.
        expect(window.localStorage.getItem('edet-network-chosen')).toBeNull();
    });
});

describe('the custom node list', () => {
    it('reads a list saved space-separated back one URL per line, as the field shows it', { timeout: 30_000 }, async () => {
        window.localStorage.setItem('edet-node', 'http://a:7001 http://b:7002,http://a:7001');
        const { customNodeUrl, networkId, networkNodes } = await import('../node');
        expect(get(customNodeUrl)).toBe('http://a:7001\nhttp://b:7002');
        networkId.set('custom');
        expect(get(networkNodes)).toEqual(['http://a:7001', 'http://b:7002']);
    });
});

describe('resolveNodes', () => {
    it('gives a named network its declared nodes and ignores the custom URL', () => {
        expect(resolveNodes('local', 'http://typed-earlier:9999')).toEqual(['http://localhost:7001']);
    });

    it('gives `custom` the typed URL, and nothing when it is empty', () => {
        expect(resolveNodes('custom', 'http://my-node:7001')).toEqual(['http://my-node:7001']);
        // No URL means no node — which the poll reports as unreachable rather
        // than fetching a relative path against the app's own origin.
        expect(resolveNodes('custom', '')).toEqual([]);
    });

    it('is empty for a network id that does not exist', () => {
        expect(resolveNodes('mainnet', '')).toEqual([]);
    });
});
