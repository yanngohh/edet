/**
 * **Each explanation once.** A member with three defaults read "what you are
 * paid still pays it down, and paid in full the default is cured" six times
 * on a phone screen: on every row of the falling-due block and under every
 * card. The block now says "past due", and a row's line is shown the first
 * time the list says it.
 *
 * Mutation that bites: show `hints[i]` under every card, or put the cure
 * sentence back into `myContracts.duePast`, and the count below is wrong.
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';

vi.mock('../../../lib/confirm', async (orig) => ({
    ...(await orig<typeof import('../../../lib/confirm')>()),
    confirmMember: vi.fn(async () => 'confirmed'),
}));

import MyContracts from '../MyContracts.svelte';
import { currentActorId } from '../../../lib/actors';
import { contractsList, membersList, myMember, networkView } from '../../../lib/node';
import { dueNow } from '../../../lib/due';
import type { ContractView } from '../../../lib/api';
import en from '../../../locales/en.json';

const row = (id: number, over: Partial<ContractView> = {}): ContractView => ({
    id,
    debtor: 4,
    creditor: 0,
    outstanding: 10,
    original: 10,
    status: 'expired',
    maturity_epoch: 90,
    created_epoch: 60,
    accepted_epoch: 60,
    owed: 'creditor',
    community_part: 0,
    creditor_part: 10,
    in_kind: 10,
    covered: true,
    uncovered: 0,
    ...over,
});

const count = (text: string, needle: string) => text.split(needle).length - 1;

beforeAll(() => {
    addMessages('en', en as any);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    currentActorId.set(4);
    networkView.set({ epoch: 100 } as any);
    myMember.set({ id: 4, owes: [], owed: [] } as any);
    membersList.set([]);
});

describe('My Contracts', () => {
    it('says what a default means once, however many rows are in default', () => {
        const rows = [row(4, { outstanding: 48.8 }), row(0, { outstanding: 1.5 }), row(9, { outstanding: 10.05 })];
        contractsList.set(rows);
        dueNow.set(rows.map((c) => ({ contract: c, state: 'past' as const, left: c.maturity_epoch - 100 })));
        const { container } = render(MyContracts);
        const text = container.textContent ?? '';
        expect(count(text, 'paying it in full cures the default')).toBe(1);
        expect(count(text, 'paid in full the default is cured')).toBe(0);
        expect(count(text, 'past due')).toBe(3);
    });

    it('says how a debt is paid down once over several open rows, and a different line where it differs', () => {
        const rows = [
            row(7, { status: 'active', maturity_epoch: 130, owed: 'purchase', community_part: 10, creditor_part: 0 }),
            row(8, { status: 'active', maturity_epoch: 131, owed: 'purchase', community_part: 10, creditor_part: 0 }),
            row(3, { outstanding: 5 }),
        ];
        contractsList.set(rows);
        dueNow.set([]);
        const { container } = render(MyContracts);
        const text = container.textContent ?? '';
        expect(count(text, 'Paid down by what you are paid, your earliest-due debts first.')).toBe(1);
        expect(count(text, 'paying it in full cures the default')).toBe(1);
    });

    it('counts one closed contract in the singular', () => {
        contractsList.set([row(5, { status: 'settled', outstanding: 0 }), row(6, { status: 'active', maturity_epoch: 130 })]);
        dueNow.set([]);
        const { container } = render(MyContracts);
        expect(container.textContent).toContain('Show 1 closed contract');
        expect(container.textContent).not.toContain('1 closed contracts');
    });
});

/**
 * **A debtor can ask to move an IOU's date**, from the row, and only on a row
 * the ledger would extend: live, and owing the community nothing. The page it
 * opens is the one the creditor's side opens too (`ExtendContract.svelte`).
 *
 * Mutation that bites: offer the button on every open row (the covered,
 * carried and default cases), drop the `extending` branch (the opening case),
 * or pass no status of the creditor (the departed creditor's case).
 */
describe('extending an IOU', () => {
    const named = (container: HTMLElement, label: string) =>
        [...container.querySelectorAll('button')].find((b) => b.textContent?.trim() === label);

    it('offers it on an IOU, and on no covered row, no row carried over and no row in default', () => {
        contractsList.set([
            row(3, { status: 'active', maturity_epoch: 130, covered: false, uncovered: 10 }),
            row(4, { status: 'active', maturity_epoch: 131, owed: 'purchase', community_part: 10, creditor_part: 0 }),
            row(5, { status: 'expired' }),
            // Owed to the member that carried it over, and still covered.
            row(6, { status: 'active', maturity_epoch: 132 }),
        ]);
        dueNow.set([]);
        const { container } = render(MyContracts);
        expect([...container.querySelectorAll('button')].filter((b) => b.textContent?.trim() === 'Extend')).toHaveLength(1);
    });

    it('offers none on an IOU whose creditor has left, and says why on the row', () => {
        contractsList.set([
            row(3, { status: 'active', maturity_epoch: 130, covered: false, uncovered: 10, creditor: 7 }),
            row(8, { status: 'active', maturity_epoch: 131, covered: false, uncovered: 10, creditor: 9 }),
        ]);
        membersList.set([
            { id: 7, address: null, status: 'exited' },
            { id: 9, address: null, status: 'active' },
        ] as any);
        dueNow.set([]);
        const { container } = render(MyContracts);
        expect([...container.querySelectorAll('button')].filter((b) => b.textContent?.trim() === 'Extend')).toHaveLength(1);
        expect(count(container.textContent ?? '', 'has left the community')).toBe(1);
    });

    it('opens the page for that row, and Cancel comes back to the list', async () => {
        contractsList.set([row(3, { status: 'active', maturity_epoch: 130, covered: false, uncovered: 10 })]);
        dueNow.set([]);
        const { container } = render(MyContracts);
        await fireEvent.click(named(container, 'Extend')!);
        expect(container.textContent).toContain('Extend contract #3');
        expect(container.textContent).not.toContain('Debts you owe');
        await fireEvent.click(named(container, 'Cancel')!);
        expect(container.textContent).toContain('Debts you owe');
    });
});
