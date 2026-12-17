/**
 * **The record says how many members are in default, among the accounts.**
 * One default is several contracts (the creditor's remnant, a piece per seed
 * member, their shares), so `/network` counts the MEMBERS in default, and the
 * line says that figure once, beside the accounts it is out of, and never
 * adds it to the contracts paid or open. A node that serves no such count is
 * shown no line rather than a zero.
 *
 * The accounts are the members that have not left: `/network`'s active ones
 * and the suspended ones `/members` lists, never a member that exited.
 *
 * Mutations that bite: read an absent `members_in_default` as zero (the line
 * shows); leave the members in default out of the test for an empty record
 * (a default with nothing paid or open reads "no contract yet"); pick
 * `recordOne` at no contract paid as at one; count `/network`'s `members`
 * (the four who left are counted); leave the suspended out (one is missed).
 */
import { beforeAll, beforeEach, describe, expect, it } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render } from '@testing-library/svelte';

import Community from '../community/Community.svelte';
import { currentActorId } from '../../lib/actors';
import { membersList, myMember, networkView } from '../../lib/node';
import type { MemberSummary } from '../../lib/api';
import en from '../../locales/en.json';

beforeAll(() => {
    addMessages('en', en as any);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    currentActorId.set(null);
    myMember.set(null);
    membersList.set([]);
});

function line(record: Record<string, number>): string | null {
    networkView.set({ epoch: 20, chain_id: 'edet-test', dust: 0.01, ...record } as any);
    const { container } = render(Community);
    return container.querySelector('p.record')?.textContent?.trim() ?? null;
}

describe('the community record', () => {
    it('says the members in default among the accounts, and the contracts apart', () => {
        expect(
            line({ members: 12, active_members: 12, members_in_default: 3, contracts_paid: 7, contracts_cured: 2, contracts_open: 4 }),
        ).toBe('12 accounts, 3 of them in default · 7 contracts paid through edet, 2 of them late · 4 open');
    });

    it('says one contract paid in the singular', () => {
        expect(
            line({ members: 5, active_members: 5, members_in_default: 1, contracts_paid: 1, contracts_cured: 0, contracts_open: 0 }),
        ).toBe('5 accounts, 1 of them in default · 1 contract paid through edet, 0 late · 0 open');
    });

    it('says nothing has gone through while nothing is paid, open or in default', () => {
        expect(
            line({ members: 4, active_members: 4, members_in_default: 0, contracts_paid: 0, contracts_cured: 0, contracts_open: 0 }),
        ).toBe('4 accounts · no contract through edet yet');
    });

    it('shows a default with nothing paid or open', () => {
        expect(
            line({ members: 4, active_members: 4, members_in_default: 1, contracts_paid: 0, contracts_cured: 0, contracts_open: 0 }),
        ).toBe('4 accounts, 1 of them in default · 0 contracts paid through edet, 0 of them late · 0 open');
    });

    it('shows no line where the node serves no count of members in default', () => {
        expect(line({ members: 4, active_members: 4, contracts_paid: 2, contracts_cured: 0, contracts_open: 1 })).toBeNull();
    });

    it('counts the members that have not left, the suspended among them, and none that exited', () => {
        const row = (id: number, status: MemberSummary['status']) =>
            ({ id, address: `0x${String(id).repeat(40)}`, status, debt: 0, balance: 0 }) as MemberSummary;
        membersList.set([
            ...[1, 2, 3, 4].map((id) => row(id, 'active')),
            row(5, 'suspended'),
            ...[6, 7, 8, 9].map((id) => row(id, 'exited')),
        ]);
        expect(
            line({ members: 9, active_members: 4, members_in_default: 1, contracts_paid: 3, contracts_cured: 0, contracts_open: 2 }),
        ).toBe('5 accounts, 1 of them in default · 3 contracts paid through edet, 0 of them late · 2 open');
    });
});
