/**
 * The waiting notice and the acceptance rule on the same polls, as they run
 * on a device left in the background.
 *
 * The rule signs, and its signature asks for a poll at once
 * (`submit.ts::refreshSoon`). That poll is the union of every declared node's
 * pool, and the other nodes' copies are the ones read up to ten seconds
 * earlier (`node.ts::pendingEverywhere`), so the request it just signed is
 * still listed as awaiting this member. Walked on a handset: "Signed for you",
 * then "Waiting for you" for the same purchase 388 ms later. What the rule
 * took is the rule's to say, not the pool's.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../actors', async () => {
    const { writable } = await import('svelte/store');
    return {
        currentActorId: writable<number | null>(1),
        keyring: writable({}),
        holdsSecret: (id: number) => id === 1,
        heldSecret: () => new Uint8Array(32),
        setNickname: () => {},
    };
});

vi.mock('../background', () => ({
    notifySigned: vi.fn(async () => {}),
    notifyIfAway: vi.fn(async () => {}),
    CHANNEL_WAITING: 'edet-waiting',
    CHANNEL_PAYMENTS: 'edet-payments',
    CHANNEL_NEWCOMERS: 'edet-newcomers',
}));

vi.mock('../corroborate', () => ({ corroborate: vi.fn(async () => true) }));

vi.mock('../submit', () => ({
    checkPending: vi.fn(async () => ({ ok: true })),
    signPending: vi.fn(async () => true),
    declinePending: vi.fn(async () => true),
    pendingCoverage: vi.fn(() => 'covers'),
    outcomeOf: vi.fn(async () => null),
    rejectionMessage: (code: string) => code,
}));

import { addMessages, init } from 'svelte-i18n';
import * as submit from '../submit';
import { notifyIfAway, notifySigned } from '../background';
import { currentActorId } from '../actors';
import { contractsList, firstLoadDone, membersList, myMember, networkView, nodeUp, paramsView, pendingView } from '../node';
import { autoDecisions, startAcceptance, stopAcceptance } from '../autosign';
import { resetWaitingForTests, startWaitingNotices, stopWaitingNotices } from '../waiting';
import { DEFAULT_POLICY, setPolicy } from '../policy';
import { resetPricing } from '../pricing';
import type { MemberSummary, PendingEntryView } from '../api';

import en from '../../locales/en.json';
addMessages('en', en as any);
init({ fallbackLocale: 'en', initialLocale: 'en' });

const member = (id: number): MemberSummary =>
    ({
        id,
        address: `0x${String(id).repeat(40).slice(0, 40)}`,
        keys: ['aa'.repeat(32)],
        status: 'active',
        capacity: 4950,
        backing: 5000,
        debt: 50,
        balance: 0,
        open_default: 0,
        d_in: 80,
        d_out: 80,
    }) as MemberSummary;

// Member 2 buys from me (member 1), covered whole by a backed buyer.
const sale = (amount: number): PendingEntryView =>
    ({
        digest: `${amount}`.padStart(64, '0'),
        tx: { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount, maturity_epochs: 30, arb: null } },
        nonce: Array(16).fill(0),
        not_after_epoch: 30,
        required: [{ Member: 1 }, { Member: 2 }],
        min_sigs: 2,
        signed_by: [{ Member: 2 }],
        initiator: 2,
        created_secs: 0,
    }) as PendingEntryView;

const settle = async () => {
    for (let i = 0; i < 10; i++) await new Promise((r) => setTimeout(r, 0));
};

const poll = (...entries: PendingEntryView[]) => pendingView.set({ awaiting_me: entries, mine: [] } as any);

beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(submit.checkPending).mockResolvedValue({ ok: true });
    vi.mocked(submit.signPending).mockResolvedValue(true);
    window.localStorage.clear();
    currentActorId.set(1);
    membersList.set([member(1), member(2)]);
    paramsView.set({ governed: [{ key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null }] } as any);
    networkView.set({ epoch: 100, cover_horizon_epochs: 365, min_maturity_epochs: 30, dust: 0.01 } as any);
    myMember.set({ id: 1, is_validator: false, owed: [], owes: [] } as any);
    contractsList.set([]);
    autoDecisions.set([]);
    setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 100 });
    resetPricing();
    resetWaitingForTests();
    pendingView.set(null);
    firstLoadDone.set(true);
    nodeUp.set(true);
    startAcceptance();
    startWaitingNotices();
});

afterEach(() => {
    stopWaitingNotices();
    stopAcceptance();
    resetWaitingForTests();
});

describe('a request the rule signed', () => {
    it('is not announced as waiting when a stale copy outlives the signature', async () => {
        const req = sale(30);
        poll(req);
        await settle();
        expect(notifySigned).toHaveBeenCalledOnce();
        // The poll the signature asked for, the other nodes' copies not yet
        // read again.
        poll(req);
        await settle();
        expect(notifyIfAway).not.toHaveBeenCalled();
    });

    /** Nor while it is being signed: a slow dry run or signature spans a poll. */
    it('is not announced while the rule is still deciding it', async () => {
        let release: (ok: boolean) => void = () => {};
        vi.mocked(submit.signPending).mockImplementationOnce(() => new Promise((r) => (release = r)));
        const req = sale(30);
        poll(req);
        await settle();
        poll(req);
        await settle();
        expect(notifyIfAway).not.toHaveBeenCalled();
        release(true);
        await settle();
        expect(notifySigned).toHaveBeenCalledOnce();
        expect(notifyIfAway).not.toHaveBeenCalled();
    });
});

describe('a request the rule did not take', () => {
    /** Above the member's ceiling it is left for them, and they are told. */
    it('is announced on the poll after the rule left it', async () => {
        const req = sale(500);
        poll(req);
        await settle();
        expect(notifySigned).not.toHaveBeenCalled();
        poll(req);
        await settle();
        expect(notifyIfAway).toHaveBeenCalledOnce();
    });

    /** A signature the node refused is the member's to decide by hand. */
    it('is announced when the rule signed and the node refused', async () => {
        vi.mocked(submit.signPending).mockResolvedValueOnce(false);
        const req = sale(30);
        poll(req);
        await settle();
        poll(req);
        await settle();
        expect(notifyIfAway).toHaveBeenCalledOnce();
    });
});
