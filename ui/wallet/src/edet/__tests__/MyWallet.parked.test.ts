/**
 * **A balance nobody spends is said once, with the way to its listing.**
 * A part of the member's own balance stamped at or before the epoch the
 * wallet knows has stood its window: the levy takes such parts before it
 * takes any balance in proportion (`sale::levy_legs`), and a balance parked
 * is what a listing is for. The note names the listing, impersonal, once; the
 * action opens the support circle, the one screen that lists beneficiaries.
 *
 * Mutations that bite: test `gone_epoch < epoch` (a part stamped today reads
 * young); show the note whatever `lists` says (a member already listing is
 * told to list); leave the stamp out (every balance is told).
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';
import { get } from 'svelte/store';

vi.mock('../../lib/confirm', async (orig) => ({
    ...(await orig<typeof import('../../lib/confirm')>()),
    confirmMember: vi.fn(async () => 'confirmed'),
}));

// jsdom draws no canvas; the pay code is not what is under test.
vi.mock('qrcode', async (orig) => {
    const real = ((await orig()) as { default: typeof import('qrcode') }).default;
    return { default: { ...real, toCanvas: vi.fn(async () => {}) } };
});

import MyWallet from '../wallet/MyWallet.svelte';
import { currentActorId } from '../../lib/actors';
import { myMember, networkView } from '../../lib/node';
import { SECTION, sectionRequest } from '../../lib/nav';
import type { MemberDetail } from '../../lib/api';
import en from '../../locales/en.json';

const NOTE =
    'Negative debt you will not spend can go to beneficiaries: it pays down what the members you list owe the community, and stakes them from you.';

const detail = (over: Partial<MemberDetail> = {}): MemberDetail =>
    ({
        id: 4,
        address: '0x' + '44'.repeat(20),
        keys: [],
        status: 'active',
        capacity: 100,
        debt: 0,
        balance: 120,
        joined_epoch: 0,
        is_validator: false,
        consensus_key: null,
        owes: [],
        owed: [],
        balance_parts: [
            { amount: 100, gone_epoch: 150 },
            { amount: 20, gone_epoch: 300 },
        ],
        beneficiaries: [],
        ...over,
    }) as MemberDetail;

const count = (text: string, needle: string) => text.split(needle).length - 1;

beforeAll(() => {
    addMessages('en', en as any);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    currentActorId.set(4);
    sectionRequest.set(null);
    networkView.set({ epoch: 200, chain_id: 'edet-test', dust: 0.01 } as any);
    myMember.set(detail());
});

describe('My Wallet, a balance that has stood its window', () => {
    it('says it can be listed, once, and opens the support circle from there', async () => {
        const { container, getByText } = render(MyWallet);
        const text = container.textContent ?? '';
        expect(count(text, NOTE)).toBe(1);
        await fireEvent.click(getByText('Open the support circle'));
        expect(get(sectionRequest)).toBe(SECTION.support);
    });

    it('says nothing while every part is still inside its window, or at the day a part comes to its stamp', () => {
        networkView.set({ epoch: 149, chain_id: 'edet-test', dust: 0.01 } as any);
        expect(render(MyWallet).container.textContent).not.toContain(NOTE);
    });

    it('counts a part stamped today as past its stamp', () => {
        networkView.set({ epoch: 150, chain_id: 'edet-test', dust: 0.01 } as any);
        expect(count(render(MyWallet).container.textContent ?? '', NOTE)).toBe(1);
    });

    it('says nothing to a member who already lists beneficiaries, nor of a debt', () => {
        myMember.set(detail({ beneficiaries: [{ member: 9, share: 0.5 }] }));
        expect(render(MyWallet).container.textContent).not.toContain(NOTE);
        myMember.set(detail({ debt: 40, balance: 0, balance_parts: [] }));
        expect(render(MyWallet).container.textContent).not.toContain(NOTE);
    });
});
