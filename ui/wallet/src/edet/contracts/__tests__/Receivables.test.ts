/**
 * **A creditor can ask to move an IOU's date**, from the row it holds, and
 * only on a row the ledger would extend: live, and owing the community
 * nothing. The page is the one the debtor opens from its own list.
 *
 * Mutations that bite: drop `canExtend` from the row (the covered and default
 * cases read a button), or drop the `extending` branch (the opening case).
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';

vi.mock('../../../lib/confirm', async (orig) => ({
    ...(await orig<typeof import('../../../lib/confirm')>()),
    confirmMember: vi.fn(async () => 'confirmed'),
}));

import Receivables from '../Receivables.svelte';
import { currentActorId } from '../../../lib/actors';
import { contractsList, myMember, networkView } from '../../../lib/node';
import type { ContractView } from '../../../lib/api';
import en from '../../../locales/en.json';

const row = (id: number, over: Partial<ContractView> = {}): ContractView => ({
    id,
    debtor: 4,
    creditor: 0,
    outstanding: 10,
    original: 10,
    status: 'active',
    maturity_epoch: 130,
    created_epoch: 60,
    accepted_epoch: 60,
    owed: 'creditor',
    community_part: 0,
    creditor_part: 10,
    in_kind: 10,
    covered: false,
    uncovered: 10,
    ...over,
});

const named = (container: HTMLElement, label: string) =>
    [...container.querySelectorAll('button')].find((b) => b.textContent?.trim() === label);

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    currentActorId.set(0);
    networkView.set({ epoch: 100 } as never);
    myMember.set({ id: 0, owes: [], owed: [] } as never);
});

describe('the IOUs a member holds', () => {
    it('offers an extension on an IOU, and on no covered part and no default', () => {
        contractsList.set([
            row(3),
            row(4, { owed: 'purchase', community_part: 6, creditor_part: 4 }),
            row(5, { status: 'expired', maturity_epoch: 90 }),
        ]);
        const { container } = render(Receivables);
        expect([...container.querySelectorAll('button')].filter((b) => b.textContent?.trim() === 'Extend')).toHaveLength(1);
    });

    it('offers none before the ledger’s day is known', () => {
        networkView.set(null as never);
        contractsList.set([row(3)]);
        const { container } = render(Receivables);
        expect(named(container, 'Extend')).toBeUndefined();
    });

    it('opens the page for that row, and Cancel comes back to the list', async () => {
        contractsList.set([row(3)]);
        const { container } = render(Receivables);
        await fireEvent.click(named(container, 'Extend')!);
        expect(container.textContent).toContain('Extend contract #3');
        expect(container.textContent).not.toContain('What members owe you');
        await fireEvent.click(named(container, 'Cancel')!);
        expect(container.textContent).toContain('What members owe you');
    });
});
