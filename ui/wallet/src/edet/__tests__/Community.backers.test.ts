/**
 * **"Staked by" is said only where the node said who stakes.** The node
 * serves a member's `backers` to a member's signed read and leaves the field
 * out of an anonymous one: absent means not known for this read, never
 * nobody. A device that reads anonymously (no key, or a key with no row) must
 * not tell the member "Staked by 0" about someone the community backs.
 *
 * Mutation that bites: read an absent list as empty again
 * (`detail.backers ?? []`); the anonymous detail reads "Staked by 0".
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';
import { tick } from 'svelte';

const memberDetail = vi.fn();
vi.mock('../../lib/api', async (orig) => ({
    ...(await orig<typeof import('../../lib/api')>()),
    memberDetail: (...args: unknown[]) => memberDetail(...args),
}));
vi.mock('../../lib/confirm', async (orig) => ({
    ...(await orig<typeof import('../../lib/confirm')>()),
    confirmMember: vi.fn(async () => 'confirmed'),
}));

import Community from '../community/Community.svelte';
import { currentActorId } from '../../lib/actors';
import { membersList, myMember, networkView } from '../../lib/node';
import type { MemberDetail } from '../../lib/api';
import en from '../../locales/en.json';

const detail = (over: Partial<MemberDetail> = {}): MemberDetail =>
    ({
        id: 7,
        address: '0x' + '77'.repeat(20),
        status: 'active',
        debt: 0,
        balance: 0,
        joined_epoch: 3,
        is_validator: false,
        consensus_key: null,
        owes: [],
        owed: [],
        ...over,
    }) as MemberDetail;

beforeAll(() => {
    addMessages('en', en as any);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    memberDetail.mockReset();
    currentActorId.set(null);
    myMember.set(null);
    networkView.set({ epoch: 20, chain_id: 'edet-test', dust: 0.01 } as any);
    membersList.set([{ id: 7, address: '0x' + '77'.repeat(20), status: 'active', debt: 0, balance: 0 } as any]);
});

async function open(d: MemberDetail): Promise<string> {
    memberDetail.mockResolvedValue(d);
    const { container } = render(Community);
    const row = container.querySelector('button.member-main') as HTMLButtonElement;
    await fireEvent.click(row);
    await tick();
    await tick();
    expect(container.querySelector('.detail-grid'), 'the detail opened').not.toBeNull();
    return container.textContent ?? '';
}

describe('a member opened in Community', () => {
    it('says nothing of who stakes them on a read that did not carry the list', async () => {
        const text = await open(detail());
        expect(text).not.toContain('Staked by');
    });

    it('says how many stake them, and who, where the read carried the list', async () => {
        const text = await open(detail({ backers: [{ member: 2, amount: 64 }] }));
        expect(text).toContain('Staked by 1');
    });

    it('says nobody stakes them only where the list came back empty', async () => {
        const text = await open(detail({ backers: [] }));
        expect(text).toContain('Staked by 0');
    });
});
