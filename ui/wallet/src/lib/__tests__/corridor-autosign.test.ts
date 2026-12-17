/**
 * **A payment arriving through a corridor is a sale of this member's, the
 * corridor row the buyer.** The acceptance rule judges it as any request is
 * (the row's standing, the amount ceiling, trusted names, the term rules) and
 * signs through the unchanged `/pending/sign`, and what it cannot read it
 * leaves: a mirror whose evidence does not say what it shows, a reading in
 * which the row is not the corridor to the partner named, a row nobody has
 * backed.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';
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
vi.mock('../background', () => ({ notifySigned: vi.fn(async () => {}) }));
vi.mock('../corroborate', () => ({ corroborate: vi.fn(async () => true) }));
vi.mock('../confirm', () => ({ confirmPublic: vi.fn(async () => 'confirmed') }));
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
import { confirmPublic } from '../confirm';
import { corridorsList, membersList, myMember, networkView, paramsView } from '../node';
import { autoDecisions, judgeEntry, processEntry, stopAcceptance, type Reading } from '../autosign';
import { DEFAULT_POLICY, setPolicy } from '../policy';
import { resetPricing, subjectivePricing } from '../pricing';
import type { MemberSummary } from '../api';
import { KEY_HEX, OURS, PAID_MINOR, PARTNER, corridorRow, evidenceOf, mirrorEntry, mirrorTx, pageOf, pagePath, sendRow } from './helpers/corridor';

/** The corridor row (member 5): a community's position toward the partner, served exact. */
const row = (over: Partial<MemberSummary> = {}): MemberSummary => ({
    id: 5,
    address: '0x' + '55'.repeat(20),
    keys: [],
    status: 'active',
    corridor: PARTNER,
    capacity: 4950,
    backing: 5000,
    debt: 50,
    balance: 0,
    open_default: 0,
    d_in: 80,
    d_out: 80,
    ...over,
});
const me = (): MemberSummary => ({ ...row({ id: 1, corridor: null, keys: [KEY_HEX] }) });

beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(submit.checkPending).mockResolvedValue({ ok: true });
    vi.mocked(submit.signPending).mockResolvedValue(true);
    vi.mocked(submit.declinePending).mockResolvedValue(true);
    vi.mocked(confirmPublic).mockResolvedValue('confirmed');
    membersList.set([me(), row()]);
    // The corridor as `/corridors` lists it: a payment from the partner pays 0.98 here.
    corridorsList.set([corridorRow()]);
    paramsView.set({ governed: [{ key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null }] } as any);
    networkView.set({ chain_id: OURS, epoch: 100, cover_horizon_epochs: 365, min_maturity_epochs: 30, dust: 0.01 } as any);
    // My own book, with my key: a mirror names the key its beneficiary signs by.
    myMember.set({ id: 1, keys: [KEY_HEX], is_validator: false, owed: [], owes: [] } as any);
    autoDecisions.set([]);
    // What one case signed draws on the row in the next: each starts with nothing signed.
    stopAcceptance();
    window.localStorage.clear();
    setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000 });
    resetPricing();
});

describe('a mirror, under the acceptance rule', () => {
    it('signs a payment from a corridor whose standing covers it, through the unchanged sign', async () => {
        expect(await processEntry(mirrorEntry())).toBe('signed');
        expect(submit.signPending).toHaveBeenCalledOnce();
        const [d] = get(autoDecisions);
        expect(d.band).toBe('accept');
        expect(d.debtor).toBe(5);
        // The record keeps the transaction as the entry carries it.
        expect(Object.keys(d.tx)[0]).toBe('CorridorMirror');
        // On the corridors the validators confirmed.
        expect(confirmPublic).toHaveBeenCalledWith('corridors', [corridorRow()]);
    });

    /**
     * **What it says it pays here is held to this ledger's rate**: a figure
     * the rate does not give is a contradiction, neither signed nor declined;
     * one it cannot check, or a rate the validators did not confirm, is left.
     */
    /**
     * **The evidence is a page the node shares across the numbers on it**: the
     * rule reads the row of the mirror's own number, so another number's
     * amount before it neither pays nor contradicts.
     */
    it('signs a payment whose evidence is a shared page, at its own row', async () => {
        const shared = evidenceOf(pageOf(2, [sendRow({ n: 2, sender: 77, amount_minor: 9_999 }), sendRow(), sendRow({ n: 4 })]));
        expect(await processEntry(mirrorEntry(mirrorTx({ evidence: shared })))).toBe('signed');
        expect(submit.signPending).toHaveBeenCalledOnce();
    });

    it('neither signs nor declines a payment whose figure here is not what the rate gives', async () => {
        const inflated = mirrorEntry(mirrorTx(), { corridor: { partner: PARTNER, n: 3, amount_paid_minor: PAID_MINOR + 100 } });
        expect(await processEntry(inflated)).toBe('left');
        // Even from a corridor in default, which the rule would otherwise decline.
        membersList.set([me(), row({ capacity: 0, backing: 0, open_default: 40 })]);
        expect(await processEntry(inflated)).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    /** **A mirror signed at a rate the ledger no longer has** is refused there
     *  (`ET-COR-014`): the rule neither signs nor declines it, whatever figure
     *  its own rate gives. */
    it('neither signs nor declines a payment that signs another rate than this ledger’s', async () => {
        const stale = mirrorEntry(mirrorTx({ rate_ppb: 1_000_000_000 }), {
            corridor: { partner: PARTNER, n: 3, rate_ppb: 1_000_000_000, amount_paid_minor: 4250 },
        });
        expect(await processEntry(stale)).toBe('left');
        membersList.set([me(), row({ capacity: 0, backing: 0, open_default: 40 })]);
        expect(await processEntry(stale)).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    it('leaves a payment whose rate it cannot read or the validators did not confirm', async () => {
        corridorsList.set(null);
        expect(await processEntry(mirrorEntry())).toBe('left');
        corridorsList.set([corridorRow()]);
        vi.mocked(confirmPublic).mockResolvedValueOnce('unconfirmed');
        expect(await processEntry(mirrorEntry())).toBe('left');
        vi.mocked(confirmPublic).mockResolvedValueOnce('contradicted');
        expect(await processEntry(mirrorEntry())).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    it('judges the payment at what it pays here, not at the partner’s amount', async () => {
        // The partner's 42.50 pays 41.65 here: a trusted ceiling of 42 signs it,
        // which it would not at one to one.
        membersList.set([me(), row({ capacity: 0, backing: 0, debt: 0, d_in: 0, d_out: 0 })]);
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000, trusted: [{ member: 5, maxAmount: 42 }] });
        expect(await processEntry(mirrorEntry())).toBe('signed');
    });

    it('reads the row exact, whatever the chain seals: a rounded row would be scored at its bound', async () => {
        paramsView.set({ governed: [{ key: 'SealAmounts', value: 1, min: 0, max: 1, last_amend_epoch: null }, { key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null }] } as any);
        // 4950 capacity covers 42.50 whole either way; the point is the row is not halved.
        membersList.set([me(), row({ capacity: 60, backing: 5000 })]);
        expect(await processEntry(mirrorEntry())).toBe('signed');
    });

    it('leaves a payment above what the row’s capacity covers, for the member to read', async () => {
        membersList.set([me(), row({ capacity: 10 })]);
        expect(await processEntry(mirrorEntry())).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    it('leaves a corridor nobody has backed yet: a cold start is for a person to judge', async () => {
        membersList.set([me(), row({ capacity: 0, backing: 0, debt: 0, d_in: 0, d_out: 0 })]);
        expect(await processEntry(mirrorEntry())).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    it('signs a corridor nobody has backed when its name is trusted, up to the ceiling', async () => {
        membersList.set([me(), row({ capacity: 0, backing: 0, debt: 0, d_in: 0, d_out: 0 })]);
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000, trusted: [{ member: 5, maxAmount: 50 }] });
        expect(await processEntry(mirrorEntry())).toBe('signed');
        vi.clearAllMocks();
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000, trusted: [{ member: 5, maxAmount: 40 }] });
        expect(await processEntry(mirrorEntry())).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('declines a corridor in default, on the evidence', async () => {
        membersList.set([me(), row({ capacity: 0, backing: 0, open_default: 40 })]);
        expect(await processEntry(mirrorEntry())).toBe('declined');
        expect(submit.declinePending).toHaveBeenCalledOnce();
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('holds the amount ceiling and the term rules like any sale', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 10 });
        expect(await processEntry(mirrorEntry())).toBe('left');
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000 });
        // Past the cover horizon the community covers none of it.
        expect(await processEntry(mirrorEntry(mirrorTx({ maturity_epochs: 400 })))).toBe('left');
        // And past the member's own longest term, three of the chain's.
        expect(await processEntry(mirrorEntry(mirrorTx({ maturity_epochs: 200 })))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('is off with the rule', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: false, maxAmount: 1_000 });
        expect(await processEntry(mirrorEntry())).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('leaves a mirror whose evidence does not say what it shows, or that is not to this member', async () => {
        // The body names another beneficiary than this member's key.
        const elsewhere = mirrorTx({ evidence: evidenceOf(pageOf(3, [sendRow({ beneficiary: 'c1'.repeat(32) })])) });
        expect(await processEntry(mirrorEntry(elsewhere))).toBe('left');
        // The page holds no row of the number the transaction names.
        expect(await processEntry(mirrorEntry(mirrorTx({ evidence: evidenceOf(pageOf(4, [sendRow({ n: 4 })])) })))).toBe('left');
        // The page's path does not cover that number.
        const uncovered = evidenceOf(pageOf(3, [sendRow()]), { path: pagePath(4, 8) });
        expect(await processEntry(mirrorEntry(mirrorTx({ evidence: uncovered })))).toBe('left');
        // Names another member as the seller.
        expect(await processEntry(mirrorEntry(mirrorTx({ seller: { Member: 2 } })))).toBe('left');
        // Garbage in place of a body.
        expect(await processEntry(mirrorEntry(mirrorTx({ evidence: evidenceOf('{') })))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    it('leaves a mirror whose row, in the reading, is not the corridor to the partner it names', async () => {
        // The node says the corridor opened this entry; the reading says that member is a person.
        membersList.set([me(), row({ corridor: null })]);
        expect(await processEntry(mirrorEntry())).toBe('left');
        membersList.set([me(), row({ corridor: 'another-partner' })]);
        expect(await processEntry(mirrorEntry())).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('does not sign what the served digest does not cover', async () => {
        vi.mocked(submit.pendingCoverage).mockReturnValueOnce('contradicted');
        expect(await processEntry(mirrorEntry())).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('does not sign what the ledger would refuse now, nor what the validators did not vouch for', async () => {
        vi.mocked(submit.checkPending).mockResolvedValueOnce({ ok: false, code: 'ET-COR-003' });
        expect(await processEntry(mirrorEntry())).toBe('left');
        vi.mocked(corroborate).mockResolvedValueOnce(false);
        expect(await processEntry(mirrorEntry())).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    /**
     * The pure half, as every node's reading is judged: the hold carries its
     * own reason, so a rule that left a mirror can say which guard.
     */
    it('names the guard that held it', () => {
        const trade = { Sale: { seller: { Member: 1 }, buyer: { Member: 5 }, amount: 42.5, maturity_epochs: 30, arb: null } };
        const reading = (r: MemberSummary | null): Reading => ({
            net: { cover_horizon_epochs: 365, dust: 0.01, min_maturity_epochs: 30 },
            params: { governed: [{ key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null }] } as any,
            row: r,
            book: { owed: [], owes: [], is_validator: false },
        });
        const policy = { ...DEFAULT_POLICY, auto: true, maxAmount: 1_000 };
        const pricing = get(subjectivePricing);
        expect(judgeEntry(trade, 1, policy, reading(row()), pricing, 0, PARTNER)).toMatchObject({ band: 'accept', debtor: 5 });
        expect(judgeEntry(trade, 1, policy, reading(row({ corridor: null })), pricing, 0, PARTNER)).toEqual({ held: 'corridor' });
        expect(judgeEntry(trade, 1, policy, reading(null), pricing, 0, PARTNER)).toEqual({ held: 'corridor' });
        // Without a corridor named, it is the sale it always was.
        expect(judgeEntry(trade, 1, policy, reading(row({ corridor: null })), pricing, 0)).toMatchObject({ band: 'accept' });
    });
});
