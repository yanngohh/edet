/**
 * **A request to move an IOU's date shows whom it is with, how much and the
 * date it stands at**, beneath its one line, before anything is signed: the
 * line names the contract and the new date and nothing else, and the
 * co-signer is the party who did not start it.
 *
 * Mutations that bite: drop `ExtendTerms` from either card (the terms read
 * nothing); read the row off anything but the request's contract id (the other
 * contract's amount shows).
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';
import { writable } from 'svelte/store';

import en from '../../locales/en.json';

vi.mock('../../lib/confirm', async (orig) => ({
    ...(await orig<typeof import('../../lib/confirm')>()),
    confirmMember: vi.fn(async () => 'confirmed'),
    confirmIdentity: vi.fn(async () => 'confirmed'),
}));

vi.mock('../../lib/actors', async (orig) => {
    const { writable } = await import('svelte/store');
    return {
        ...(await orig<typeof import('../../lib/actors')>()),
        currentActorId: writable<number | null>(2),
        pendingIdentity: writable<Uint8Array | null>(null),
    };
});

const submit = vi.hoisted(() => ({
    signPending: vi.fn(async () => true),
    declinePending: vi.fn(async () => true),
    checkPending: vi.fn(async () => ({ ok: true })),
    envelopeRefusal: vi.fn(() => null),
    pendingCoverage: vi.fn(() => 'covers'),
}));
vi.mock('../../lib/submit', async (orig) => ({ ...(await orig<typeof import('../../lib/submit')>()), ...submit }));

import Requests from '../requests/Requests.svelte';
import { asMember, type ContractView, type PendingEntryView } from '../../lib/api';
import { currentActorId } from '../../lib/actors';
import { contractsList, myMember, networkView, pendingView } from '../../lib/node';

const row = (id: number, over: Partial<ContractView> = {}): ContractView => ({
    id,
    debtor: 2,
    creditor: 5,
    outstanding: 30,
    original: 30,
    status: 'active',
    maturity_epoch: 100,
    created_epoch: 10,
    accepted_epoch: 10,
    owed: 'creditor',
    community_part: 0,
    creditor_part: 30,
    in_kind: 30,
    covered: false,
    uncovered: 30,
    ...over,
});

const extend = (contract: number, over: Partial<PendingEntryView> = {}): PendingEntryView =>
    ({
        digest: 'cd'.repeat(32),
        tx: { Extend: { contract, new_maturity_epoch: 130 } },
        nonce: [1],
        not_after_epoch: 400,
        required: [asMember(2), asMember(5)],
        min_sigs: 2,
        initiator: 5,
        created_secs: 1,
        signed_by: [asMember(5)],
        ...over,
    }) as PendingEntryView;

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    for (const fn of Object.values(submit)) fn.mockClear();
    (currentActorId as ReturnType<typeof writable<number | null>>).set(2);
    networkView.set({ chain_id: 'edet-test', epoch: 60, dust: 0.01, epoch_secs: 86_400 } as never);
    myMember.set({ id: 2, owes: [], owed: [] } as never);
    contractsList.set([row(7), row(8, { outstanding: 999, original: 999 })]);
});

afterEach(() => {
    pendingView.set(null);
    contractsList.set([]);
});

describe('a request to extend an IOU', () => {
    it('shows the amount and the date of the row it names, beneath the one line, to the party who has to sign', async () => {
        pendingView.set({ awaiting_me: [extend(7)], mine: [] } as never);
        const { container } = render(Requests);
        const text = container.textContent ?? '';
        expect(text).toContain('Extend contract #7 to');
        expect(text).toContain('30.00');
        expect(text).not.toContain('999.00');
        expect(text).toContain('40 days left');
        const sign = [...container.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Sign') as HTMLButtonElement;
        await fireEvent.click(sign);
        await vi.waitFor(() => expect(submit.signPending).toHaveBeenCalledTimes(1));
        // No seller is paid, so no seller's naming is asked: a plain `false`
        // here is refused at the signature and the extension can never be signed.
        expect(submit.signPending).toHaveBeenCalledWith(expect.anything(), undefined);
    });

    it('shows the same to the party who started it, while it waits', () => {
        (currentActorId as ReturnType<typeof writable<number | null>>).set(5);
        myMember.set({ id: 5, owes: [], owed: [] } as never);
        pendingView.set({ awaiting_me: [], mine: [extend(7, { signed_by: [asMember(5)] })] } as never);
        const { container } = render(Requests);
        const text = container.textContent ?? '';
        expect(text).toContain('Extend contract #7 to');
        expect(text).toContain('30.00');
        expect(text).toContain('Withdraw');
    });

    it('shows no terms for a contract this device does not hold, and still shows the line', () => {
        pendingView.set({ awaiting_me: [extend(42)], mine: [] } as never);
        const { container } = render(Requests);
        const text = container.textContent ?? '';
        expect(text).toContain('Extend contract #42 to');
        expect(text).not.toContain('days left');
    });
});
