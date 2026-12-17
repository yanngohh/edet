/**
 * **Network status says who holds the voting power, and how much.** The set
 * `/network` serves is keys and powers; each validator is shown with its power
 * and its share, named by the member whose own row the validators confirm
 * holds that key, and as a key where no confirmed row names it.
 *
 * Mutations that bite: drop the powers from the screen (the chips alone
 * again), or name a key from a row nobody confirmed.
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render, waitFor } from '@testing-library/svelte';

vi.mock('../../lib/vouch', async (orig) => ({
    ...(await orig<typeof import('../../lib/vouch')>()),
    confirmedRead: vi.fn(),
}));
vi.mock('../../lib/confirm', async (orig) => ({
    ...(await orig<typeof import('../../lib/confirm')>()),
    confirmPublic: vi.fn(async () => 'confirmed'),
}));

import NetworkStatus from '../network/NetworkStatus.svelte';
import * as vouch from '../../lib/vouch';
import { networkView } from '../../lib/node';
import { forgetValidatorNames } from '../../lib/validators';
import en from '../../locales/en.json';

const read = vi.mocked(vouch.confirmedRead);
const A = 'a1'.repeat(32);
const B = 'b2'.repeat(32);

beforeAll(() => {
    addMessages('en', en as any);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    read.mockReset();
    forgetValidatorNames();
});

describe('Network status', () => {
    it('shows each validator with its power and share, named where the validators confirm its row', async () => {
        read.mockImplementation(((_nodes: string[], path: string, _chain: string, pick: (b: any) => unknown) =>
            Promise.resolve(path === '/member/2' ? pick({ id: 2, consensus_key: A }) : null)) as any);
        networkView.set({
            chain_id: 'edet-test',
            height: 10,
            epoch: 3,
            members: 4,
            active_members: 4,
            validators: [2, 3],
            validator_set: [
                { key: A, power: 3 },
                { key: B, power: 1 },
            ],
            validator_set_fingerprint: 'cd'.repeat(32),
            covered_credit: 0,
            external_seed: 0,
            utilisation: 0,
            uncovered_obligations: 0,
            mempool: 0,
            state_hash: 'ee'.repeat(32),
        } as any);
        const { container } = render(NetworkStatus);
        await waitFor(() => expect(container.querySelectorAll('.validator-powers li')).toHaveLength(2));
        await waitFor(() => expect(container.querySelector('.validator-powers li code')?.textContent).toBe(`${B.slice(0, 12)}…`));
        const rows = [...container.querySelectorAll('.validator-powers li')].map((li) => li.textContent?.replace(/\s+/g, ' ').trim());
        expect(rows[0]).toMatch(/power 3, 75(\.0)?% of the power$/);
        expect(rows[0]).not.toContain(A.slice(0, 12));
        expect(rows[1]).toBe(`${B.slice(0, 12)}… power 1, 25.0% of the power`);
        expect(read.mock.calls.map((c) => c[1]).sort()).toEqual(['/member/2', '/member/3']);
    });
});
