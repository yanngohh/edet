/**
 * **The acceptance rule signs nothing for a buyer in default.** A purchase the
 * community covers whole is held, never declined; an IOU is declined whatever
 * the score; a name on the trusted list is held, the name kept. Each case
 * pairs the buyer in default with the same buyer carrying none, whose request
 * the rule decides as it always has. The repayment lane, where this member is
 * the debtor, is untouched, and a decision records its label and the default.
 *
 * Mutations that bite: drop the default lane in `judgeEntry` (the covered
 * purchase and the trusted name are signed, the IOU from a well-backed buyer
 * is held); decline where the lane holds (the covered purchase and the
 * trusted name are declined); hold where it declines (the IOU waits); read the
 * capacity at its known half for the decline (the purchase a sealed capacity
 * may still cover is declined); drop `defaulted` from the corroboration's
 * comparison (a reading that declines on the score vouches for a decline on
 * the default); record no `inDefault` (the record carries no line).
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

vi.mock('../actors', async () => {
    const { writable } = await import('svelte/store');
    return {
        currentActorId: writable<number | null>(1),
        keyring: writable<Record<string, number[]>>({}),
        holdsSecret: (id: number) => id === 1,
        heldSecret: () => new Uint8Array(32),
        setNickname: () => {},
    };
});
vi.mock('../background', () => ({ notifySigned: vi.fn(async () => {}) }));
vi.mock('../corroborate', () => ({ corroborate: vi.fn(async () => true) }));
vi.mock('../submit', () => ({
    checkPending: vi.fn(async () => ({ ok: true })),
    signPending: vi.fn(async () => true),
    declinePending: vi.fn(async () => true),
    pendingCoverage: vi.fn(() => 'covers'),
    outcomeOf: vi.fn(async () => null),
    rejectionMessage: (code: string) => code,
}));

import * as submit from '../submit';
import { corroborate } from '../corroborate';
import { currentActorId } from '../actors';
import { contractsList, membersList, myMember, networkView, paramsView } from '../node';
import { autoDecisions, decisionInDefault, judgeEntry, processEntry, stopAcceptance, type Reading } from '../autosign';
import { acceptancePolicy, DEFAULT_POLICY, setPolicy } from '../policy';
import { resetPricing, subjectivePricing } from '../pricing';
import type { ContractView, MemberSummary, PendingEntryView } from '../api';

const DEFAULT = 40;

/** Member 2, well backed: the rule signs its covered purchase on the score. */
const buyer = (over: Partial<MemberSummary> = {}): MemberSummary => ({
    id: 2,
    address: `0x${'2'.repeat(40)}`,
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
const seller: MemberSummary = { ...buyer(), id: 1, address: `0x${'1'.repeat(40)}` };

const sale = (amount: number, maturity = 30) => ({
    Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount, maturity_epochs: maturity, arb: null },
});
let n = 0;
const entry = (tx: Record<string, any>): PendingEntryView =>
    ({
        digest: (++n).toString(16).padStart(64, '0'),
        tx,
        nonce: Array(16).fill(0),
        not_after_epoch: 130,
        required: [{ Member: 1 }, { Member: 2 }],
        min_sigs: 2,
        signed_by: [{ Member: 2 }],
        initiator: 2,
        created_secs: 0,
    }) as PendingEntryView;

/** The outcome of one request from `row`, read off the stores. */
const decide = async (row: MemberSummary, tx: Record<string, any>) => {
    membersList.set([seller, row]);
    vi.mocked(submit.signPending).mockClear();
    vi.mocked(submit.declinePending).mockClear();
    return processEntry(entry(tx));
};

const reading = (row: MemberSummary): Reading => ({
    net: { cover_horizon_epochs: 365, dust: 0.01, min_maturity_epochs: 30 },
    params: { governed: [{ key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null }] } as any,
    row,
    book: { owed: [], owes: [], is_validator: false },
});

/** A row member 2 left unpaid, owed to member 1. */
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

beforeEach(() => {
    // What an earlier case signed is drawn on nobody here.
    stopAcceptance();
    vi.clearAllMocks();
    vi.mocked(submit.checkPending).mockResolvedValue({ ok: true });
    vi.mocked(submit.signPending).mockResolvedValue(true);
    vi.mocked(submit.declinePending).mockResolvedValue(true);
    vi.mocked(corroborate).mockResolvedValue(true);
    currentActorId.set(1);
    paramsView.set({ governed: [{ key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null }] } as any);
    networkView.set({ epoch: 100, cover_horizon_epochs: 365, min_maturity_epochs: 30, dust: 0.01 } as any);
    myMember.set({ id: 1, is_validator: false, owed: [], owes: [] } as any);
    contractsList.set([]);
    autoDecisions.set([]);
    window.localStorage.clear();
    setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000 });
    resetPricing();
});

describe('a buyer in default', () => {
    it('is held on a purchase the community covers whole, never declined; the same buyer clean is signed', async () => {
        expect(await decide(buyer(), sale(30))).toBe('signed');
        expect(await decide(buyer({ open_default: DEFAULT }), sale(30))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
        expect(judgeEntry(sale(30), 1, get(acceptancePolicy), reading(buyer({ open_default: DEFAULT })), get(subjectivePricing))).toMatchObject({
            held: 'in-default',
        });
    });

    it('is declined on an IOU whatever the score; the same buyer clean waits', async () => {
        // Capacity 20 under 30, scoring 0.08: an IOU the rule leaves for the
        // member under the decline threshold.
        expect(await decide(buyer({ capacity: 20 }), sale(30))).toBe('left');
        expect(await decide(buyer({ capacity: 20, open_default: DEFAULT }), sale(30))).toBe('declined');
        expect(submit.declinePending).toHaveBeenCalledOnce();
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('is held on a trusted name, which signs the same buyer clean', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 0, trusted: [{ member: 2, maxAmount: 100 }] });
        const stranger = { capacity: 0, backing: 0, debt: 0, d_in: 0, d_out: 0 };
        expect(await decide(buyer(stranger), sale(30))).toBe('signed');
        expect(await decide(buyer({ ...stranger, open_default: DEFAULT }), sale(30))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
        // The name is kept: once the default is cured it signs again.
        expect(await decide(buyer(stranger), sale(30))).toBe('signed');
    });

    it('is declined only on a purchase known to leave an IOU', () => {
        const sealed = (row: MemberSummary): Reading => ({
            ...reading(row),
            params: {
                governed: [
                    { key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null },
                    { key: 'SealAmounts', value: 1, min: 0, max: 1, last_amend_epoch: null },
                ],
            } as any,
        });
        const judged = (row: MemberSummary, amount: number) =>
            judgeEntry(sale(amount), 1, get(acceptancePolicy), sealed(row), get(subjectivePricing));
        // A capacity served as 32 lies in (16, 32]: 30 may be covered, 40 is not.
        expect(judged(buyer({ capacity: 32, open_default: DEFAULT }), 30)).toMatchObject({ held: 'in-default' });
        expect(judged(buyer({ capacity: 32, open_default: DEFAULT }), 40)).toMatchObject({ band: 'reject', defaulted: true });
        // A capacity this node did not serve says nothing either way.
        expect(judged(buyer({ capacity: undefined, open_default: DEFAULT }), 40)).toMatchObject({ held: 'in-default' });
    });

    it('is a default above dust only', async () => {
        expect(await decide(buyer({ open_default: 0.01 }), sale(30))).toBe('signed');
    });

    it('leaves the repayment lane alone: its creditor buying back what this member owes is signed', async () => {
        const owe: ContractView = { ...unpaid(9, 30, 130), debtor: 1, creditor: 2, status: 'active' };
        myMember.set({ id: 1, is_validator: false, owed: [], owes: [owe] } as any);
        expect(await decide(buyer({ open_default: DEFAULT }), sale(30, 0))).toBe('signed');
        expect(get(autoDecisions)[0].repayment).toBe(true);
    });

    it('is vouched for only by readings that decline on the default too', async () => {
        expect(await decide(buyer({ capacity: 20, open_default: DEFAULT }), sale(30))).toBe('declined');
        const agrees = vi.mocked(corroborate).mock.calls[0][3] as (r: Reading) => boolean;
        expect(agrees(reading(buyer({ capacity: 20, open_default: DEFAULT })))).toBe(true);
        // A reading of the same buyer clean, past the decline threshold on the
        // score: a decline too, for another reason.
        const past = buyer({ capacity: 20, backing: 100, debt: 0, d_in: 0, d_out: 0 });
        expect(judgeEntry(sale(30), 1, get(acceptancePolicy), reading(past), get(subjectivePricing))).toMatchObject({ band: 'reject' });
        expect(agrees(reading(past))).toBe(false);
    });
});

describe('the record of a decline on a default', () => {
    it('carries the label and the default, dated where this device holds every row of it', async () => {
        contractsList.set([unpaid(5, 25, 70), unpaid(6, 15, 80)]);
        expect(await decide(buyer({ capacity: 0, backing: 0, open_default: DEFAULT }), sale(30))).toBe('declined');
        const [d] = get(autoDecisions);
        expect(d.label).toBe('in-default');
        expect(decisionInDefault(d)).toEqual({ amount: DEFAULT, rounded: false, since: 70 });
    });

    it('is undated where the rows this device holds are not all of it', async () => {
        contractsList.set([unpaid(5, 25, 70)]);
        expect(await decide(buyer({ capacity: 0, backing: 0, open_default: DEFAULT }), sale(30))).toBe('declined');
        expect(decisionInDefault(get(autoDecisions)[0])).toEqual({ amount: DEFAULT, rounded: false, since: null });
    });

    it('says nothing of a default on a decision about a clean buyer', async () => {
        expect(await decide(buyer(), sale(30))).toBe('signed');
        expect(get(autoDecisions)[0].inDefault).toBeUndefined();
        expect(get(autoDecisions)[0].label).toBeUndefined();
    });
});
