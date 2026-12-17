/**
 * **A scanned code from a member in default says so** (`lib/inDefault.ts`):
 * the buyer named by its key is a member already, and its open default is
 * read off its row, in the request card's words. A code from a key with no
 * account, and one from a member with none, say nothing of it.
 *
 * Mutation that bites: drop the `DefaultNote` from `ScannedOfferCard` (the
 * member in default reads nothing).
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render } from '@testing-library/svelte';
import { get } from 'svelte/store';

import en from '../../locales/en.json';

vi.mock('../../lib/confirm', async (orig) => ({
    ...(await orig<typeof import('../../lib/confirm')>()),
    confirmMember: vi.fn(async () => 'confirmed'),
}));
vi.mock('../../lib/submit', async (orig) => ({
    ...(await orig<typeof import('../../lib/submit')>()),
    checkOffer: vi.fn(async () => ({ ok: true })),
    acceptOffer: vi.fn(async () => true),
}));
vi.mock('../../lib/actors', async (orig) => {
    const { writable } = await import('svelte/store');
    return { ...(await orig<typeof import('../../lib/actors')>()), currentActorId: writable<number | null>(1) };
});

import ScannedOfferCard from '../ScannedOfferCard.svelte';
import { asKey, asMember, type ContractView, type MemberSummary } from '../../lib/api';
import { memberName } from '../../lib/display';
import { epochDate } from '../../lib/epoch';
import { contractsList, membersList, myMember, networkView, paramsView } from '../../lib/node';
import type { VerifiedOffer } from '../../lib/offer';

const KEY = 'bb'.repeat(32);

const verified = (): VerifiedOffer => {
    const buyer = asKey(Array(32).fill(0xbb));
    const tx = { Sale: { seller: asMember(1), buyer, amount: 30, maturity_epochs: 30, arb: null } };
    return {
        offer: {
            chainId: 'edet-test',
            seller: asMember(1),
            buyerKeyHex: KEY,
            amount: 30,
            maturityEpochs: 30,
            arb: null,
            nonce: Array(16).fill(0),
            notAfterEpoch: 120,
            signature: Array(64).fill(0),
        },
        tx: tx as never,
        digestHex: 'cd'.repeat(32),
        buyer,
        me: asMember(1),
    };
};

const member = (id: number, over: Partial<MemberSummary> = {}): MemberSummary => ({
    id,
    address: `0x${String(id).repeat(40)}`,
    keys: [id === 2 ? KEY : 'aa'.repeat(32)],
    status: 'active',
    capacity: 4950,
    backing: 5000,
    debt: 50,
    balance: 0,
    open_default: 0,
    d_in: 80,
    d_out: 80,
    ...over,
});

const unpaid = (id: number, outstanding: number, maturity_epoch: number): ContractView => ({
    id,
    debtor: 2,
    creditor: 1,
    outstanding,
    original: outstanding,
    status: 'expired',
    maturity_epoch,
    created_epoch: 0,
    accepted_epoch: 0,
    owed: 'creditor',
    community_part: 0,
    creditor_part: outstanding,
    in_kind: outstanding,
    covered: false,
    uncovered: outstanding,
});

const shown = () => render(ScannedOfferCard, { props: { verified: verified() } }).container.textContent ?? '';

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    networkView.set({ chain_id: 'edet-test', epoch: 100, dust: 0.01, epoch_secs: 86_400, cover_horizon_epochs: 365 } as never);
    paramsView.set({ governed: [] } as never);
    myMember.set({ id: 1, owes: [], owed: [], debt: 0, balance: 0, is_validator: false } as never);
    contractsList.set([]);
});

afterEach(() => {
    membersList.set([]);
    contractsList.set([]);
    myMember.set(null);
});

describe('a scanned code', () => {
    it('from a member in default says the default, and the day where this device holds all of it', () => {
        membersList.set([member(1), member(2, { open_default: 40 })]);
        contractsList.set([unpaid(5, 40, 70)]);
        expect(shown()).toContain(`${get(memberName)(2)} is in default: 40.00 unpaid since ${get(epochDate)(70)}.`);
    });

    it('from a member with no default, or from a key with no account, says nothing of one', () => {
        membersList.set([member(1), member(2)]);
        expect(shown()).not.toContain('is in default');
        membersList.set([member(1)]);
        expect(shown()).not.toContain('is in default');
    });
});
