/**
 * **A panel is named by the validators too.** The panel decides an award the
 * seller pays, so each arbiter address the buyer types resolves to a member
 * the validators named, or the offer is not signed. On a device with no
 * account the lookup reads the node's page of members, whose answer is a
 * member marked `confirmed: false`: the form says so and builds no offer.
 *
 * Mutation that bites: drop `|| !r.confirmed` from `resolveArbTerms` (the
 * first case reaches `composeOffer` with the unvouched arbiter).
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';
import { get, writable } from 'svelte/store';

import en from '../../locales/en.json';
import { errorStore } from '../../common/errorStore';
import { stubAnswer } from './stubAnswer';

vi.mock('../../components/AddressInput.svelte', async () => ({
    default: (await import('./AddressInputStub.svelte')).default,
}));

const actor = vi.hoisted(() => ({ me: null as unknown, pending: null as unknown }));
vi.mock('../../lib/actors', async (orig) => {
    const { writable } = await import('svelte/store');
    actor.me = writable<number | null>(null);
    actor.pending = writable<Uint8Array | null>(null);
    return {
        ...(await orig<typeof import('../../lib/actors')>()),
        currentActorId: actor.me,
        pendingIdentity: actor.pending,
    };
});

const lookup = vi.hoisted(() => vi.fn());
vi.mock('../../lib/resolve', async (orig) => ({
    ...(await orig<typeof import('../../lib/resolve')>()),
    resolveCounterparty: lookup,
}));

const submit = vi.hoisted(() => ({
    send: vi.fn(async () => true),
    precheck: vi.fn(async () => ({ ok: true })),
    composeOffer: vi.fn(async () => null),
    openInvited: vi.fn(async () => 'refused'),
}));
vi.mock('../../lib/submit', async (orig) => ({ ...(await orig<typeof import('../../lib/submit')>()), ...submit }));

import RecordTrade from '../transactions/RecordTrade.svelte';
import { asKey } from '../../lib/api';

const ARBITER = `0x${'cd'.repeat(20)}`;

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    lookup.mockReset();
    submit.composeOffer.mockClear();
    submit.send.mockClear();
    errorStore.clearErrors();
    (actor.me as ReturnType<typeof writable<number | null>>).set(null);
    (actor.pending as ReturnType<typeof writable<Uint8Array | null>>).set(Uint8Array.from({ length: 32 }, (_, i) => i + 1));
});

/** A keyed buyer, the seller named by key, a panel of the one address typed. */
async function formWithPanel() {
    stubAnswer.set({ value: null, party: asKey(Array.from({ length: 32 }, () => 9)), confirmed: true });
    const r = render(RecordTrade);
    await fireEvent.input(r.container.querySelector('.cell-amount input') as HTMLInputElement, { target: { value: '5' } });
    const toggle = [...r.container.querySelectorAll('label')].find((l) => l.textContent?.includes('arbitration panel'));
    await fireEvent.click(toggle?.parentElement?.querySelector('input[type=checkbox]') as HTMLInputElement);
    const arbiters = await vi.waitFor(() => {
        const t = r.container.querySelector('textarea');
        expect(t).not.toBeNull();
        return t as HTMLTextAreaElement;
    });
    await fireEvent.input(arbiters, { target: { value: ARBITER } });
    const record = [...r.container.querySelectorAll('button')].find((b) => b.textContent?.includes('Record purchase')) as HTMLButtonElement;
    return { ...r, record };
}

describe('an arbiter address typed into a purchase', () => {
    it('names the panel when the validators named the member', async () => {
        lookup.mockResolvedValue({ kind: 'member', member: 9, address: ARBITER, confirmed: true });
        const { record } = await formWithPanel();
        await fireEvent.click(record);
        await vi.waitFor(() => expect(submit.composeOffer).toHaveBeenCalled());
        const fields = (submit.composeOffer.mock.calls[0] as unknown as [{ arb: { arbiters: number[] } }])[0];
        expect(fields.arb.arbiters).toEqual([9]);
    });

    it('builds no offer while only the node\'s page of members named the member, and says why', async () => {
        lookup.mockResolvedValue({ kind: 'member', member: 9, address: ARBITER, confirmed: false });
        const { record } = await formWithPanel();
        await fireEvent.click(record);
        await vi.waitFor(() => expect(lookup).toHaveBeenCalledWith(ARBITER));
        await vi.waitFor(() => expect(get(errorStore).map((e) => e.message).join('\n')).toContain('have not named the arbiter address'));
        expect(submit.composeOffer).not.toHaveBeenCalled();
        expect(submit.send).not.toHaveBeenCalled();
    });
});
