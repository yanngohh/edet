/**
 * **A device with no account does not record a purchase from a seller only the
 * node's page of members names.** The address input resolves a typed address
 * through the real lookup; with no held secret that is the page of members,
 * and on a network with a declared validator set the member found there is
 * `confirmed: false`, so the button that records the purchase stays disabled
 * and says why. Where no set is declared the node's word is every figure
 * there is, and the button enables.
 *
 * Mutation that bites: mark the members-page branch of `resolveCounterparty`
 * `confirmed: true` (the first case reads an enabled button).
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';
import { writable } from 'svelte/store';

import en from '../../locales/en.json';

const actor = vi.hoisted(() => ({ me: null as unknown, pending: null as unknown }));
vi.mock('../../lib/actors', async (orig) => {
    const { writable } = await import('svelte/store');
    actor.me = writable<number | null>(null);
    actor.pending = writable<Uint8Array | null>(null);
    return {
        ...(await orig<typeof import('../../lib/actors')>()),
        currentActorId: actor.me,
        pendingIdentity: actor.pending,
        heldSecret: () => null,
    };
});

import RecordTrade from '../transactions/RecordTrade.svelte';
import { customValidatorSet, membersList, networkId } from '../../lib/node';

const ADDR = `0x${'ab'.repeat(20)}`;

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    networkId.set('custom');
    membersList.set([{ id: 2, address: ADDR } as never]);
    (actor.me as ReturnType<typeof writable<number | null>>).set(null);
    (actor.pending as ReturnType<typeof writable<Uint8Array | null>>).set(Uint8Array.from({ length: 32 }, (_, i) => i + 1));
});

afterEach(() => {
    customValidatorSet.set('');
    membersList.set([]);
});

async function form() {
    const r = render(RecordTrade);
    await fireEvent.input(r.container.querySelector('.cell-amount input') as HTMLInputElement, { target: { value: '5' } });
    await fireEvent.input(r.container.querySelector('input:not([inputmode])') as HTMLInputElement, { target: { value: ADDR } });
    await vi.waitFor(() => expect(r.container.textContent).not.toContain('Looking up'));
    const record = () => [...r.container.querySelectorAll('button')].find((b) => b.textContent?.includes('Record purchase')) as HTMLButtonElement;
    return { ...r, record };
}

describe('a purchase typed by a device with no account', () => {
    it('cannot be recorded from a seller only the page of members names, where a validator set is declared', async () => {
        customValidatorSet.set('ab'.repeat(32));
        const { record, container } = await form();
        await vi.waitFor(() => expect(container.textContent).toContain('The validators have not named this seller'));
        expect(record().disabled).toBe(true);
    });

    it('is recorded from that seller where no validator set can ever confirm', async () => {
        customValidatorSet.set('');
        const { record } = await form();
        await vi.waitFor(() => expect(record().disabled).toBe(false));
    });
});
