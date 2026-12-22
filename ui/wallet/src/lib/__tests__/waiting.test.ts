/**
 * What the wallet says when it CANNOT decide.
 *
 * Background mode's promise is that a device left running answers while
 * nobody is looking. The acceptance rule keeps half of it and announces what
 * it signed; the other half is everything the rule was not allowed to touch —
 * a request in the hold band, a key rotation, a purchase carrying a panel —
 * and a wallet that goes silent there has quietly narrowed the promise to the
 * easy cases.
 *
 * Two ways this can be wrong, and each has a probe: announcing a request the
 * rule is about to sign (so the member is told twice, contradictorily), and
 * announcing the same request on every poll for as long as it waits. A
 * support listing asks nothing of whoever it names, so it announces nothing.
 */
import { beforeEach, afterEach, describe, expect, it, vi } from 'vitest';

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

// The constant is part of the contract, not incidental: this module posts to
// the WAITING channel and nothing else, and a mock that omits it hides that.
vi.mock('../background', () => ({
    notifyIfAway: vi.fn(async () => {}),
    CHANNEL_WAITING: 'edet-waiting',
    CHANNEL_PAYMENTS: 'edet-payments',
    CHANNEL_NEWCOMERS: 'edet-newcomers',
}));

import { addMessages, init } from 'svelte-i18n';
import { CHANNEL_NEWCOMERS, CHANNEL_PAYMENTS, CHANNEL_WAITING, notifyIfAway } from '../background';
import { get } from 'svelte/store';
import { contractsList, myMember, networkView, pendingView } from '../node';
import { newcomerPurchase, repaymentDue, resetWaitingForTests, startWaitingNotices, stopWaitingNotices } from '../waiting';
import type { PendingEntryView } from '../api';

import en from '../../locales/en.json';
addMessages('en', en as any);
init({ fallbackLocale: 'en', initialLocale: 'en' });

const SALE = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 30, arb: null } };

const entry = (digest: string): PendingEntryView =>
    ({
        digest,
        tx: SALE,
        nonce: Array(16).fill(0),
        not_after_epoch: 30,
        required: [{ Member: 1 }, { Member: 2 }],
        min_sigs: 2,
        signed_by: [{ Member: 2 }],
        initiator: 2,
        created_secs: 0,
    }) as PendingEntryView;

const poll = (...digests: string[]): void =>
    pendingView.set({ awaiting_me: digests.map(entry), mine: [] } as any);

beforeEach(() => {
    vi.clearAllMocks();
    window.localStorage.clear();
    pendingView.set(null);
    myMember.set(null);
    contractsList.set([]);
    resetWaitingForTests();
});

afterEach(() => {
    stopWaitingNotices();
    resetWaitingForTests();
});

describe('a first purchase from a key with no account', () => {
    const KEY = Array(32).fill(7);
    const NEWCOMER_SALE = { Sale: { seller: { Member: 1 }, buyer: { Key: KEY }, amount: 150, maturity_epochs: 30, arb: null } };
    const pollNewcomer = (digest: string): void =>
        pendingView.set({
            awaiting_me: [{ ...entry(digest), tx: NEWCOMER_SALE, required: [{ Key: KEY }, { Member: 1 }] }],
            mine: [],
        } as any);

    /**
     * **On its own channel**, so a member can keep this one loud and silence
     * the rest. Mutation that bites: send it on `CHANNEL_WAITING`.
     */
    it('is announced on the newcomers channel, under its own title', () => {
        startWaitingNotices();
        pollNewcomer('nn');
        pollNewcomer('nn');
        expect(notifyIfAway).toHaveBeenCalledOnce();
        const [title, , channel] = vi.mocked(notifyIfAway).mock.calls[0];
        expect(channel).toBe(CHANNEL_NEWCOMERS);
        expect(title).toBe('A new account wants to buy from you');
    });

    /**
     * **"you", where this member is the seller**, as the Requests card says it.
     * Mutation that bites: `me` left out of `describe`'s summary; the body
     * names the member by an address.
     */
    it('names the seller as "you" in its body', () => {
        startWaitingNotices();
        pollNewcomer('nn');
        pollNewcomer('nn');
        const [, body] = vi.mocked(notifyIfAway).mock.calls[0];
        expect(body).toContain('from you');
    });

    it('is a newcomer only where this member sells to a key nobody holds', () => {
        const none = new Set<string>();
        expect(newcomerPurchase(NEWCOMER_SALE, 1, none)).toBe(true);
        // A key that is already somebody's row is no newcomer.
        expect(newcomerPurchase(NEWCOMER_SALE, 1, new Set(['07'.repeat(32)]))).toBe(false);
        // Not the seller: somebody else's invitation.
        expect(newcomerPurchase(NEWCOMER_SALE, 2, none)).toBe(false);
        // A purchase between members.
        expect(newcomerPurchase(SALE, 1, none)).toBe(false);
    });
});

describe('a request waiting for a person', () => {
    /**
     * **Not on the poll it first appears on.** The acceptance rule sweeps the
     * same store update, so a request it is allowed to sign is gone before the
     * next one; announcing immediately would tell the member a purchase needs
     * them and then, a second later, that it was signed for them.
     */
    it('says nothing until the rule has had its pass', () => {
        startWaitingNotices();
        poll('aa');
        expect(notifyIfAway).not.toHaveBeenCalled();

        poll('aa');
        expect(notifyIfAway).toHaveBeenCalledOnce();
        const [, body, channel] = vi.mocked(notifyIfAway).mock.calls[0];
        // The summary the Requests page shows, not "you have a notification".
        expect(body).toContain('30');
        // On the channel a member can silence apart from their receipts —
        // this one is the kind they cannot afford to silence.
        expect(channel).toBe(CHANNEL_WAITING);
        expect(channel).not.toBe(CHANNEL_PAYMENTS);
    });

    /** Once, however long it waits. */
    it('announces a request once and not once per poll', () => {
        startWaitingNotices();
        poll('aa');
        poll('aa');
        poll('aa');
        poll('aa');
        expect(notifyIfAway).toHaveBeenCalledOnce();
    });

    it('announces each new request', () => {
        startWaitingNotices();
        poll('aa');
        poll('aa');
        poll('aa', 'bb');
        poll('aa', 'bb');
        expect(notifyIfAway).toHaveBeenCalledTimes(2);
    });

    /**
     * A request that is decided and comes back — the same digest cannot, but
     * the bookkeeping must not grow for the life of the device either. What is
     * gone from the pool is forgotten.
     */
    it('forgets what has left the pool', () => {
        startWaitingNotices();
        poll('aa');
        poll('aa');
        poll();
        expect(JSON.parse(window.localStorage.getItem('edet-announced') ?? '{}').ids).toEqual([]);
    });
});

/**
 * **A repayment has a deadline, and it is the creditor's signature that meets
 * it.** The sweep at the boundary marks an IOU still unpaid a default, so a
 * repayment of an IOU due today announced as "Waiting for you" reads as a
 * request that can wait — and a signature after the boundary is too late.
 */
describe('a repayment waiting on the creditor', () => {
    const REPAY = { Sale: { seller: { Member: 2 }, buyer: { Member: 1 }, amount: 30, maturity_epochs: 0, arb: null } };
    const owedToMe = (maturity: number) =>
        contractsList.set([
            {
                id: 7,
                debtor: 2,
                creditor: 1,
                outstanding: 30,
                original: 30,
                status: 'active',
                maturity_epoch: maturity,
                created_epoch: 0,
                accepted_epoch: 0,
                owed: 'creditor',
                community_part: 0,
                creditor_part: 30,
                covered: false,
                uncovered: 30,
            },
        ] as any);
    const repayEntry = (digest: string) => ({ ...entry(digest), tx: REPAY }) as PendingEntryView;
    const pollRepay = (digest: string) => pendingView.set({ awaiting_me: [repayEntry(digest)], mine: [] } as any);

    beforeEach(() => {
        networkView.set({ epoch: 100, dust: 0.01 } as any);
    });

    it('is announced with its date when the debt falls due today', () => {
        owedToMe(100);
        startWaitingNotices();
        pollRepay('cc');
        pollRepay('cc');
        expect(vi.mocked(notifyIfAway).mock.calls[0][0]).toBe('A sale paying down a debt due today needs your signature');
    });

    it('and tomorrow', () => {
        owedToMe(101);
        expect(repaymentDue(REPAY, get(contractsList), 1, 100, 0.01)).toBe('tomorrow');
    });

    it('reads the first live row the payment reaches, past a default it cures', () => {
        // A defaulted row nets first (its date is earliest), then one due today.
        owedToMe(100);
        const live = get(contractsList)[0];
        contractsList.set([
            { ...live, id: 3, outstanding: 10, original: 10, creditor_part: 10, uncovered: 10, status: 'expired', maturity_epoch: 90 },
            { ...live, id: 7, outstanding: 20, original: 20, creditor_part: 20, uncovered: 20 },
        ] as any);
        expect(repaymentDue(REPAY, get(contractsList), 1, 100, 0.01)).toBe('today');
    });

    it('is an ordinary request when the date is further out, the sale pays more, or the debt is the community’s', () => {
        owedToMe(110);
        expect(repaymentDue(REPAY, get(contractsList), 1, 100, 0.01)).toBeNull();
        owedToMe(100);
        // More than is owed: the rest is paid like any purchase.
        const more = { Sale: { ...REPAY.Sale, amount: 45, maturity_epochs: 30 } };
        expect(repaymentDue(more, get(contractsList), 1, 100, 0.01)).toBeNull();
        // A debt owed to the community is not the creditor's to net, so no
        // purchase of theirs repays it.
        const covered = get(contractsList).map((c) => ({ ...c, owed: 'purchase', community_part: 30, creditor_part: 0 }));
        expect(repaymentDue(REPAY, covered as any, 1, 100, 0.01)).toBeNull();
        // Paid to somebody else: not mine to sign.
        expect(repaymentDue(REPAY, get(contractsList), 3, 100, 0.01)).toBeNull();
        startWaitingNotices();
        poll('aa');
        poll('aa');
        expect(vi.mocked(notifyIfAway).mock.calls[0][0]).toBe('Waiting for you');
    });
});
