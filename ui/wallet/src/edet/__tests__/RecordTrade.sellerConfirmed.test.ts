/**
 * **The form signs for a seller the validators named, and for nobody else.**
 * The address input's `confirmed` answer reaches the plan the form builds
 * (`tx.sale`, `composeOffer`), and the button that records the purchase is
 * disabled while it is false.
 *
 * Mutations that bite: drop `sellerConfirmed` from the `tx.sale` call (the
 * first case); drop `bind:confirmed` from the input (the confirmed case reads
 * a disabled button); drop `|| !sellerConfirmed` from the button's `disabled`
 * (the unconfirmed case reads an enabled one); drop `sellerConfirmed` from the
 * `composeOffer` fields (the keyed case).
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';
import { writable } from 'svelte/store';

import en from '../../locales/en.json';
import { stubAnswer } from './stubAnswer';

vi.mock('../../components/AddressInput.svelte', async () => ({
    default: (await import('./AddressInputStub.svelte')).default,
}));

const actor = vi.hoisted(() => ({ me: null as unknown, pending: null as unknown }));
vi.mock('../../lib/actors', async (orig) => {
    const { writable } = await import('svelte/store');
    actor.me = writable<number | null>(1);
    actor.pending = writable<Uint8Array | null>(null);
    return {
        ...(await orig<typeof import('../../lib/actors')>()),
        currentActorId: actor.me,
        pendingIdentity: actor.pending,
    };
});

const submit = vi.hoisted(() => ({
    send: vi.fn(async () => true),
    precheck: vi.fn(async () => ({ ok: true })),
    composeOffer: vi.fn(async () => null),
    openInvited: vi.fn(async () => 'refused'),
}));
vi.mock('../../lib/submit', async (orig) => ({ ...(await orig<typeof import('../../lib/submit')>()), ...submit }));

import RecordTrade from '../transactions/RecordTrade.svelte';
import { asKey, asMember, type TxPlan } from '../../lib/api';

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    submit.send.mockClear();
    submit.precheck.mockClear();
    submit.composeOffer.mockClear();
    (actor.me as ReturnType<typeof writable<number | null>>).set(1);
    (actor.pending as ReturnType<typeof writable<Uint8Array | null>>).set(null);
});

async function form(confirmed: boolean, party = asMember(7)) {
    stubAnswer.set({ value: 7, party, confirmed });
    const r = render(RecordTrade);
    const amount = r.container.querySelector('.cell-amount input') as HTMLInputElement;
    await fireEvent.input(amount, { target: { value: '5' } });
    const record = [...r.container.querySelectorAll('button')].find((b) => b.textContent?.includes('Record purchase')) as HTMLButtonElement;
    return { ...r, record };
}

describe('a purchase from a seller', () => {
    it('is signed with the plan marked confirmed when the validators named them', async () => {
        const { record } = await form(true);
        expect(record.disabled).toBe(false);
        await fireEvent.click(record);
        await vi.waitFor(() => expect(submit.send).toHaveBeenCalled());
        const plan = (submit.send.mock.calls[0] as unknown as [TxPlan])[0];
        expect(plan.sellerConfirmed).toBe(true);
    });

    it('cannot be recorded while only the node named them, and says why', async () => {
        const { record, container } = await form(false);
        expect(record.disabled).toBe(true);
        expect(container.textContent).toContain('The validators have not named this seller');
    });

    it('from a device with no account reaches the offer with the same mark', async () => {
        (actor.me as ReturnType<typeof writable<number | null>>).set(null);
        (actor.pending as ReturnType<typeof writable<Uint8Array | null>>).set(Uint8Array.from({ length: 32 }, (_, i) => i + 1));
        const { record } = await form(true, asKey(Array.from({ length: 32 }, () => 9)));
        expect(record.disabled).toBe(false);
        await fireEvent.click(record);
        await vi.waitFor(() => expect(submit.composeOffer).toHaveBeenCalled());
        const fields = (submit.composeOffer.mock.calls[0] as unknown as [{ sellerConfirmed?: boolean }])[0];
        expect(fields.sellerConfirmed).toBe(true);
    });
});
