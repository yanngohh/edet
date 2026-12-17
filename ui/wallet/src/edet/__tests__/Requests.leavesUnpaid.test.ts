/**
 * **The seller reads, on the request it signs, what the sale leaves owed to
 * the community**, in the shape of the netting-order fixture: it owes the
 * community 200 due on day 30 and its buyer 400 by IOU due on day 40. A sale
 * of 250 to that buyer only nets (a request with no payment line, read by its
 * one summary), so the line stands alone under it; a sale of 450 nets 400 and
 * the buyer's negative debt pays 50, which pays 50 of the 200; a sale of 600
 * pays all of it, and nothing is said once the dry run shows it.
 *
 * Mutations that bite: drop the `onlyNets` line from `TradeTerms` (the 250
 * case reads nothing); pass no `unpaid` to the payment line (the 450 case
 * reads nothing); read the receipt as nothing where the dry run served it (the
 * 450 case reads 200, the 600 case a line).
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render } from '@testing-library/svelte';
import { get, writable } from 'svelte/store';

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
        currentActorId: writable<number | null>(1),
        pendingIdentity: writable<Uint8Array | null>(null),
    };
});

const submit = vi.hoisted(() => ({
    signPending: vi.fn(async () => true),
    declinePending: vi.fn(async () => true),
    checkPending: vi.fn(async (): Promise<Record<string, unknown>> => ({ ok: true })),
    envelopeRefusal: vi.fn(() => null),
    pendingCoverage: vi.fn(() => 'covers'),
}));
vi.mock('../../lib/submit', async (orig) => ({ ...(await orig<typeof import('../../lib/submit')>()), ...submit }));

import Requests from '../requests/Requests.svelte';
import { asMember, type ContractView, type PendingEntryView } from '../../lib/api';
import { currentActorId } from '../../lib/actors';
import { autoDecisions, type AutoDecision } from '../../lib/autosign';
import { epochDate } from '../../lib/epoch';
import { contractsList, membersList, myMember, networkView, pendingView } from '../../lib/node';

const SELLER = 1;
const BUYER = 2;

const row = (id: number, over: Partial<ContractView>): ContractView => ({
    id,
    debtor: SELLER,
    creditor: BUYER,
    outstanding: 0,
    original: 0,
    status: 'active',
    maturity_epoch: 30,
    created_epoch: 0,
    accepted_epoch: 0,
    owed: 'creditor',
    community_part: 0,
    creditor_part: 0,
    in_kind: 0,
    covered: false,
    uncovered: 0,
    ...over,
});
const covered = row(1, { owed: 'purchase', outstanding: 200, original: 200, community_part: 200, covered: true, maturity_epoch: 30 });
const iou = row(2, { outstanding: 400, original: 400, creditor_part: 400, in_kind: 400, uncovered: 400, maturity_epoch: 40 });

const request = (seller: number, buyer: number, amount: number, term: number): PendingEntryView =>
    ({
        digest: `${amount}`.padStart(64, '0'),
        tx: { Sale: { seller: asMember(seller), buyer: asMember(buyer), amount, maturity_epochs: term, arb: null } },
        nonce: [1],
        not_after_epoch: 400,
        required: [asMember(seller), asMember(buyer)],
        min_sigs: 2,
        initiator: buyer,
        created_secs: 1,
        signed_by: [asMember(buyer)],
    }) as PendingEntryView;

const shown = (e: PendingEntryView) => {
    pendingView.set({ awaiting_me: [e], mine: [] } as never);
    return render(Requests).container;
};
const day = (epoch: number) => get(epochDate)(epoch);

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    submit.checkPending.mockReset();
    submit.checkPending.mockImplementation(async () => ({ ok: true }));
    (currentActorId as ReturnType<typeof writable<number | null>>).set(SELLER);
    networkView.set({ chain_id: 'edet-test', epoch: 25, dust: 0.01, epoch_secs: 86_400, cover_horizon_epochs: 365 } as never);
    myMember.set({ id: SELLER, owes: [covered, iou], owed: [], debt: 600, balance: 0, beneficiaries: [] } as never);
    contractsList.set([covered, iou]);
    membersList.set([{ id: SELLER } as never, { id: BUYER, balance: 200, capacity: 0 } as never]);
});

afterEach(() => {
    pendingView.set(null);
    contractsList.set([]);
    membersList.set([]);
    myMember.set(null);
});

describe('a sale to the holder of the seller’s IOU, read by the seller', () => {
    it('that only nets says it leaves the 200 owed to the community unpaid', () => {
        const text = shown(request(SELLER, BUYER, 250, 0)).textContent ?? '';
        expect(text).toContain('You pay down 250.00 owed to');
        expect(text).toContain(`This sale leaves the 200.00 you owe the community, due ${day(30)}, unpaid.`);
    });

    it('that nets and is paid 50 says the 150 it leaves, under what nets', async () => {
        submit.checkPending.mockImplementation(async () => ({ ok: true, booked: { covered: 0, uncovered: 0 } }));
        const card = shown(request(SELLER, BUYER, 450, 30));
        await vi.waitFor(() => {
            const nets = [...card.querySelectorAll('li')].find((li) => li.textContent?.includes('400.00 pays down what you owe'));
            expect(nets?.nextElementSibling?.textContent?.trim()).toBe(
                `This sale leaves the 150.00 you owe the community, due ${day(30)}, unpaid.`,
            );
        });
    });

    it('that is paid enough to pay the 200 says nothing of it', async () => {
        submit.checkPending.mockImplementation(async () => ({ ok: true, booked: { covered: 0, uncovered: 0 } }));
        const card = shown(request(SELLER, BUYER, 600, 30));
        await vi.waitFor(() => expect(card.textContent).toContain('200.00 to your debts'));
        expect(card.textContent).not.toContain('you owe the community');
    });
});

/**
 * **A sale the rule signed says on its record line what it left owed to the
 * community** (`autosign.ts::signedLeftUnpaid`): the member read no card for
 * it. A decision recorded without the figure shows its line as before.
 *
 * Mutation that bites: drop the line from the "Decided by your rule" card.
 */
describe('the rule’s record of a sale it signed', () => {
    const decided = (over: Partial<AutoDecision>): AutoDecision => ({
        digest: 'ef'.repeat(32),
        band: 'accept',
        risk: 0,
        debtor: BUYER,
        repayment: true,
        tx: request(SELLER, BUYER, 250, 0).tx,
        at: 1,
        ...over,
    });
    afterEach(() => autoDecisions.set([]));

    it('says what it left unpaid, in the card’s words', () => {
        autoDecisions.set([decided({ unpaid: { amount: 200, due: 30, rows: 1, exact: true } })]);
        pendingView.set({ awaiting_me: [], mine: [] } as never);
        const auto = render(Requests).container.querySelector('.request-card.auto');
        expect(auto?.textContent).toContain('signed for you — it pays down what you owe them');
        expect(auto?.textContent).toContain(`This sale leaves the 200.00 you owe the community, due ${day(30)}, unpaid.`);
    });

    it('says nothing more on a decision recorded without it', () => {
        autoDecisions.set([decided({})]);
        pendingView.set({ awaiting_me: [], mine: [] } as never);
        const auto = render(Requests).container.querySelector('.request-card.auto');
        expect(auto?.textContent).toContain('signed for you');
        expect(auto?.textContent).not.toContain('you owe the community');
    });
});

describe('a sale read by its buyer', () => {
    it('says nothing of what the buyer owes the community', () => {
        (currentActorId as ReturnType<typeof writable<number | null>>).set(BUYER);
        const own = row(3, { debtor: BUYER, creditor: SELLER, owed: 'purchase', outstanding: 200, original: 200, community_part: 200, covered: true });
        const theirs = row(4, { debtor: SELLER, creditor: BUYER, outstanding: 400, original: 400, creditor_part: 400, in_kind: 400, maturity_epoch: 40 });
        myMember.set({ id: BUYER, owes: [own], owed: [theirs], debt: 200, balance: 0, beneficiaries: [] } as never);
        contractsList.set([own, theirs]);
        const text = shown(request(SELLER, BUYER, 250, 0)).textContent ?? '';
        expect(text).toContain('pays down 250.00 owed to you');
        expect(text).not.toContain('you owe the community');
    });
});
