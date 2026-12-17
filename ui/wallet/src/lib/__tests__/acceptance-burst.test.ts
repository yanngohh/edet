/**
 * **The acceptance rule bounds a burst, not only a request.**
 *
 * Every figure the rule decides on is the last poll's, and one poll can carry
 * many requests from one buyer. Judged one by one against that reading, a
 * buyer covered for 4,950 who posts five purchases of 4,950 was covered five
 * times, and a name trusted for 100 who posts ten purchases of 100 was trusted
 * for 1,000. What the rule signed a second ago is read as already drawn until
 * a reading shows it (`autosign.ts::granted`), and a request it pushes over is
 * LEFT for the member, never declined on the stale figure.
 *
 * Mutation that bites: judge with `drawn = 0` in `processEntry` (drop the
 * fold) and the first case signs all five, the trusted case all ten.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';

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
vi.mock('../background', () => ({ notifySigned: vi.fn(async () => {}) }));
// Whether the validators vouch for the reading is `corroborate.test.ts`'s
// subject; here every reading is vouched for.
vi.mock('../corroborate', () => ({ corroborate: vi.fn(async () => true) }));
vi.mock('../submit', () => ({
    checkPending: vi.fn(async () => ({ ok: true })),
    signPending: vi.fn(async () => true),
    declinePending: vi.fn(async () => true),
    // Whether a served digest covers what it shows is `blind-signing.test.ts`'s
    // subject; these fixtures carry placeholder digests.
    pendingCoverage: vi.fn(() => 'covers'),
    outcomeOf: vi.fn(async () => null),
    rejectionMessage: (code: string) => code,
}));

import * as submit from '../submit';
import { currentActorId } from '../actors';
import { firstLoadDone, membersList, myMember, networkView, nodeUp, paramsView, pendingView, readingStartedAt } from '../node';
import { grantedTo, noteSigned, processEntry, settleGrants, startAcceptance, stopAcceptance } from '../autosign';
import { DEFAULT_POLICY, setPolicy } from '../policy';
import { resetPricing } from '../pricing';
import type { MemberSummary, PendingEntryView } from '../api';

/** A buyer the community backs well: capacity 4,950, scoring in the accept band. */
const member = (id: number, over: Partial<MemberSummary> = {}): MemberSummary => ({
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
    ...over,
});

/** The `i`th purchase member 2 asks member 1 to sign, each its own digest. */
const entry = (i: number, amount: number): PendingEntryView =>
    ({
        digest: i.toString(16).padStart(2, '0').repeat(32),
        tx: { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount, maturity_epochs: 30, arb: null } },
        nonce: Array(16).fill(0),
        not_after_epoch: 130,
        required: [{ Member: 1 }, { Member: 2 }],
        min_sigs: 2,
        signed_by: [{ Member: 2 }],
        initiator: 2,
        created_secs: 0,
    }) as PendingEntryView;

const signedAmounts = () =>
    vi.mocked(submit.signPending).mock.calls.map(([e]) => (e as PendingEntryView).tx.Sale.amount as number);

/** One judged after another, as a sweep walks one poll. */
async function inOnePoll(entries: PendingEntryView[]): Promise<string[]> {
    const out: string[] = [];
    for (const e of entries) out.push(await processEntry(e));
    return out;
}

/** Let a sweep started by a store update run to its end. */
async function flush(): Promise<void> {
    for (let i = 0; i < 30; i++) await new Promise((r) => setTimeout(r, 0));
}

beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(submit.signPending).mockResolvedValue(true);
    vi.mocked(submit.outcomeOf).mockResolvedValue(null);
    // Forgets every grant, as the app's teardown does.
    stopAcceptance();
    currentActorId.set(1);
    membersList.set([member(1), member(2)]);
    paramsView.set({ governed: [{ key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null }] } as any);
    networkView.set({ epoch: 100, cover_horizon_epochs: 365, min_maturity_epochs: 30, dust: 0.01 } as any);
    myMember.set({ id: 1, is_validator: false, owed: [], owes: [] } as any);
    readingStartedAt.set(0);
    window.localStorage.clear();
    resetPricing();
    setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 5_000 });
});

describe('a burst from one buyer in one poll', () => {
    it('signs the first of five purchases at the whole capacity and leaves the other four', async () => {
        const out = await inOnePoll([1, 2, 3, 4, 5].map((i) => entry(i, 4950)));
        expect(out).toEqual(['signed', 'left', 'left', 'left', 'left']);
        expect(signedAmounts()).toEqual([4950]);
        // Left, never declined: the figure that would say no is stale.
        expect(submit.declinePending).not.toHaveBeenCalled();
        expect(grantedTo(1, 2)).toBe(4950);
    });

    it('leaves the second of two', async () => {
        expect(await inOnePoll([entry(1, 4950), entry(2, 4950)])).toEqual(['signed', 'left']);
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    it('covers each request by what the ones before it left of the capacity', async () => {
        // 2,000 + 2,000 fit in 4,950; a third does not, and a 900 after it does.
        const out = await inOnePoll([entry(1, 2000), entry(2, 2000), entry(3, 2000), entry(4, 900)]);
        expect(out).toEqual(['signed', 'signed', 'left', 'signed']);
        expect(signedAmounts().reduce((a, b) => a + b, 0)).toBeLessThanOrEqual(4950);
    });

    it('keeps a signature the node said it did not take', async () => {
        vi.mocked(submit.signPending).mockResolvedValueOnce(false);
        expect(await inOnePoll([entry(1, 4950), entry(2, 4950)])).toEqual(['failed', 'left']);
    });

    it('counts a purchase signed by hand', async () => {
        noteSigned(entry(1, 4950));
        expect(await processEntry(entry(2, 4950))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('does not count a request against itself', async () => {
        noteSigned(entry(1, 4950));
        // The same request met again (the inbox signed it, the list still
        // names it): it is not drawn twice by being asked about.
        expect(await processEntry(entry(1, 4950))).toBe('signed');
    });
});

describe('a trusted name over a burst', () => {
    beforeEach(() => {
        // Nobody backs them: signed on the name alone.
        membersList.set([member(1), member(2, { capacity: 0, backing: 0, debt: 0 })]);
    });

    it('signs one of ten requests at a ceiling of 100', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 5_000, trusted: [{ member: 2, maxAmount: 100 }] });
        const out = await inOnePoll(Array.from({ length: 10 }, (_, i) => entry(i + 1, 100)));
        expect(out).toEqual(['signed', ...Array(9).fill('left')]);
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    it('signs as many as the ceiling holds', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 5_000, trusted: [{ member: 2, maxAmount: 250 }] });
        expect(await inOnePoll([1, 2, 3].map((i) => entry(i, 100)))).toEqual(['signed', 'signed', 'left']);
    });

    it('leaves, never declines, a name the score would decline', async () => {
        // Drawn to their limit: 1.00 on the score, signed on the name.
        membersList.set([member(1), member(2, { capacity: 0, backing: 5000, debt: 5000 })]);
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 5_000, trusted: [{ member: 2, maxAmount: 100 }] });
        expect(await inOnePoll([entry(1, 100), entry(2, 100)])).toEqual(['signed', 'left']);
        expect(submit.declinePending).not.toHaveBeenCalled();
    });
});

describe('what releases a grant', () => {
    it('the ledger refusing it', async () => {
        await processEntry(entry(1, 4950));
        vi.mocked(submit.outcomeOf).mockResolvedValue('rejected');
        await settleGrants(1_000);
        expect(grantedTo(1, 2)).toBe(0);
        expect(await processEntry(entry(2, 4950))).toBe('signed');
    });

    it('a reading begun after the commit was seen, and not one begun before', async () => {
        await processEntry(entry(1, 4950));
        vi.mocked(submit.outcomeOf).mockResolvedValue('ok');
        readingStartedAt.set(900);
        await settleGrants(1_000);
        // Committed, but the stores are still the poll that began at 900.
        expect(grantedTo(1, 2)).toBe(4950);
        expect(await processEntry(entry(2, 4950))).toBe('left');
        readingStartedAt.set(1_001);
        await settleGrants(1_100);
        expect(grantedTo(1, 2)).toBe(0);
    });

    it("the reading's epoch passing the entry's window, without asking", async () => {
        await processEntry(entry(1, 4950));
        networkView.set({ epoch: 131, cover_horizon_epochs: 365, min_maturity_epochs: 30, dust: 0.01 } as any);
        await settleGrants(1_000);
        expect(grantedTo(1, 2)).toBe(0);
        expect(submit.outcomeOf).not.toHaveBeenCalled();
    });

    it('nothing while the ledger has not decided, or the node does not say', async () => {
        await processEntry(entry(1, 4950));
        for (const status of [null, 'unknown', 'pending'] as const) {
            vi.mocked(submit.outcomeOf).mockResolvedValue(status);
            await settleGrants(1_000);
            expect(grantedTo(1, 2)).toBe(4950);
        }
    });
});

describe('through the sweep', () => {
    it('signs one of five in a poll, the next only once a reading shows the first', async () => {
        firstLoadDone.set(true);
        nodeUp.set(true);
        startAcceptance();
        const five = [1, 2, 3, 4, 5].map((i) => entry(i, 4950));
        pendingView.set({ awaiting_me: five, mine: [] } as any);
        await flush();
        expect(signedAmounts()).toEqual([4950]);

        // The next poll still lists the four, read before the commit.
        readingStartedAt.set(1);
        pendingView.set({ awaiting_me: five.slice(1), mine: [] } as any);
        await flush();
        expect(submit.signPending).toHaveBeenCalledTimes(1);

        // The ledger committed it, and a poll begun after that has landed:
        // its figures carry the first purchase, and the rule reads them.
        vi.mocked(submit.outcomeOf).mockResolvedValue('ok');
        pendingView.set({ awaiting_me: five.slice(1), mine: [] } as any);
        await flush();
        expect(submit.signPending).toHaveBeenCalledTimes(1);
        membersList.set([member(1), member(2)]);
        readingStartedAt.set(Date.now() + 1);
        pendingView.set({ awaiting_me: five.slice(1), mine: [] } as any);
        await flush();
        expect(submit.signPending).toHaveBeenCalledTimes(2);
        expect(submit.declinePending).not.toHaveBeenCalled();
        stopAcceptance();
    });
});
