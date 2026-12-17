/**
 * The acceptance engine through its sweep, in a module of its own: a sweep
 * another file's case leaves waiting on a fake timer holds the engine for
 * every case after it, which is the very failure probed here.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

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

// The notification is the one thing the engine does that leaves this device,
// so it is observed rather than let through: `background.ts` has its own gate
// for what it puts on screen (`background.test.ts`).
vi.mock('../background', () => ({ notifySigned: vi.fn(async () => {}) }));

// Whether the validators vouch for the reading is `corroborate.test.ts`'s
// subject; here every reading is vouched for, and what is tested is the
// decision the rule makes on it.
vi.mock('../corroborate', () => ({ corroborate: vi.fn(async () => true) }));

vi.mock('../submit', () => ({
    checkPending: vi.fn(async () => ({ ok: true })),
    signPending: vi.fn(async () => true),
    declinePending: vi.fn(async () => true),
    // Whether a served digest covers what it shows is `blind-signing.test.ts`'s
    // subject; these fixtures carry placeholder digests.
    pendingCoverage: vi.fn(() => 'covers'),
    // A sweep asks what became of what it signed (`settleGrants`); a burst is
    // `acceptance-burst.test.ts`'s subject, and here nothing is decided yet.
    outcomeOf: vi.fn(async () => null),
    rejectionMessage: (code: string) => code,
}));

import * as submit from '../submit';
import { notifySigned } from '../background';
import { corroborate } from '../corroborate';
import { currentActorId } from '../actors';
import { firstLoadDone, membersList, myMember, networkView, nodeUp, paramsView, pendingView } from '../node';
import { autoDecisions, GRANT_SILENCE_POLLS, grantedTo, judgeEntry, noteSigned, processEntry, repaysMyDebt, scoredDebtor, settleGrants, startAcceptance, stopAcceptance, type Reading } from '../autosign';
import { acceptancePolicy, DEFAULT_POLICY, setPolicy } from '../policy';
import { resetPricing, setPricing, subjectivePricing } from '../pricing';
import type { ContractView, MemberSummary, PendingEntryView } from '../api';

const member = (id: number, over: Partial<MemberSummary> = {}): MemberSummary => ({
    id,
    address: `0x${String(id).repeat(40).slice(0, 40)}`,
    keys: ['aa'.repeat(32)],
    status: 'active',
    // A buyer the community has put real backing behind. Backing is what
    // confidence reads, and the scale is `K·V_base` — so "trusted" has to
    // mean several multiples of the denomination rather than exactly one, or
    // this fixture scores mid-band and every assertion below reads as a hold.
    // The residual capacity beside it has the covered debt taken off.
    capacity: 4950,
    backing: 5000,
    debt: 50,
    balance: 0,
    open_default: 0,
    d_in: 80,
    d_out: 80,
    ...over,
});

const entry = (tx: Record<string, any>): PendingEntryView =>
    ({
        digest: 'ab'.repeat(32),
        tx,
        nonce: Array(16).fill(0),
        not_after_epoch: 30,
        required: [{ Member: 1 }, { Member: 2 }],
        min_sigs: 2,
        signed_by: [{ Member: 2 }],
        initiator: 2,
        created_secs: 0,
    }) as PendingEntryView;

// A purchase where member 2 buys from me (member 1): I grant the credit.
const SALE = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 30, arb: null } };

/** One node's reading, as the stores below hold it: a backed buyer, an empty
 *  book, a thirty-epoch chain term unless a case says otherwise. */
const reading = (net: { min_maturity_epochs?: number } = {}): Reading => ({
    net: { cover_horizon_epochs: 365, dust: 0.01, min_maturity_epochs: 30, ...net },
    params: { governed: [{ key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null }] } as any,
    row: member(2),
    book: { owed: [], owes: [], is_validator: false },
});

beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(submit.checkPending).mockResolvedValue({ ok: true });
    vi.mocked(submit.signPending).mockResolvedValue(true);
    vi.mocked(submit.declinePending).mockResolvedValue(true);
    currentActorId.set(1);
    membersList.set([member(1), member(2)]);
    paramsView.set({ governed: [{ key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null }] } as any);
    // The horizon the engine checks every term against, and the dust an open
    // default is compared with — both off `/network`.
    networkView.set({ epoch: 100, cover_horizon_epochs: 365, min_maturity_epochs: 30, dust: 0.01 } as any);
    // My own book, as the node serves it to me: I owe nobody, and nobody owes
    // me. A sale's lane is read off it (`lib/repay.ts`).
    myMember.set({ id: 1, is_validator: false, owed: [], owes: [] } as any);
    autoDecisions.set([]);
    window.localStorage.clear();
    // The engine is OFF by default and signs nothing without an amount
    // ceiling (`policy.ts`), so these tests opt in explicitly. The two
    // defaults have gates of their own in `risk.test.ts` and below.
    setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000 });
    resetPricing();
});

/**
 * **A request is decided, not dropped, when a read before the signature
 * fails.** The node refuses a dry run for its read budget (`check: 429`)
 * on a busy box, and the request is the same request a poll later: it is
 * asked again, never marked handled for the life of the page.
 */
describe('a read that fails before the signature', () => {
    const settle = async () => {
        for (let i = 0; i < 10; i++) await new Promise((r) => setTimeout(r, 0));
    };

    it('leaves the request for the next poll', async () => {
        const request = { ...entry(SALE), digest: 'ef'.repeat(32) };
        vi.mocked(submit.checkPending).mockRejectedValueOnce(new Error('check: 429'));
        firstLoadDone.set(true);
        nodeUp.set(true);
        startAcceptance();
        const signed = () => vi.mocked(submit.signPending).mock.calls.filter(([e]) => e.digest === request.digest).length;
        pendingView.set({ awaiting_me: [request], mine: [] } as any);
        await settle();
        expect(vi.mocked(submit.checkPending).mock.calls.some(([e]) => e.digest === request.digest)).toBe(true);
        expect(signed()).toBe(0);
        pendingView.set({ awaiting_me: [request], mine: [] } as any);
        await settle();
        expect(signed()).toBe(1);
        stopAcceptance();
    });
});
