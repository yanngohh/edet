/**
 * **A request that would leave a member in default owing says so**, in its
 * own line, with what this device knows (`lib/inDefault.ts`): the amount as
 * served, and the day it has been unpaid since where the rows this device
 * holds are the whole of it; and the score's pill reads "in default" in place
 * of the figure. Nothing is said of a party that would not owe. The rule's
 * record of a decline on a default carries the same line.
 *
 * Mutations that bite: drop the `DefaultNote` from the request card (the
 * buyer's cases read nothing); read the line off the opposite party rather
 * than the one that would owe (the buyer reads its seller's default); read it
 * off a member's own sale only (the key asked to sell reads nothing); drop the
 * line from the "Decided by your rule" card (the record reads none).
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
import { asKey, asMember, type ContractView, type MemberSummary, type PendingEntryView } from '../../lib/api';
import { currentActorId, pendingIdentity } from '../../lib/actors';
import { derivePublicKey } from '../../lib/crypto';
import { autoDecisions, type AutoDecision } from '../../lib/autosign';
import { memberName } from '../../lib/display';
import { epochDate } from '../../lib/epoch';
import { contractsList, membersList, myMember, networkView, paramsView, pendingView } from '../../lib/node';

const SELLER = 1;
const BUYER = 2;

const member = (id: number, over: Partial<MemberSummary> = {}): MemberSummary => ({
    id,
    address: `0x${String(id).repeat(40)}`,
    keys: ['aa'.repeat(32)],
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

/** A row `debtor` left unpaid, owed to the other party. */
const unpaid = (id: number, debtor: number, outstanding: number, maturity_epoch: number): ContractView => ({
    id,
    debtor,
    creditor: debtor === BUYER ? SELLER : BUYER,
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

const request = (amount: number): PendingEntryView =>
    ({
        digest: `${amount}`.padStart(64, '0'),
        tx: { Sale: { seller: asMember(SELLER), buyer: asMember(BUYER), amount, maturity_epochs: 30, arb: null } },
        nonce: [1],
        not_after_epoch: 400,
        required: [asMember(SELLER), asMember(BUYER)],
        min_sigs: 2,
        initiator: BUYER,
        created_secs: 1,
        signed_by: [asMember(BUYER)],
    }) as PendingEntryView;

const card = (e: PendingEntryView) => {
    pendingView.set({ awaiting_me: [e], mine: [] } as never);
    return render(Requests).container.querySelector('.request-card') as HTMLElement;
};
const day = (epoch: number) => get(epochDate)(epoch);
const name = (id: number) => get(memberName)(id);
const as = (id: number) => (currentActorId as ReturnType<typeof writable<number | null>>).set(id);

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    as(SELLER);
    networkView.set({ chain_id: 'edet-test', epoch: 100, dust: 0.01, epoch_secs: 86_400, cover_horizon_epochs: 365 } as never);
    paramsView.set({ governed: [{ key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null }] } as never);
    myMember.set({ id: SELLER, owes: [], owed: [], debt: 0, balance: 0, beneficiaries: [], is_validator: false } as never);
    contractsList.set([]);
    membersList.set([member(SELLER), member(BUYER, { open_default: 40 })]);
});

afterEach(() => {
    pendingView.set(null);
    contractsList.set([]);
    membersList.set([]);
    myMember.set(null);
    paramsView.set(null);
    autoDecisions.set([]);
});

describe('a seller’s request from a buyer in default', () => {
    it('says the default and the day, where the rows this device holds are all of it', () => {
        contractsList.set([unpaid(5, BUYER, 25, 80), unpaid(6, BUYER, 15, 70)]);
        expect(card(request(30)).textContent).toContain(`${name(BUYER)} is in default: 40.00 unpaid since ${day(70)}.`);
    });

    it('says the default without a day, where they are not', () => {
        contractsList.set([unpaid(5, BUYER, 25, 80)]);
        const text = card(request(30)).textContent ?? '';
        expect(text).toContain(`${name(BUYER)} is in default: 40.00 unpaid.`);
        expect(text).not.toContain('unpaid since');
    });

    it('says a rounded default as rounded, without a day', () => {
        paramsView.set({
            governed: [
                { key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null },
                { key: 'SealAmounts', value: 1, min: 0, max: 1, last_amend_epoch: null },
            ],
        } as never);
        membersList.set([member(SELLER), member(BUYER, { open_default: 64 })]);
        contractsList.set([unpaid(5, BUYER, 64, 70)]);
        expect(card(request(30)).textContent).toContain(`${name(BUYER)} is in default: ≈ 64.00 unpaid.`);
    });

    it('reads "in default" in place of the score', () => {
        const pill = card(request(30)).querySelector('.risk-pill');
        expect(pill?.textContent?.trim()).toBe('in default');
        membersList.set([member(SELLER), member(BUYER)]);
        pendingView.set(null);
        const clean = card(request(31)).querySelector('.risk-pill');
        expect(clean?.textContent).toContain('risk ');
    });
});

describe('a key with no account yet, asked to sell', () => {
    afterEach(() => (pendingIdentity as unknown as ReturnType<typeof writable<Uint8Array | null>>).set(null));

    it('reads the default of the member buying from it', () => {
        const secret = new Uint8Array(32).fill(7);
        (currentActorId as ReturnType<typeof writable<number | null>>).set(null);
        (pendingIdentity as unknown as ReturnType<typeof writable<Uint8Array | null>>).set(secret);
        myMember.set(null);
        const key = asKey(Array.from(derivePublicKey(secret)));
        const e = request(33);
        const asked = { ...e, tx: { Sale: { ...(e.tx as any).Sale, seller: key } }, required: [key, asMember(BUYER)] } as PendingEntryView;
        expect(card(asked).textContent).toContain(`${name(BUYER)} is in default: 40.00 unpaid.`);
    });
});

describe('a party that would not owe', () => {
    it('reads nothing of a default: a clean buyer, and a buyer whose seller is in default', () => {
        membersList.set([member(SELLER), member(BUYER)]);
        expect(card(request(30)).textContent).not.toContain('in default');
        pendingView.set(null);
        as(BUYER);
        myMember.set({ id: BUYER, owes: [], owed: [], debt: 0, balance: 0, beneficiaries: [], is_validator: false } as never);
        membersList.set([member(SELLER, { open_default: 40 }), member(BUYER)]);
        contractsList.set([unpaid(5, SELLER, 40, 70)]);
        expect(card(request(32)).textContent).not.toContain('is in default');
    });
});

describe('the rule’s record of a decline on a default', () => {
    const decided = (over: Partial<AutoDecision>): AutoDecision => ({
        digest: 'ef'.repeat(32),
        band: 'reject',
        risk: 0.14,
        debtor: BUYER,
        tx: request(30).tx,
        at: 1,
        ...over,
    });

    it('reads "in default" and says the default it was declined on', () => {
        autoDecisions.set([decided({ label: 'in-default', inDefault: { amount: 40, rounded: false, since: 70 } })]);
        pendingView.set({ awaiting_me: [], mine: [] } as never);
        const auto = render(Requests).container.querySelector('.request-card.auto');
        expect(auto?.textContent).toContain('declined for you — in default');
        expect(auto?.textContent).toContain(`${name(BUYER)} is in default: 40.00 unpaid since ${day(70)}.`);
    });

    it('says nothing more on a decision recorded without it', () => {
        autoDecisions.set([decided({})]);
        pendingView.set({ awaiting_me: [], mine: [] } as never);
        const auto = render(Requests).container.querySelector('.request-card.auto');
        expect(auto?.textContent).toContain('declined for you — risk 14%');
        expect(auto?.textContent).not.toContain('is in default');
    });
});
