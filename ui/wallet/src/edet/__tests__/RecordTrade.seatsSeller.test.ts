/**
 * **A member buying from a key with no account is told what it stands
 * behind before it signs**: the purchase opens the seller's account, and the
 * member stands behind the newcomer's first purchase, up to this purchase,
 * for one term (`Seat.stood`). Said for a seller named by key, and for no
 * seller that already holds an account.
 *
 * Mutation that bites: drop the `seatsSeller` branch beside the seating
 * notices; the member signs a guarantee it was never shown.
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

import RecordTrade from '../transactions/RecordTrade.svelte';
import { asKey, asMember, type Party } from '../../lib/api';

const CONSENT = 'you stand behind their first purchase, from anybody, up to this purchase';

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    (actor.me as ReturnType<typeof writable<number | null>>).set(1);
    (actor.pending as ReturnType<typeof writable<Uint8Array | null>>).set(null);
});

async function form(party: Party) {
    stubAnswer.set({ value: 'Member' in party ? party.Member : null, party, confirmed: true });
    const r = render(RecordTrade);
    const amount = r.container.querySelector('.cell-amount input') as HTMLInputElement;
    await fireEvent.input(amount, { target: { value: '5' } });
    return r;
}

describe('a purchase from a seller', () => {
    it('named by a key with no account says the buyer stands behind its first purchase', async () => {
        const { container } = await form(asKey(Array.from({ length: 32 }, () => 9)));
        await vi.waitFor(() => expect(container.textContent).toContain(CONSENT));
        expect(container.textContent).toContain('if they do not pay it, you owe the community what it covered');
    });

    it('holding an account says nothing of it', async () => {
        const { container } = await form(asMember(7));
        expect(container.textContent).not.toContain(CONSENT);
    });
});
