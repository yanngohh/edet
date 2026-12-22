/**
 * A debt falling due is said once per contract per state, and the block on
 * My Contracts reads the same list. Every default whose debtor held the cash
 * in the civitas pilots was a debtor nobody had told, so the rule under test
 * is that the wallet tells them — and does not go on telling them.
 */
import { beforeEach, afterEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

vi.mock('../actors', async () => {
    const { writable } = await import('svelte/store');
    return {
        currentActorId: writable<number | null>(1),
        keyring: writable({}),
        holdsSecret: (id: number) => id === 1,
        heldSecret: () => new Uint8Array(32),
        actingSecret: () => null,
        setNickname: () => {},
    };
});
vi.mock('../background', () => ({
    notifyIfAway: vi.fn(async () => {}),
    CHANNEL_WAITING: 'edet-waiting',
    CHANNEL_PAYMENTS: 'edet-payments',
}));

import { addMessages, init } from 'svelte-i18n';
import { CHANNEL_WAITING, notifyIfAway } from '../background';
import { contractsList, networkView } from '../node';
import {
    behindAmount,
    communityLeftUnpaid,
    DUE_SOON_EPOCHS,
    dueNotices,
    dueNow,
    nextDue,
    noticeKey,
    owedPhrase,
    ownLeg,
    owedToWhom,
    ownLentLeg,
    ownPartlyLentLeg,
    receiptPaysFirst,
    resetDueForTests,
    startDueNotices,
    stopDueNotices,
    unannounced,
} from '../due';
import type { ContractView } from '../api';
import en from '../../locales/en.json';

addMessages('en', en as any);
init({ fallbackLocale: 'en', initialLocale: 'en' });

const contract = (id: number, over: Partial<ContractView> = {}): ContractView => ({
    id,
    debtor: 1,
    creditor: 2,
    outstanding: 40,
    original: 40,
    status: 'active',
    maturity_epoch: 30,
    created_epoch: 0,
    accepted_epoch: 0,
    owed: 'creditor',
    community_part: 0,
    creditor_part: 40,
    in_kind: over.in_kind ?? over.creditor_part ?? 40,
    covered: false,
    uncovered: 40,
    ...over,
});

beforeEach(() => {
    vi.clearAllMocks();
    window.localStorage.clear();
    contractsList.set([]);
    networkView.set(null);
    resetDueForTests();
});
afterEach(() => {
    stopDueNotices();
    resetDueForTests();
});

describe('what falls due', () => {
    it('is my debts within the window, past-due ones first, and nothing of anybody else', () => {
        const list = [
            contract(1, { maturity_epoch: 33 }), // in 3 days: soon
            contract(2, { maturity_epoch: 34 }), // in 4: not yet
            contract(3, { maturity_epoch: 30 }), // today
            contract(4, { maturity_epoch: 28 }), // the clock passed it, sweep not yet
            contract(5, { status: 'expired', maturity_epoch: 20 }),
            contract(6, { debtor: 2, creditor: 1, maturity_epoch: 30 }), // owed to me
            contract(7, { status: 'settled', maturity_epoch: 30 }),
            contract(8, { outstanding: 0, maturity_epoch: 30 }),
        ];
        const got = dueNotices(list, 1, 30);
        expect(got.map((n) => [n.contract.id, n.state, n.left])).toEqual([
            [5, 'past', -10],
            [4, 'past', -2],
            [3, 'soon', 0],
            [1, 'soon', 3],
        ]);
        expect(DUE_SOON_EPOCHS).toBe(3);
        expect(dueNotices(list, null, 30)).toEqual([]);
    });

    /**
     * **A first purchase I stand behind falls due among them**
     * (`ContractView.guarantor`): up to its day, never past it — the sweep
     * lands it on me as my own share then — and only while something covered
     * is left to land. A carried piece lands whole. Mutations that bite: drop
     * the guarantor's branch (nothing is said); drop `left >= 0` (a row the
     * clock passed is said as falling due); read `outstanding` for every row
     * (an IOU part the guarantor never owes is said as landing on it).
     */
    it('is a first purchase I stand behind, up to its day, while something covered is left', () => {
        const behind = (id: number, over: Partial<ContractView> = {}) =>
            contract(id, {
                debtor: 5,
                creditor: 1,
                guarantor: 1,
                owed: 'purchase',
                community_part: 30,
                creditor_part: 10,
                covered: true,
                uncovered: 10,
                ...over,
            });
        const list = [
            behind(10, { maturity_epoch: 32 }), // in 2 days
            behind(11, { maturity_epoch: 34 }), // in 4: not yet
            behind(12, { status: 'expired', maturity_epoch: 25 }), // landed: my own share now
            behind(13, { maturity_epoch: 29 }), // the clock passed it
            behind(14, { maturity_epoch: 31, community_part: 0, owed: 'creditor', covered: false }), // nothing covered left
            behind(15, { maturity_epoch: 31, guarantor: 2 }), // somebody else stands behind it
            // A piece carried over, owed to the member whose negative debt paid
            // the community for it: all of it covered, all of it mine unpaid.
            behind(16, { maturity_epoch: 30, creditor: 7, owed: 'creditor', community_part: 0, creditor_part: 40, uncovered: 0 }),
            contract(17, { guarantor: 3, maturity_epoch: 31 }), // my own debt, behind which another stands
        ];
        const got = dueNotices(list, 1, 30);
        expect(got.map((n) => [n.contract.id, n.state, n.left])).toEqual([
            [16, 'behind', 0],
            [17, 'soon', 1],
            [10, 'behind', 2],
        ]);
        // What lands: the covered part, never the IOU part beside it.
        expect(behindAmount(list[0])).toBe(30);
        expect(behindAmount(list[6])).toBe(40);
        expect(noticeKey(got[0])).toBe('16:behind');
    });

    it('is announced once per contract per state', () => {
        const soon = { contract: contract(1), state: 'soon' as const, left: 2 };
        const past = { contract: contract(1), state: 'past' as const, left: -1 };
        const announced = new Set<string>([noticeKey(soon)]);
        // Falling due was said; past due is a different sentence and is said.
        expect(unannounced([soon, past], announced).map(noticeKey)).toEqual(['1:past']);
    });
});

/**
 * **To whom a debt is owed decides where a payment goes**, and a notice names
 * it: the covered part of a purchase to the community, the rest to its
 * creditor as an IOU.
 */
/**
 * **What a balance below zero names beside it**: the debt that falls due
 * first, so the one figure says when as well as how much.
 */
describe('the debt that falls due first', () => {
    it('is the open row with the earliest maturity, whatever order the node listed them in', () => {
        const rows = [contract(3, { maturity_epoch: 40 }), contract(2, { maturity_epoch: 12 }), contract(1, { maturity_epoch: 25 })];
        expect(nextDue(rows, 5)?.contract.id).toBe(2);
        expect(nextDue([...rows].reverse(), 5)?.contract.id).toBe(2);
        // A tie goes to the older row.
        expect(nextDue([contract(9, { maturity_epoch: 12 }), contract(4, { maturity_epoch: 12 })], 5)?.contract.id).toBe(4);
    });

    it('skips what is paid, closed or empty, and is null when nothing is open', () => {
        const rows = [
            contract(1, { maturity_epoch: 3, status: 'settled', outstanding: 0 }),
            contract(2, { maturity_epoch: 4, status: 'cured' }),
            contract(3, { maturity_epoch: 5, outstanding: 0 }),
            contract(4, { maturity_epoch: 20 }),
        ];
        expect(nextDue(rows, 1)?.contract.id).toBe(4);
        expect(nextDue(rows.slice(0, 3), 1)).toBeNull();
        expect(nextDue([], 1)).toBeNull();
        expect(nextDue(undefined, 1)).toBeNull();
    });

    it("is past due by the ledger's word, or by the clock before the sweep has said it", () => {
        expect(nextDue([contract(1, { maturity_epoch: 10 })], 9)?.past).toBe(false);
        expect(nextDue([contract(1, { maturity_epoch: 10 })], 10)?.past).toBe(false);
        expect(nextDue([contract(1, { maturity_epoch: 10 })], 11)?.past).toBe(true);
        expect(nextDue([contract(1, { maturity_epoch: 10, status: 'expired' })], 3)?.past).toBe(true);
        // No clock yet: the ledger's word alone.
        expect(nextDue([contract(1, { maturity_epoch: 10 })], null)?.past).toBe(false);
        expect(nextDue([contract(1, { maturity_epoch: 10, status: 'expired' })], undefined)?.past).toBe(true);
    });

    it('sums everything past due, by the same reading, beside the first row', () => {
        const rows = [
            contract(4, { maturity_epoch: 30, status: 'expired', outstanding: 48.8 }),
            contract(0, { maturity_epoch: 90, status: 'expired', outstanding: 1.5 }),
            contract(9, { maturity_epoch: 92, outstanding: 10.05 }),
            contract(5, { maturity_epoch: 200, outstanding: 7 }),
        ];
        const n = nextDue(rows, 100);
        expect(n?.contract.id).toBe(4);
        expect(n?.pastTotal).toBe(60.35);
        expect(nextDue(rows, null)?.pastTotal).toBe(50.3);
    });

    it('sums every open row falling due on the first row\'s date, and no other', () => {
        // The walk: three rows, 8.00, 4.00 and 3.00, all due the same day.
        const rows = [
            contract(1, { maturity_epoch: 60, outstanding: 8 }),
            contract(2, { maturity_epoch: 60, outstanding: 4 }),
            contract(3, { maturity_epoch: 60, outstanding: 3 }),
            contract(4, { maturity_epoch: 61, outstanding: 5 }),
            contract(5, { maturity_epoch: 60, status: 'settled', outstanding: 0 }),
        ];
        const n = nextDue(rows, 30);
        expect(n?.contract.id).toBe(1);
        expect(n?.dueTotal).toBe(15);
        // A lone row is its own day's total; past due, the day's rows alone.
        expect(nextDue([contract(7, { maturity_epoch: 40, outstanding: 2.5 })], 30)?.dueTotal).toBe(2.5);
        const past = nextDue(
            [
                contract(1, { maturity_epoch: 20, status: 'expired', outstanding: 1.1 }),
                contract(2, { maturity_epoch: 20, status: 'expired', outstanding: 2.2 }),
                contract(3, { maturity_epoch: 25, status: 'expired', outstanding: 4 }),
            ],
            30,
        );
        expect(past?.dueTotal).toBe(3.3);
        expect(past?.pastTotal).toBe(7.3);
    });
});

describe('to whom a debt is owed', () => {
    const t = (key: string, o?: { values?: Record<string, unknown>; default?: string }) => o?.default ?? key;
    const nameOf = (id: number) => `M${id}`;

    it('is the community, the creditor, or both', () => {
        expect(owedToWhom({ community_part: 40, creditor_part: 0 })).toEqual({ kind: 'community' });
        expect(owedToWhom({ community_part: 0, creditor_part: 40 })).toEqual({ kind: 'creditor' });
        expect(owedToWhom({ community_part: 30, creditor_part: 10 })).toEqual({ kind: 'both', community: 30, creditor: 10 });
    });

    it('is carried over for an active covered row owed to its creditor, and an IOU otherwise', () => {
        // The carry (`sale::carry`) leaves each piece covered and owed to the
        // member that paid the community for it; an IOU is never covered, and
        // a subrogated claim is in default.
        const carried = contract(1, { covered: true, uncovered: 0 });
        expect(owedToWhom(carried)).toEqual({ kind: 'carried' });
        expect(owedToWhom(contract(1))).toEqual({ kind: 'creditor' });
        expect(owedToWhom(contract(1, { covered: true, uncovered: 0, status: 'expired' }))).toEqual({ kind: 'creditor' });
        expect(owedPhrase(carried, t, nameOf)).toBe('owed to M2');
    });

    it('is the members the levy took from, for a row owed back to the levy', () => {
        // The row names its own debtor where a creditor would stand and owes
        // the community nothing: read by its parts, it is a creditor's row.
        expect(owedToWhom({ owed: 'levy', community_part: 0, creditor_part: 40 })).toEqual({ kind: 'levy' });
    });

    it('is said in the notice', () => {
        expect(owedPhrase(contract(1, { community_part: 40, creditor_part: 0 }), t, nameOf)).toBe('owed to the community');
        expect(owedPhrase(contract(1), t, nameOf)).toBe('owed to M2');
        expect(owedPhrase(contract(1, { community_part: 30, creditor_part: 10 }), t, nameOf)).toBe(
            '30.00 of it owed to the community and 10.00 to M2',
        );
        // Never "owed to" the debtor itself.
        const levy = contract(1, { owed: 'levy', creditor: 1, status: 'expired' });
        expect(owedPhrase(levy, t, nameOf)).toBe('owed back to the members who lent your share of a default you stood behind');
        expect(owedPhrase(levy, t, nameOf)).not.toContain('M1');
    });
});

/**
 * **A seed member's own lent leg**: its share of a default, left unpaid for a
 * term and lent by the reserve and the holders, stays its own debt, naming it
 * on both sides. The wallet shows it under what the member owes — "Owed back
 * to members" — and nowhere as something owed TO it.
 */
describe('a lent leg', () => {
    const leg = (over: Partial<ContractView> = {}) =>
        contract(7, { owed: 'levy', debtor: 1, creditor: 1, status: 'expired', community_part: 0, creditor_part: 40, ...over });

    it('is the member’s own where it names the member on both sides and owes something', () => {
        expect(ownLentLeg(leg(), 1)).toBe(true);
        // Another seed member's, read by a validator.
        expect(ownLentLeg(leg({ debtor: 3, creditor: 3 }), 1)).toBe(false);
        // A leg still owed to the community is not lent yet.
        expect(ownLentLeg(leg({ owed: 'community' }), 1)).toBe(false);
        // Paid back, it is no longer owed.
        expect(ownLentLeg(leg({ outstanding: 0 }), 1)).toBe(false);
        expect(ownLentLeg(leg(), null)).toBe(false);
    });

    it('falls due among the member’s debts, past due, owed back to members', () => {
        const notices = dueNotices([leg()], 1, 100);
        expect(notices.map((n) => [n.contract.id, n.state])).toEqual([[7, 'past']]);
        expect(owedToWhom(leg())).toEqual({ kind: 'levy' });
    });
});

/**
 * **A leg in its term**: a member's share of a default it stood behind — as
 * the seed member, or as the inviter — owed to the community for two terms. It
 * names the member on both sides like a lent leg, and past its date it is
 * LENT, never stepped in for: the purchase's sentence ("the seed members step
 * in", "marked a default") is the wrong one for it.
 */
describe('a leg in its term', () => {
    const leg = (over: Partial<ContractView> = {}) =>
        contract(7, { owed: 'community', debtor: 1, creditor: 1, community_part: 40, creditor_part: 0, maturity_epoch: 31, ...over });

    it('is the member’s own where it names the member on both sides and owes the community', () => {
        expect(ownLeg(leg(), 1)).toBe(true);
        expect(ownLeg(leg({ debtor: 3, creditor: 3 }), 1)).toBe(false);
        // A purchase owed to the community names its seller as creditor.
        expect(ownLeg(leg({ creditor: 2 }), 1)).toBe(false);
        // Lent, it is the levy's case and no longer this one.
        expect(ownLeg(leg({ owed: 'levy', status: 'expired' }), 1)).toBe(false);
        expect(ownLeg(leg({ outstanding: 0 }), 1)).toBe(false);
        expect(ownLeg(leg(), null)).toBe(false);
    });

    it('says, as it falls due, that it is lent and owed back, not marked a default', () => {
        startDueNotices();
        networkView.set({ epoch: 30 } as any);
        contractsList.set([leg()]);
        expect(notifyIfAway).toHaveBeenCalledOnce();
        const body = vi.mocked(notifyIfAway).mock.calls[0][1];
        expect(body).toContain('your share of a default you stood behind');
        expect(body).toContain(
            "the community's reserve and its members' negative debt lend it a slice each day over the term after it, and you owe what they lend back to them",
        );
        expect(body).not.toContain('marked a default');
        // A purchase owed to the community keeps its own sentence.
        vi.clearAllMocks();
        contractsList.set([contract(2, { owed: 'purchase', community_part: 40, creditor_part: 0, maturity_epoch: 31 })]);
        const purchase = vi.mocked(notifyIfAway).mock.calls[0][1];
        expect(purchase).toContain('may be carried over a term');
        expect(purchase).not.toContain('your share of a default you stood behind');
    });
});

/**
 * **A leg the levy is lending**: past its date, a slice each day over the term
 * after it, so part of it is owed back to the members who lent it (`lent`, the
 * row's creditor part) and the rest still to the community. Read by its parts
 * it is "partly covered" with an IOU to its own debtor; the wallet says what
 * is owed back beside what is still owed to the community.
 *
 * Mutation that bites: drop `owedToWhom`'s `lending` branch; the row reads
 * `both` and the notice names the member as its own creditor.
 */
describe('a leg partly lent', () => {
    const leg = (over: Partial<ContractView> = {}) =>
        contract(7, {
            owed: 'community',
            debtor: 1,
            creditor: 1,
            status: 'expired',
            outstanding: 40,
            community_part: 25,
            creditor_part: 15,
            lent: 15,
            maturity_epoch: 20,
            ...over,
        });
    const t = (key: string, o?: { values?: Record<string, unknown>; default?: string }) => o?.default ?? key;
    const nameOf = (id: number) => `M${id}`;

    it('reads what is owed back to members beside what is still owed to the community', () => {
        expect(owedToWhom(leg())).toEqual({ kind: 'lending', lent: 15, community: 25 });
        // A node that does not serve `lent` reads the creditor part, the same figure.
        expect(owedToWhom(leg({ lent: undefined }))).toEqual({ kind: 'lending', lent: 15, community: 25 });
        expect(owedPhrase(leg(), t, nameOf)).toBe('15.00 owed back to members, 25.00 still owed to the community');
        expect(owedPhrase(leg(), t, nameOf)).not.toContain('M1');
    });

    it('is the member’s own partly lent leg, neither in its term nor lent whole', () => {
        expect(ownPartlyLentLeg(leg(), 1)).toBe(true);
        expect(ownLeg(leg(), 1)).toBe(false);
        expect(ownLentLeg(leg(), 1)).toBe(false);
        expect(ownPartlyLentLeg(leg({ debtor: 3, creditor: 3 }), 1)).toBe(false);
        // Nothing lent yet: the leg in its term's case.
        const unlent = leg({ community_part: 40, creditor_part: 0, lent: 0 });
        expect(ownPartlyLentLeg(unlent, 1)).toBe(false);
        expect(ownLeg(unlent, 1)).toBe(true);
    });

    it('says, past its date, that it is lent a slice each day and what is owed back so far', () => {
        startDueNotices();
        networkView.set({ epoch: 30 } as any);
        contractsList.set([leg()]);
        expect(notifyIfAway).toHaveBeenCalledOnce();
        const [title, body] = vi.mocked(notifyIfAway).mock.calls[0];
        expect(title).toBe('A debt of yours is past due');
        expect(body).toContain('is past its date and lent a slice each day: 15.00 owed back to members, 25.00 still owed to the community');
        expect(body).not.toContain('of it owed to the community and');
    });

    it('says, past its date with nothing lent yet, that the slices begin the next day', () => {
        startDueNotices();
        networkView.set({ epoch: 30 } as any);
        contractsList.set([leg({ community_part: 40, creditor_part: 0, lent: 0 })]);
        const body = vi.mocked(notifyIfAway).mock.calls[0][1];
        expect(body).toContain("from the next day the community's reserve and its members' negative debt lend it a slice each day for a term");
        expect(body).not.toContain('marked a default');
    });
});

describe('the notice on the device', () => {
    it('speaks once, on the waiting channel, and fills the block on My Contracts', () => {
        startDueNotices();
        networkView.set({ epoch: 30 } as any);
        contractsList.set([contract(1, { maturity_epoch: 31 })]);
        expect(notifyIfAway).toHaveBeenCalledOnce();
        const [title, body, channel] = vi.mocked(notifyIfAway).mock.calls[0];
        expect(title).toBe('A debt of yours falls due');
        expect(body).toContain('#1');
        // It says how, not only when: whatever the debtor is paid for a sale,
        // to anybody, pays it down — nobody has to buy anything back.
        expect(body).toContain('What you are paid pays it down');
        expect(body).not.toContain('My Contracts');
        expect(channel).toBe(CHANNEL_WAITING);
        expect(get(dueNow).map((n) => n.contract.id)).toEqual([1]);

        // Another poll, same state: nothing more.
        contractsList.set([contract(1, { maturity_epoch: 31 })]);
        expect(notifyIfAway).toHaveBeenCalledOnce();

        // The clock passes it: the second sentence, once.
        networkView.set({ epoch: 32 } as any);
        expect(notifyIfAway).toHaveBeenCalledTimes(2);
        expect(vi.mocked(notifyIfAway).mock.calls[1][0]).toBe('A debt of yours is past due');
        expect(vi.mocked(notifyIfAway).mock.calls[1][1]).toContain('still pays it down, and paid in full the default is cured');
        networkView.set({ epoch: 33 } as any);
        expect(notifyIfAway).toHaveBeenCalledTimes(2);
    });

    /**
     * **A covered part falling due may be carried, an IOU may not**
     * (`sale::carry`): the notice of a row with a part owed to the community
     * says that part may be carried over a term and only what is not carried
     * is a default; an IOU's, and a row already carried over, say it is marked
     * a default. Mutation that bites: `carriable` true for every row; the IOU's
     * notice promises a carry nobody stands behind.
     */
    it('says a covered part may be carried over, and an IOU or a carried row is marked a default', () => {
        const carryWords = 'may be carried over a term';
        startDueNotices();
        networkView.set({ epoch: 30 } as any);
        contractsList.set([
            contract(1, { maturity_epoch: 31, owed: 'purchase', community_part: 40, creditor_part: 0, covered: true, uncovered: 0 }),
            contract(2, { maturity_epoch: 32, owed: 'purchase', community_part: 30, creditor_part: 10, covered: true, uncovered: 10 }),
            contract(3, { maturity_epoch: 30 }),
            contract(4, { maturity_epoch: 33, covered: true, uncovered: 0 }),
        ]);
        const bodies = new Map(
            vi.mocked(notifyIfAway).mock.calls.map(([, body]) => [Number(/#(\d+)/.exec(body)![1]), body]),
        );
        expect(bodies.size).toBe(4);
        expect(bodies.get(1)).toContain(carryWords);
        expect(bodies.get(1)).toContain('what is not carried is marked a default');
        expect(bodies.get(2)).toContain(carryWords);
        expect(bodies.get(3)).not.toContain(carryWords);
        expect(bodies.get(3)).toContain('falls due today');
        expect(bodies.get(3)).toContain('it is marked a default');
        expect(bodies.get(4)).not.toContain(carryWords);
        expect(bodies.get(4)).toContain('it is marked a default');
    });

    /**
     * **The member that stands behind a first purchase is told, once, what
     * lands on it** and that the debtor's receipts — its own purchase from
     * them among them — pay it down; a carried piece is not promised a
     * second carry. Mutations that bite: drop the `behind` title (the notice
     * reads as a debt of the member's own); `carriable` true for every row.
     */
    it('tells the member that stands behind a first purchase what lands on it', () => {
        startDueNotices();
        networkView.set({ epoch: 30 } as any);
        contractsList.set([
            contract(10, {
                debtor: 5,
                creditor: 1,
                guarantor: 1,
                maturity_epoch: 32,
                owed: 'purchase',
                community_part: 30,
                creditor_part: 10,
                covered: true,
                uncovered: 10,
            }),
            contract(16, {
                debtor: 5,
                creditor: 7,
                guarantor: 1,
                maturity_epoch: 30,
                owed: 'creditor',
                community_part: 0,
                creditor_part: 40,
                covered: true,
                uncovered: 0,
            }),
        ]);
        expect(notifyIfAway).toHaveBeenCalledTimes(2);
        const calls = new Map(
            vi.mocked(notifyIfAway).mock.calls.map(([title, body, channel]) => [Number(/#(\d+)/.exec(body)![1]), { title, body, channel }]),
        );
        const purchase = calls.get(10)!;
        expect(purchase.title).toBe('A first purchase you stand behind falls due');
        expect(purchase.channel).toBe(CHANNEL_WAITING);
        expect(purchase.body).toContain('30.00 of it covered on your standing, falls due on');
        expect(purchase.body).toContain('What they are paid pays it down, by you or any buyer');
        expect(purchase.body).toContain('may be carried over a term');
        expect(purchase.body).toContain('you owe the community, your negative debt paying it first, and they then owe it to you');
        const piece = calls.get(16)!;
        expect(piece.body).toContain('40.00 of it covered on your standing and carried over a term, falls due today');
        expect(piece.body).not.toContain('may be carried');
        expect(piece.body).toContain('you owe the community what it covered, your negative debt paying it first');
        expect(get(dueNow).map((n) => [n.contract.id, n.state])).toEqual([
            [16, 'behind'],
            [10, 'behind'],
        ]);
        // The same poll again: nothing more.
        contractsList.set(get(contractsList));
        expect(notifyIfAway).toHaveBeenCalledTimes(2);
    });

    it('does not re-announce after a restart, and forgets a contract once it is paid', () => {
        startDueNotices();
        networkView.set({ epoch: 30 } as any);
        contractsList.set([contract(1, { maturity_epoch: 31 })]);
        expect(notifyIfAway).toHaveBeenCalledOnce();
        stopDueNotices();
        resetDueForTests();
        // A fresh start reads what was announced from storage.
        startDueNotices();
        contractsList.set([contract(1, { maturity_epoch: 31 })]);
        expect(notifyIfAway).toHaveBeenCalledOnce();
        // Paid: the block empties.
        contractsList.set([contract(1, { maturity_epoch: 31, status: 'settled' })]);
        expect(get(dueNow)).toEqual([]);
    });
});

/**
 * **What a seller's receipt pays before it holds any of it**
 * (`receiptPaysFirst`, `sale::receive`): its rows earliest due first; on a
 * leg what the levy lent first, then what it still owes the community; the
 * community's part of any other row before its creditor's. The two members
 * of the walk: a seed member whose lent leg took a sale of 10.00 whole, and a
 * defaulter whose sale of 14.00 went to its default.
 *
 * Mutation that bites: walk the rows in the order the node served them; the
 * leg dated first is paid after the debt served before it.
 */
describe('what a receipt pays first', () => {
    const me = 1;
    const leg = (over: Partial<ContractView> = {}) =>
        contract(7, {
            debtor: me,
            creditor: me,
            owed: 'levy',
            outstanding: 76,
            creditor_part: 76,
            community_part: 0,
            status: 'expired',
            maturity_epoch: 20,
            ...over,
        });
    const read = (owes: ContractView[], received: number | null, extra: Partial<Parameters<typeof receiptPaysFirst>[0]> = {}) =>
        receiptPaysFirst({
            owes,
            me,
            debt: owes.filter((c) => c.debtor === me).reduce((s, c) => s + c.outstanding, 0),
            received,
            listing: false,
            ...extra,
        });

    it('pays a lent leg back to the members first, and says nothing is left', () => {
        expect(read([leg()], 10)).toEqual({ parts: [{ kind: 'lent', amount: 10 }], left: 0 });
    });

    it('pays a partly lent leg its lent part, then what the community is owed, earliest due first', () => {
        const partly = leg({ owed: 'community', outstanding: 50, creditor_part: 20, community_part: 30, lent: 20 });
        const later = contract(9, { debtor: me, creditor: 3, owed: 'community', community_part: 40, creditor_part: 0, maturity_epoch: 60 });
        expect(read([later, partly], 60)).toEqual({
            parts: [
                { kind: 'lent', amount: 20 },
                { kind: 'leg', amount: 30 },
                { kind: 'debt', amount: 10 },
            ],
            left: 0,
        });
        expect(read([later, partly], 100)).toMatchObject({ left: 10 });
    });

    it("pays a defaulter's default before it holds anything", () => {
        const piece = contract(4, { debtor: me, creditor: 0, status: 'expired', outstanding: 50, creditor_part: 50, maturity_epoch: 10 });
        expect(read([piece], 14)).toEqual({ parts: [{ kind: 'default', amount: 14 }], left: 0 });
    });

    it('leaves to the netting what it nets, and walks the rest', () => {
        // 5.00 of the IOU to the buyer nets in kind; the rest of the receipt
        // reaches the row's remaining 15.00 and then the leg.
        const iou = contract(5, { debtor: me, creditor: 2, outstanding: 20, creditor_part: 20, maturity_epoch: 5 });
        expect(read([iou, leg()], 25, { netted: { creditor: 2, amount: 5 } })).toEqual({
            parts: [
                { kind: 'debt', amount: 15 },
                { kind: 'lent', amount: 10 },
            ],
            left: 0,
        });
    });

    it('names no figure where it cannot be known exactly', () => {
        expect(read([leg()], null)).toEqual({ parts: null, left: null });
        expect(read([leg()], 10, { listing: true })).toEqual({ parts: null, left: null });
        expect(read([leg()], 10, { listing: null })).toEqual({ parts: null, left: null });
        expect(read([leg()], 10, { debt: 120 })).toEqual({ parts: null, left: null });
    });

    it('says nothing where the receiver owes nothing, or nothing is paid now', () => {
        expect(read([], 10)).toBeNull();
        expect(read([contract(3, { debtor: 2 })], 10)).toBeNull();
        expect(read([leg()], 0)).toBeNull();
    });
});

/**
 * **What a sale leaves owed to the community, due by the last IOU it pays
 * down** (`communityLeftUnpaid`), in the shape of the netting-order fixture:
 * the seller owes the community 200 due on day 30 and its buyer 400 by IOU
 * due on day 40. A sale of 250 to that buyer nets 250 of the IOU and pays the
 * 200 nothing; a sale of 450 against a buyer paying 50 from its negative debt
 * pays it 50; one of 600 against 200 pays it whole.
 *
 * Mutations that bite: walk a row's IOU part before its community part (the
 * shared row reads 100 left); drop the due-date bound (a community debt due
 * after the IOU is named); count one row however many are left (the several
 * case reads one); call a receipt a beneficiary may share exact (the listing
 * case reads `exact`); drop the check that the rows add up to the debt (a
 * short list reads a figure).
 */
describe('what a sale leaves owed to the community', () => {
    const me = 1;
    const buyer = 2;
    const covered = (over: Partial<ContractView> = {}) =>
        contract(1, {
            owed: 'purchase',
            outstanding: 200,
            original: 200,
            community_part: 200,
            creditor_part: 0,
            in_kind: 0,
            covered: true,
            uncovered: 0,
            maturity_epoch: 30,
            ...over,
        });
    const iou = (over: Partial<ContractView> = {}) =>
        contract(2, { outstanding: 400, original: 400, creditor_part: 400, in_kind: 400, uncovered: 400, maturity_epoch: 40, ...over });
    const left = (
        owes: ContractView[],
        nets: number,
        received: number | null,
        extra: Partial<Parameters<typeof communityLeftUnpaid>[0]> = {},
    ) =>
        communityLeftUnpaid({
            owes,
            me,
            debt: owes.reduce((s, c) => s + c.outstanding, 0),
            received,
            netted: { creditor: buyer, amount: nets },
            listing: false,
            ...extra,
        });

    it('names the 200 a sale of 250 to the holder of the IOU leaves unpaid, and its date', () => {
        expect(left([covered(), iou()], 250, 0)).toEqual({ amount: 200, due: 30, rows: 1, exact: true });
    });

    it('takes off what the negative debt the price brings pays, the community first', () => {
        expect(left([covered(), iou()], 400, 50)).toEqual({ amount: 150, due: 30, rows: 1, exact: true });
        expect(left([covered(), iou()], 400, 200)).toBeNull();
        // A row owed to the community and to a third member: the receipt pays
        // its community part before its IOU part.
        const shared = contract(5, {
            creditor: 3,
            owed: 'purchase',
            outstanding: 200,
            original: 200,
            community_part: 100,
            creditor_part: 100,
            in_kind: 100,
            maturity_epoch: 20,
        });
        expect(left([covered(), iou(), shared], 400, 100)).toEqual({ amount: 200, due: 30, rows: 1, exact: true });
    });

    it('says nothing where the seller owes the community nothing, or owes it only after what nets', () => {
        expect(left([iou()], 250, 0)).toBeNull();
        expect(left([covered({ maturity_epoch: 40 }), iou({ maturity_epoch: 30 })], 250, 0)).toBeNull();
        expect(left([covered(), iou()], 0, 0)).toBeNull();
    });

    it('names the community part of a row whose IOU part nets', () => {
        const both = contract(3, {
            owed: 'purchase',
            outstanding: 400,
            original: 400,
            community_part: 200,
            creditor_part: 200,
            in_kind: 200,
            maturity_epoch: 30,
        });
        expect(left([both], 200, 0)).toEqual({ amount: 200, due: 30, rows: 1, exact: true });
    });

    it('sums several, from the earliest date', () => {
        const first = covered({ id: 4, outstanding: 120, original: 120, community_part: 120, maturity_epoch: 20 });
        expect(left([iou(), covered(), first], 400, 50)).toEqual({ amount: 270, due: 20, rows: 2, exact: true });
    });

    it('names what the netting pays none of where the receipt is not known exactly', () => {
        expect(left([covered(), iou()], 400, null)).toEqual({ amount: 200, due: 30, rows: 1, exact: false });
        expect(left([covered(), iou()], 400, null, { receivedAtLeast: 50 })).toEqual({ amount: 200, due: 30, rows: 1, exact: false });
        expect(left([covered(), iou()], 400, null, { receivedAtLeast: 200 })).toBeNull();
        expect(left([covered(), iou()], 400, 200, { listing: true })).toEqual({ amount: 200, due: 30, rows: 1, exact: false });
        expect(left([covered(), iou()], 250, 0, { listing: null })).toEqual({ amount: 200, due: 30, rows: 1, exact: true });
    });

    it('says nothing where this device cannot know the seller’s rows', () => {
        expect(left([covered(), iou()], 250, 0, { debt: 900 })).toBeNull();
        expect(left([covered(), iou()], 250, 0, { debt: undefined })).toBeNull();
        expect(left([], 250, 0, { owes: null, debt: 600 })).toBeNull();
    });
});
