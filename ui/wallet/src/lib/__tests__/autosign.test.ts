/**
 * The acceptance engine's guard chain. Every case here is one where an
 * automatic signature would be wrong: these assert that nothing is signed
 * for the member outside the narrow lane the rule is allowed to act in.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

vi.mock('../actors', async () => {
    const { get, writable } = await import('svelte/store');
    // A slot a case fills holds that secret; any other holds the zero secret
    // every case acts with.
    const keyring = writable<Record<string, number[]>>({});
    return {
        currentActorId: writable<number | null>(1),
        keyring,
        holdsSecret: (id: number) => id === 1,
        heldSecret: (id: number) => Uint8Array.from(get(keyring)[id] ?? new Array(32).fill(0)),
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
import { currentActorId, keyring } from '../actors';
import { customChainId, firstLoadDone, membersList, myMember, networkId, networkView, nodeUp, paramsView, pendingView } from '../node';
import { DEFAULT_NETWORK } from '../networks';
import { autoDecisions, decisionUnpaid, GRANT_SILENCE_POLLS, grantedTo, judgeEntry, noteSigned, processEntry, repaysMyDebt, scoredDebtor, settleGrants, startAcceptance, stopAcceptance, type Reading } from '../autosign';
import { acceptancePolicy, DEFAULT_POLICY, setPolicy } from '../policy';
import { DEFAULT_PRICING, resetPricing, setPricing, subjectivePricing } from '../pricing';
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

describe('what it signs', () => {
    it('signs a purchase the buyer capacity covers whole and records why', async () => {
        expect(await processEntry(entry(SALE))).toBe('signed');
        expect(submit.signPending).toHaveBeenCalledOnce();
        const [d] = get(autoDecisions);
        expect(d.band).toBe('accept');
        expect(d.debtor).toBe(2);
        // Signed on its cover and a score in the accept band, which the
        // inbox says instead of the score.
        expect(d.covered).toBe(true);
        expect(d.risk).toBeLessThanOrEqual(get(acceptancePolicy).accept);
        expect(d.label).toBeUndefined();
    });

    it('declines a buyer carrying an open default', async () => {
        membersList.set([member(1), member(2, { capacity: 0, backing: 0, open_default: 40 })]);
        expect(await processEntry(entry(SALE))).toBe('declined');
        expect(submit.declinePending).toHaveBeenCalledOnce();
        expect(submit.signPending).not.toHaveBeenCalled();
        // A default is a record, so its 1.00 is not "no history yet": it is
        // named for what it is.
        expect(get(autoDecisions)[0].label).toBe('in-default');
    });

    /**
     * **The inbox names a ceiling score instead of showing it**, and the
     * decision records which, off the row it was decided on. Presentation
     * only: the band is the one the rule reached without it.
     */
    it('records "at their limit" for a buyer drawn to their ceiling', async () => {
        membersList.set([member(1), member(2, { capacity: 0, backing: 5000, debt: 5000 })]);
        expect(await processEntry(entry(SALE))).toBe('declined');
        const [d] = get(autoDecisions);
        expect(d.risk).toBe(1);
        expect(d.label).toBe('at-limit');
    });

    it('records "no history yet" for a fresh key signed on its name', async () => {
        membersList.set([member(1), member(2, { capacity: 0, backing: 0, debt: 0, d_in: 0, d_out: 0 })]);
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000, trusted: [{ member: 2, maxAmount: 50 }] });
        expect(await processEntry(entry(SALE))).toBe('signed');
        const [d] = get(autoDecisions);
        expect(d.risk).toBe(1);
        expect(d.label).toBe('no-history');
    });
});

/**
 * **A member's own price moves the band and reaches nothing else.**
 *
 * The subjective rule is client-side and device-only, and every guard the
 * engine already applies stands in front of it: the debtor side is never
 * signed, the amount ceiling still holds, a cold start is still held for a
 * human. A rule that says "I trust this counterparty more than the ledger
 * does" therefore cannot buy anything past those.
 */
describe('a subjective price', () => {
    it('moves a signed covered purchase into the hold band', async () => {
        setPricing({ personalK: null, adjustments: { 2: 0.5 } });
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    /** It can hold a covered purchase and never decline one: the buyer at
     *  0.43 moved to 0.93, past the decline threshold, waits. */
    it('never moves a covered purchase to a decline', async () => {
        membersList.set([member(1), member(2, { capacity: 1_000, backing: 1_000, debt: 0, d_in: 0, d_out: 0 })]);
        setPricing({ personalK: null, adjustments: { 2: 0.5 } });
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    it('moves an IOU across the decline threshold', async () => {
        // 20 of capacity under 30: 10 would be the seller's own IOU. The
        // buyer scores 0.43; an offset of +0.5 puts them at 0.93.
        membersList.set([member(1), member(2, { capacity: 20, backing: 1_000, debt: 0, d_in: 0, d_out: 0 })]);
        expect(await processEntry(entry(SALE))).toBe('left');
        setPricing({ personalK: null, adjustments: { 2: 0.5 } });
        expect(await processEntry(entry(SALE))).toBe('declined');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('cannot make the debtor side auto-sign', async () => {
        // The mirror of the sale above: member 2 sells and I buy, so the
        // credit is granted TO me. Nothing prices that into an automatic
        // signature.
        const buying = { Sale: { seller: { Member: 2 }, buyer: { Member: 1 }, amount: 30, maturity_epochs: 30, arb: null } };
        setPricing({ personalK: null, adjustments: { 2: -0.5 } });
        expect(await processEntry(entry(buying))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('cannot pass the amount ceiling', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 10 });
        setPricing({ personalK: null, adjustments: { 2: -0.5 } });
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('cannot turn a held cold start into an accept', async () => {
        // Nobody has backed member 2 yet, so the score is 1.0 — "nothing is
        // known", which the engine holds rather than declines. An offset of
        // −0.5 leaves 0.5, still above the accept threshold, and even a rule
        // that reached the threshold would meet the cold-start guard first.
        membersList.set([member(1), member(2, { capacity: 0, backing: 0, debt: 0, open_default: 0 })]);
        setPricing({ personalK: null, adjustments: { 2: -0.5 } });
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    it('is absent by default, so a wallet that has said nothing decides on the ledger', async () => {
        expect(await processEntry(entry(SALE))).toBe('signed');
        expect(submit.signPending).toHaveBeenCalledOnce();
    });
});

describe('what it refuses to touch', () => {
    it('holds a request above the amount ceiling however well it scores', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 10 });
        // The same trusted buyer whose 30-unit purchase is signed above.
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    it('holds a request whose amount it cannot read', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000 });
        expect(await processEntry(entry({ Sale: { seller: 1, buyer: 2, maturity_epochs: 30 } }))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('leaves everything alone when the rule is off', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: false });
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.checkPending).not.toHaveBeenCalled();
    });

    /**
     * **A counterparty who has no account yet is never auto-signed.**
     *
     * A trade may name a party by KEY, and that trade is what seats their
     * account — so there is no row to score: no capacity, no history, no open
     * default. The engine acts only where the ledger already says something,
     * and here it says nothing at all, so the request goes to the human. That
     * is the whole reason `scoredDebtor` answers `null` for a key rather than
     * reading through to some default.
     */
    it('never auto-signs a trade with somebody who has no account yet', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000 });
        const key = { Key: Array(32).fill(7) };
        expect(
            await processEntry(entry({ Sale: { seller: { Member: 1 }, buyer: key, amount: 30, maturity_epochs: 30, arb: null } })),
        ).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    /**
     * **A request whose served digest does not cover what it shows is left,
     * never declined.** The node removes whatever entry it keys on the digest
     * a decline names, so declining junk served beside a real digest removes
     * the member's real request. Mutation that bites: drop the
     * `pendingCoverage` guard in `processEntry`, and this buyer, carrying an
     * open default, is declined.
     */
    it('leaves a request whose digest does not cover what it shows, and declines nothing', async () => {
        membersList.set([member(1), member(2, { capacity: 0, backing: 0, open_default: 40 })]);
        vi.mocked(submit.pendingCoverage).mockReturnValueOnce('contradicted');
        const said = vi.spyOn(console, 'info').mockImplementation(() => {});
        expect(await processEntry({ ...entry(SALE), digest: 'd1'.repeat(32) })).toBe('left');
        expect(submit.declinePending).not.toHaveBeenCalled();
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(said).toHaveBeenCalledWith(expect.stringContaining('left for you: its digest does not cover the request it shows'));
        said.mockRestore();
    });

    it('never signs what the ledger would reject', async () => {
        vi.mocked(submit.checkPending).mockResolvedValue({ ok: false, code: 'ET-BND-001' });
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    /**
     * **The debtor's side of a repayment is signed; the creditor's never is.**
     * Netting is implicit: a creditor buying from me what I owe them by IOU
     * sends it term-less (`lib/buyform.ts::saleTerm`), and it grants no credit
     * — it discharges my own debt — so there is nothing to score and nothing
     * to lose. Nothing on the wire marks one: the SAME request that is a
     * purchase from me when I owe the buyer nothing is a repayment when I owe
     * them what it carries, and the rule reads which off my own book, as the
     * ledger does. Each condition below is one the rule signs on, and each
     * case breaks exactly one.
     */
    describe('a sale that only nets what I owe the buyer', () => {
        const owe = (outstanding: number, original = outstanding): ContractView => ({
            id: 9,
            debtor: 1,
            creditor: 2,
            outstanding,
            original,
            status: 'active',
            maturity_epoch: 130,
            created_epoch: 100,
            accepted_epoch: 100,
            owed: 'creditor',
            community_part: 0,
            creditor_part: outstanding,
            in_kind: outstanding,
            covered: false,
            uncovered: outstanding,
        });
        // My creditor, member 2, buys 30 from me, with no term.
        const REPAY = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 0, arb: null } };

        it('signs the creditor buying back what I owe, term-less and free', async () => {
            myMember.set({ id: 1, is_validator: false, owed: [], owes: [owe(30)] } as any);
            expect(await processEntry(entry(REPAY))).toBe('signed');
            expect(submit.signPending).toHaveBeenCalledOnce();
            const [d] = get(autoDecisions);
            expect(d.repayment).toBe(true);
            expect(d.debtor).toBe(2);
            // It grants nothing, so the ceiling on what I grant does not hold it.
            vi.clearAllMocks();
            autoDecisions.set([]);
            setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 10 });
            expect(await processEntry(entry(REPAY))).toBe('signed');
        });

        it('signs nothing while the rule is off', async () => {
            myMember.set({ id: 1, is_validator: false, owed: [], owes: [owe(30)] } as any);
            setPolicy({ ...DEFAULT_POLICY, auto: false });
            expect(await processEntry(entry(REPAY))).toBe('left');
            expect(submit.signPending).not.toHaveBeenCalled();
        });

        it('holds one that names a term, even when it only nets', async () => {
            // With a term a sale may book whatever the book no longer covers
            // by the time it commits; without one it can only net, be paid
            // from the buyer's balance, or be refused.
            myMember.set({ id: 1, is_validator: false, owed: [], owes: [owe(30)] } as any);
            expect(await processEntry(entry(SALE))).toBe('left');
            expect(submit.signPending).not.toHaveBeenCalled();
            expect(submit.declinePending).not.toHaveBeenCalled();
        });

        it('holds a part payment under the floor, which is bonded, even term-less', async () => {
            // A floor of 100 on a row booked at 12,800: 30 is an ordinary sale,
            // bonded — and the bond could fall on me.
            myMember.set({ id: 1, is_validator: false, owed: [], owes: [owe(1000, 12_800)] } as any);
            expect(await processEntry(entry(REPAY))).toBe('left');
            expect(submit.signPending).not.toHaveBeenCalled();
        });

        it('holds one carrying a panel, a remedy nobody read', async () => {
            myMember.set({ id: 1, is_validator: false, owed: [], owes: [owe(30)] } as any);
            const withPanel = { Sale: { ...REPAY.Sale, arb: { arbiters: [3], quorum: 1, window_epochs: 40, award_cap: 30 } } };
            expect(await processEntry(entry(withPanel))).toBe('left');
            expect(submit.signPending).not.toHaveBeenCalled();
        });

        it('is held while my own book cannot be read', async () => {
            myMember.set(null);
            expect(await processEntry(entry(REPAY))).toBe('left');
            expect(await processEntry(entry(SALE))).toBe('left');
            expect(submit.signPending).not.toHaveBeenCalled();
        });

        it('is held when the validators did not vouch for the reading', async () => {
            myMember.set({ id: 1, is_validator: false, owed: [], owes: [owe(30)] } as any);
            vi.mocked(corroborate).mockResolvedValueOnce(false);
            // Its own digest: a request the validators did not vouch for is
            // not asked about again for a while (`CORROBORATION_RETRY_MS`).
            expect(await processEntry({ ...entry(REPAY), digest: 'c1'.repeat(32) })).toBe('left');
            expect(submit.signPending).not.toHaveBeenCalled();
            expect(submit.checkPending).not.toHaveBeenCalled();
        });

        it('asks every node the same repayment question, not merely the same band', async () => {
            myMember.set({ id: 1, is_validator: false, owed: [], owes: [owe(30)] } as any);
            let agreed: boolean | null = null;
            vi.mocked(corroborate).mockImplementationOnce(async (_nodes, _me, _debtor, agrees) => {
                // A node whose book says I owe the buyer nothing reads the same
                // request as a purchase I grant — an accept too, on the score.
                agreed = agrees({
                    net: { cover_horizon_epochs: 365, min_maturity_epochs: 30, dust: 0.01 },
                    params: { governed: [{ key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null }] } as any,
                    row: member(2),
                    book: { owed: [], owes: [], is_validator: false },
                });
                return agreed;
            });
            expect(await processEntry({ ...entry(REPAY), digest: 'c2'.repeat(32) })).toBe('left');
            expect(agreed).toBe(false);
            expect(submit.signPending).not.toHaveBeenCalled();
        });

        it("never signs the creditor's side, whose purchase says the delivery was made", async () => {
            // Member 2 owes me 30 and sells it back: I am the buyer.
            const owedToMe: ContractView = { ...owe(30), debtor: 2, creditor: 1 };
            myMember.set({ id: 1, is_validator: false, owed: [owedToMe], owes: [] } as any);
            const theirRepayment = { Sale: { seller: { Member: 2 }, buyer: { Member: 1 }, amount: 30, maturity_epochs: 0, arb: null } };
            expect(await processEntry(entry(theirRepayment))).toBe('left');
            expect(submit.signPending).not.toHaveBeenCalled();
        });

        it('reads only my own side, whatever book it is handed', () => {
            // The creditor's repayment read against THEIR book is a repayment
            // too — of their debt to me. The rule signs only as the seller.
            const theirs: ContractView = { ...owe(30), debtor: 2, creditor: 1 };
            const theirRepayment = { Sale: { seller: { Member: 2 }, buyer: { Member: 1 }, amount: 30, maturity_epochs: 0, arb: null } };
            expect(repaysMyDebt(theirRepayment, 1, [theirs], 0.01)).toBe(false);
            expect(repaysMyDebt(REPAY, 1, [owe(30)], 0.01)).toBe(true);
        });

        it('is a purchase like any other once it pays more than it nets', async () => {
            // Owing 10, a sale of 30 nets 10 and the buyer pays 20: whatever of
            // that is left as an IOU is credit I grant, and it is scored as ever.
            myMember.set({ id: 1, is_validator: false, owed: [], owes: [owe(10)] } as any);
            expect(scoredDebtor(SALE, 1)).toBe(2);
            expect(await processEntry(entry(SALE))).toBe('signed');
            expect(get(autoDecisions)[0].repayment).toBeFalsy();
        });
    });

    it('never signs a request that would make me the debtor', async () => {
        expect(await processEntry(entry({ Sale: { seller: 2, buyer: 1, amount: 30, maturity_epochs: 30, arb: null } }))).toBe(
            'left',
        );
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    /**
     * **A purchase that carries arbitration terms is never signed by machine,
     * whatever the buyer scores.**
     *
     * The panel is the buyer's remedy against the SELLER: an award is paid by
     * the seller to the buyer, from the seller's balance and as an IOU for the
     * rest, bounded by the cap and the amount (`ArbTerms`). The ledger refuses
     * only a panel that seats a party, so a buyer may name their own
     * accomplices with a quorum of one, and a seller whose engine signs
     * without reading the terms is bound to deliver to a bench they never
     * chose — and, having never seen the request, does not deliver, at which
     * point the panel awards the buyer the amount. The engine's lane is the
     * same purchase WITHOUT a panel; the control below shows that is what the
     * probe separates.
     */
    it('never signs a purchase that carries arbitration terms, however well the buyer scores', async () => {
        const terms = { arbiters: [3], quorum: 1, window_epochs: 30, award_cap: 30 };
        const withPanel = {
            Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 30, arb: terms },
        };
        expect(await processEntry(entry(withPanel))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
        // Control: the same purchase from the same buyer with no panel is
        // inside the lane and is signed.
        const plain = {
            Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 30, arb: null },
        };
        expect(await processEntry(entry(plain))).toBe('signed');
        expect(submit.signPending).toHaveBeenCalledOnce();
    });

    it('never signs an identity or governance request, whatever it scores', async () => {
        // Every kind here is one the alphabet actually has
        // (`crates/state/src/tx.rs`). A kind it lacks — `AdmitMember`,
        // `PromoteMember` — makes an assertion about nothing at all and
        // leaves the engine's real identity and governance surface untested.
        for (const tx of [
            { RegisterGuardians: { member: 2, guardians: [1], threshold: 1, veto_window_epochs: 30 } },
            { RotateRequest: { member: 2, new_keys: [[1]] } },
            { RotateFinalize: { member: 2 } },
            { Propose: { author: 2, kind: { ParamChange: { key: 'RiskK', value: 0.6 } } } },
            { Assent: { member: 2, proposal: 0 } },
            { DeclareSeed: { member: 2, seed: 100 } },
            { ArbAttest: { contract: 1, arbiter: 1, amount: 5 } },
        ]) {
            expect(await processEntry(entry(tx))).toBe('left');
        }
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    it("holds a stranger's first purchase instead of declining it", async () => {
        membersList.set([member(1), member(2, { capacity: 0, backing: 0, debt: 0 })]);
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    it('holds a counterparty the ledger view has not loaded yet', async () => {
        membersList.set([member(1)]);
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('does nothing when this device cannot sign for the acting member', async () => {
        currentActorId.set(9); // no secret held for 9
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('does not retry a refused signature', async () => {
        vi.mocked(submit.signPending).mockResolvedValue(false);
        expect(await processEntry(entry(SALE))).toBe('failed');
        expect(get(autoDecisions)).toHaveLength(0);
    });
});

/**
 * **What the member reads when they come back.**
 *
 * The rule decides while they are elsewhere — that is the whole of background
 * mode — so the account of what it did has to outlive the session it was
 * written in, and a notification has to reach them for the one outcome that
 * granted credit in their name. A decline granted nothing and left nothing to
 * collect: it waits in the list.
 */
describe('what it leaves behind', () => {
    it('notifies a signature, and nothing else', async () => {
        expect(await processEntry(entry(SALE))).toBe('signed');
        expect(notifySigned).toHaveBeenCalledOnce();

        vi.mocked(notifySigned).mockClear();
        membersList.set([member(1), member(2, { capacity: 0, backing: 0, open_default: 40 })]);
        expect(await processEntry(entry(SALE))).toBe('declined');
        expect(notifySigned).not.toHaveBeenCalled();
    });

    it('keeps the decisions across a restart, for the identity that made them', async () => {
        expect(await processEntry(entry(SALE))).toBe('signed');
        expect(get(autoDecisions)).toHaveLength(1);

        // A restart: the store is fresh and the engine reads what this device
        // wrote. Without the persisted list the member comes back from an
        // evening away to an empty page.
        autoDecisions.set([]);
        stopAcceptance();
        startAcceptance();
        expect(get(autoDecisions)).toHaveLength(1);
        expect(get(autoDecisions)[0].digest).toBe('ab'.repeat(32));
        expect(get(autoDecisions)[0].at).toBeGreaterThan(0);

        // And another identity's decisions are not this one's history.
        currentActorId.set(2);
        expect(get(autoDecisions)).toHaveLength(0);
        stopAcceptance();
    });
});

/**
 * **A sale the rule signs that leaves a debt to the community unpaid says so
 * on its record line**, in the shape of the netting-order fixture: I owe the
 * community 200 due on day 120 and my buyer 400 by IOU due on day 130. The
 * rule signs my creditor buying 250 back, which only nets; no card is read,
 * so the decision carries the line the card would have shown. A covered
 * purchase that nets 10 and pays me 20 through the dry run leaves 30 of a
 * community debt of 50. Nothing is recorded for a decline, for a receipt a
 * beneficiary may share, or where the sale leaves nothing.
 *
 * Mutations that bite: record no `unpaid` (the first three cases read
 * nothing); read no dry run (the trusted name reads nothing); record a bound
 * as well as an exact figure (the listing case reads one); record it for a
 * decline (the decline case reads one); keep what is stored whatever its
 * shape (`decisionUnpaid`, the last case reads one).
 */
describe('what it records of a sale that leaves a debt to the community unpaid', () => {
    const row = (id: number, over: Partial<ContractView>): ContractView => ({
        id,
        debtor: 1,
        creditor: 2,
        outstanding: 0,
        original: 0,
        status: 'active',
        maturity_epoch: 120,
        created_epoch: 90,
        accepted_epoch: 90,
        owed: 'creditor',
        community_part: 0,
        creditor_part: 0,
        in_kind: 0,
        covered: false,
        uncovered: 0,
        ...over,
    });
    const covered = (amount: number) =>
        row(1, { owed: 'purchase', outstanding: amount, original: amount, community_part: amount, covered: true });
    const iou = (amount: number) =>
        row(2, { outstanding: amount, original: amount, creditor_part: amount, in_kind: amount, uncovered: amount, maturity_epoch: 130 });
    const book = (owes: ContractView[], beneficiaries: unknown[] = []) =>
        myMember.set({ id: 1, is_validator: false, owed: [], owes, debt: owes.reduce((s, c) => s + c.outstanding, 0), beneficiaries } as any);
    const REPAY = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 250, maturity_epochs: 0, arb: null } };

    it('records the 200 a repayment it signed left unpaid, and its date', async () => {
        book([covered(200), iou(400)]);
        expect(await processEntry(entry(REPAY))).toBe('signed');
        const [d] = get(autoDecisions);
        expect(d.repayment).toBe(true);
        expect(d.unpaid).toEqual({ amount: 200, due: 120, rows: 1, exact: true });
        expect(decisionUnpaid(d)).toEqual(d.unpaid);
    });

    it('records what a covered purchase it signed left, read off the dry run', async () => {
        book([covered(50), iou(10)]);
        vi.mocked(submit.checkPending).mockResolvedValue({ ok: true, booked: { covered: 15, uncovered: 0 } });
        expect(await processEntry(entry(SALE))).toBe('signed');
        const [d] = get(autoDecisions);
        expect(d.covered).toBe(true);
        expect(d.unpaid).toEqual({ amount: 30, due: 120, rows: 1, exact: true });
    });

    it('records what a purchase it signed on a trusted name left, which only the dry run says exactly', async () => {
        book([covered(50), iou(10)]);
        membersList.set([member(1), member(2, { capacity: 0, backing: 0, debt: 0, d_in: 0, d_out: 0 })]);
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000, trusted: [{ member: 2, maxAmount: 50 }] });
        vi.mocked(submit.checkPending).mockResolvedValue({ ok: true, booked: { covered: 0, uncovered: 20 } });
        expect(await processEntry(entry(SALE))).toBe('signed');
        expect(get(autoDecisions)[0].unpaid).toEqual({ amount: 50, due: 120, rows: 1, exact: true });
    });

    it('records nothing where the sale leaves nothing, or a beneficiary may share the receipt', async () => {
        book([covered(20), iou(10)]);
        vi.mocked(submit.checkPending).mockResolvedValue({ ok: true, booked: { covered: 15, uncovered: 0 } });
        expect(await processEntry(entry(SALE))).toBe('signed');
        expect(get(autoDecisions)[0].unpaid).toBeUndefined();
        book([covered(50), iou(10)], [{ member: 3 }]);
        expect(await processEntry({ ...entry(SALE), digest: 'b1'.repeat(32) })).toBe('signed');
        expect(get(autoDecisions)[0].unpaid).toBeUndefined();
    });

    it('records nothing for a decline', async () => {
        book([covered(200), iou(400)]);
        membersList.set([member(1), member(2, { capacity: 0, backing: 0, open_default: 40 })]);
        vi.mocked(submit.checkPending).mockResolvedValue({ ok: true, booked: { covered: 0, uncovered: 50 } });
        const owing = { Sale: { ...SALE.Sale, amount: 450 } };
        expect(await processEntry(entry(owing))).toBe('declined');
        expect(get(autoDecisions)[0].unpaid).toBeUndefined();
    });

    it('keeps it across a restart, and reads nothing from a decision stored without it or in another shape', async () => {
        book([covered(200), iou(400)]);
        expect(await processEntry(entry(REPAY))).toBe('signed');
        autoDecisions.set([]);
        stopAcceptance();
        startAcceptance();
        expect(get(autoDecisions)[0].unpaid).toEqual({ amount: 200, due: 120, rows: 1, exact: true });
        stopAcceptance();
        expect(decisionUnpaid({})).toBeNull();
        expect(decisionUnpaid({ unpaid: { amount: 200, due: 120, rows: 1, exact: false } })).toBeNull();
        expect(decisionUnpaid({ unpaid: { amount: '200', due: 120, rows: 1, exact: true } as any })).toBeNull();
    });
});

/**
 * **A member number names a row of one ledger, not an identity.** The log is
 * filed under the key this device acts with for the member and the chain it
 * declares, beside the number: another key seated under the same number (a
 * chain founded again under its id), or this key under its number on another
 * chain, is shown none of it, on the device or after a restart; the identity
 * that made it, back on its chain, is shown it again. A decision is filed
 * under the identity that signed it, whoever holds the number by the time it
 * is recorded. A log filed under a number alone names no identity, and is
 * shown to none.
 *
 * Mutations that bite: drop the key from `sameFiling`, or from the stored
 * list's comparison in `loadDecisions` alone (the first case lists the
 * decision to the other key); drop the chain the same ways (the second lists
 * it on the other chain); follow the actor alone in `startAcceptance` (every
 * case but the last); record onto the list shown whatever identity it is (the
 * fourth).
 */
describe('whose decisions the list shows', () => {
    const A = new Array(32).fill(1);
    const B = new Array(32).fill(2);

    /** Identity A, member 1 on the declared chain, decides one sale. */
    const decideAsA = async () => {
        keyring.set({ 1: A });
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000 });
        startAcceptance();
        expect(await processEntry(entry(SALE))).toBe('signed');
        expect(get(autoDecisions)).toHaveLength(1);
    };

    const restart = () => {
        stopAcceptance();
        autoDecisions.set([]);
        startAcceptance();
    };

    afterEach(() => {
        stopAcceptance();
        keyring.set({});
        networkId.set(DEFAULT_NETWORK);
        customChainId.set('');
    });

    it('shows another key holding the same member number none of them', async () => {
        await decideAsA();
        keyring.set({ 1: B });
        expect(get(autoDecisions)).toHaveLength(0);
        restart();
        expect(get(autoDecisions)).toHaveLength(0);
    });

    it('shows the same key and member number on another chain none of them', async () => {
        await decideAsA();
        networkId.set('custom');
        customChainId.set('edet-other');
        expect(get(autoDecisions)).toHaveLength(0);
        restart();
        expect(get(autoDecisions)).toHaveLength(0);
    });

    it('shows them again to the identity that made them, back on its chain', async () => {
        await decideAsA();
        keyring.set({ 1: B });
        restart();
        keyring.set({ 1: A });
        expect(get(autoDecisions)).toHaveLength(1);
        networkId.set('custom');
        customChainId.set('edet-other');
        restart();
        networkId.set(DEFAULT_NETWORK);
        expect(get(autoDecisions)).toHaveLength(1);
        restart();
        expect(get(autoDecisions).map((d) => d.digest)).toEqual(['ab'.repeat(32)]);
    });

    it('files a decision under the identity that signed it, whoever holds the number when it is recorded', async () => {
        await decideAsA();
        vi.mocked(submit.signPending).mockImplementationOnce(async () => {
            keyring.set({ 1: B });
            return true;
        });
        const second: PendingEntryView = { ...entry(SALE), digest: 'cd'.repeat(32) };
        expect(await processEntry(second)).toBe('signed');
        expect(get(autoDecisions)).toHaveLength(0);
        keyring.set({ 1: A });
        expect(get(autoDecisions).map((d) => d.digest)).toEqual(['cd'.repeat(32), 'ab'.repeat(32)]);
    });

    it('shows a log filed under a member number alone to nobody', () => {
        const decision = { digest: 'ab'.repeat(32), band: 'accept', risk: 0.1, debtor: 2, tx: SALE, at: 1 };
        window.localStorage.setItem('edet-auto-decisions', JSON.stringify({ actor: 1, list: [decision] }));
        keyring.set({ 1: A });
        startAcceptance();
        expect(get(autoDecisions)).toHaveLength(0);
    });
});

/**
 * **The member's own price is the acting identity's, as the rule is**: a
 * personal K and an offset on a counterparty written by one identity move the
 * score the rule classifies for that identity alone. Another key seated under
 * the same number, or the same key on another chain, reads the ledger's score;
 * the identity that wrote the price, back, reads it unchanged after another
 * saved its own; a price stored filed under nobody prices nothing.
 *
 * Mutations that bite: drop the key from `filing.ts::sameFiling` (B reads A's
 * price, and its purchase is held on it); drop the chain; file one price in
 * place of one per filing (`fileUnder`: A, back, reads B's); read the price
 * once and not as the identity moves (`pricing.ts::subjectivePricing`).
 */
describe('whose price the rule reads', () => {
    const A = new Array(32).fill(1);
    const B = new Array(32).fill(2);
    const MINE = { personalK: 3, adjustments: { 2: 0.5 } };
    const ARMED = { ...DEFAULT_POLICY, auto: true, maxAmount: 1_000 };

    beforeEach(() => {
        keyring.set({ 1: A });
        setPolicy(ARMED);
        setPricing(MINE);
    });

    afterEach(() => {
        keyring.set({});
        networkId.set(DEFAULT_NETWORK);
        customChainId.set('');
    });

    it('is not read by another key holding the same member number, whose sale is scored as the ledger scores it', async () => {
        // A's offset moves the covered purchase into the hold band.
        expect(await processEntry(entry(SALE))).toBe('left');
        keyring.set({ 1: B });
        setPolicy(ARMED);
        expect(await processEntry(entry(SALE))).toBe('signed');
        expect(get(subjectivePricing)).toEqual(DEFAULT_PRICING);
    });

    it('is not read by the same key and member number on another chain', () => {
        networkId.set('custom');
        customChainId.set('edet-other');
        expect(get(subjectivePricing)).toEqual(DEFAULT_PRICING);
    });

    it('is read again, unchanged, by the identity that wrote it, after another saved its own', () => {
        keyring.set({ 1: B });
        setPricing({ personalK: 2, adjustments: { 2: -0.1 } });
        keyring.set({ 1: A });
        expect(get(subjectivePricing)).toEqual(MINE);
        keyring.set({ 1: B });
        expect(get(subjectivePricing)).toEqual({ personalK: 2, adjustments: { 2: -0.1 } });
    });

    it('prices nothing when it is stored filed under nobody', () => {
        window.localStorage.setItem('edet-subjective-pricing', JSON.stringify(MINE));
        keyring.set({});
        keyring.set({ 1: A });
        expect(get(subjectivePricing)).toEqual(DEFAULT_PRICING);
    });
});

/**
 * **A term past the cover horizon is covered by nobody**, however well the
 * buyer scores, so what their balance does not pay is the member's IOU alone —
 * and the score says nothing about the term. Such a request waits for the
 * member.
 */
describe('the term', () => {
    it('holds a purchase whose maturity is past the cover horizon', async () => {
        const long = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 366, arb: null } };
        expect(await processEntry(entry(long))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        // Control: the same purchase at the horizon itself is inside the lane,
        // for a member whose own longest term reaches the horizon.
        setPolicy({ ...get(acceptancePolicy), maxTermEpochs: 365 });
        const atHorizon = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 365, arb: null } };
        expect(await processEntry(entry(atHorizon))).toBe('signed');
    });

    /**
     * **The seller's lever on time**: the buyer chooses the term, a long one
     * locks the community's cover for as long as it runs, so past the
     * member's longest term — three of the chain's terms unless they chose
     * otherwise — a request is LEFT for them with its own reason, never
     * declined, whatever it scores.
     */
    const termed = (maturity_epochs: number) => ({
        Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs, arb: null },
    });

    it('signs up to three of the chain’s terms by default, and leaves a longer one for the member', async () => {
        expect(judgeEntry(termed(90), 1, get(acceptancePolicy), reading(), get(subjectivePricing))).toMatchObject({ band: 'accept' });
        expect(judgeEntry(termed(91), 1, get(acceptancePolicy), reading(), get(subjectivePricing))).toEqual({ held: 'long-term' });
        expect(await processEntry({ ...entry(termed(91)), digest: 'd1'.repeat(32) })).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        // The same digest as every other signed request here: a grant this
        // device keeps is per request (`autosign.ts::granted`).
        expect(await processEntry(entry(termed(90)))).toBe('signed');
    });

    it('never declines on the term, even a buyer the score would decline', async () => {
        membersList.set([member(1), member(2, { capacity: 0, backing: 0, open_default: 40 })]);
        expect(await processEntry({ ...entry(termed(120)), digest: 'd3'.repeat(32) })).toBe('left');
        expect(submit.declinePending).not.toHaveBeenCalled();
        // Control: inside the ceiling the same buyer is declined on the record.
        expect(await processEntry({ ...entry(termed(60)), digest: 'd4'.repeat(32) })).toBe('declined');
    });

    it('follows the chain’s term, and the member’s own ceiling inside one term and the horizon', () => {
        const at = (term: number) => reading({ min_maturity_epochs: term });
        // A seven-day term: three of them.
        expect(judgeEntry(termed(21), 1, get(acceptancePolicy), at(7), get(subjectivePricing))).toMatchObject({ band: 'accept' });
        expect(judgeEntry(termed(22), 1, get(acceptancePolicy), at(7), get(subjectivePricing))).toEqual({ held: 'long-term' });
        // The member's own, from one term to the horizon.
        const own = (maxTermEpochs: number) => ({ ...get(acceptancePolicy), maxTermEpochs });
        expect(judgeEntry(termed(150), 1, own(180), at(30), get(subjectivePricing))).toMatchObject({ band: 'accept' });
        expect(judgeEntry(termed(31), 1, own(10), at(30), get(subjectivePricing))).toEqual({ held: 'long-term' });
        expect(judgeEntry(termed(30), 1, own(10), at(30), get(subjectivePricing))).toMatchObject({ band: 'accept' });
    });

    it('holds everything while the chain’s term is not known and the member set no ceiling', () => {
        expect(judgeEntry(termed(30), 1, get(acceptancePolicy), reading({ min_maturity_epochs: undefined }), get(subjectivePricing))).toEqual({
            held: 'term',
        });
        // A ceiling the member set needs no chain term to read.
        const own = { ...get(acceptancePolicy), maxTermEpochs: 60 };
        expect(judgeEntry(termed(30), 1, own, reading({ min_maturity_epochs: undefined }), get(subjectivePricing))).toMatchObject({
            band: 'accept',
        });
    });

    it('holds everything while the horizon is not known', async () => {
        networkView.set({ epoch: 100, dust: 0.01 } as any);
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('holds a request whose term it cannot read', async () => {
        const noTerm = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30 } };
        expect(await processEntry(entry(noTerm))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });
});

/**
 * **A purchase is covered as far as the buyer's capacity reaches**, and the
 * part above may be the member's IOU, alone if the buyer does not pay — the
 * same reason a term past the horizon is held. The score prices the buyer and
 * says nothing about who bears the default.
 */
describe('cover', () => {
    it('holds a purchase larger than the buyer capacity covers, however well they score', async () => {
        // Backed, well inside the accept band — and 20 of capacity under a
        // purchase of 30, so 10 of it may be left as the seller's own IOU.
        membersList.set([member(1), member(2, { capacity: 20 })]);
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        // Control: the same buyer with capacity for all of it is signed.
        membersList.set([member(1), member(2, { capacity: 30 })]);
        expect(await processEntry(entry(SALE))).toBe('signed');
    });

    it('holds a row whose capacity was not served', async () => {
        const noCapacity = member(2);
        delete (noCapacity as { capacity?: number }).capacity;
        membersList.set([member(1), noCapacity]);
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('reads a rounded capacity at the half of it that is known to be there', async () => {
        // Served 32 while amounts are sealed: the true capacity lies in
        // (16, 32], so a purchase of 30 may be partly left as an IOU.
        paramsView.set({
            governed: [
                { key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null },
                { key: 'SealAmounts', value: 1, min: 0, max: 1, last_amend_epoch: null },
            ],
        } as any);
        // No acquisitions, so halving the repayments moves nothing and the
        // buyer scores inside the band either way: only the cover holds it.
        membersList.set([member(1), member(2, { capacity: 32, d_in: 0, d_out: 0 })]);
        expect(await processEntry(entry(SALE))).toBe('left');
        // A validator is served the exact figure, and 32 covers 30.
        myMember.set({ id: 1, is_validator: true, owed: [], owes: [] } as any);
        expect(await processEntry(entry(SALE))).toBe('signed');
    });

    it('still declines a buyer carrying an open default, whatever the cover', async () => {
        membersList.set([member(1), member(2, { capacity: 0, backing: 0, open_default: 40 })]);
        expect(await processEntry(entry(SALE))).toBe('declined');
    });

    /**
     * **A covered purchase above the accept threshold waits for the member,
     * and is never declined on the score**: it pays the seller at once and
     * its default is the seed's, so the score decides only whether the
     * member reads it first. Backing of 300 scores 0.71, between the bands;
     * backing of 100 scores 0.88, past the decline threshold. Mutations that
     * bite: `band === 'accept'` dropped from the covered lane signs both;
     * the `if (covered)` hold removed declines the second.
     */
    it('holds a covered purchase from a buyer scoring above the accept threshold, and never declines it', async () => {
        membersList.set([member(1), member(2, { capacity: 300, backing: 300, debt: 0, d_in: 0, d_out: 0 })]);
        expect(await processEntry(entry(SALE))).toBe('left');
        membersList.set([member(1), member(2, { capacity: 100, backing: 100, debt: 0, d_in: 0, d_out: 0 })]);
        expect(await processEntry({ ...entry(SALE), digest: 'cd'.repeat(32) })).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    /** The same buyers signed once the member moves the accept threshold
     *  past them: the threshold is the member's say over the covered lane. */
    it('signs a covered purchase at a threshold the member raised', async () => {
        membersList.set([member(1), member(2, { capacity: 300, backing: 300, debt: 0, d_in: 0, d_out: 0 })]);
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000, accept: 0.75, reject: 0.9 });
        expect(await processEntry(entry(SALE))).toBe('signed');
        expect(get(autoDecisions)[0].covered).toBe(true);
    });

    /**
     * **A covered purchase is never declined on the score**: above the
     * member's ceiling it waits for them. Mutation that bites: the
     * `if (covered)` hold removed, which lets the band decline it.
     */
    it('holds a covered purchase above the ceiling, from a buyer the score would decline', async () => {
        membersList.set([member(1), member(2, { capacity: 100, backing: 100, debt: 0, d_in: 0, d_out: 0 })]);
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 10 });
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.declinePending).not.toHaveBeenCalled();
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    /** A buyer carrying an open default is not in the covered lane: the
     *  score reads the record, and under the threshold it waits. */
    it('holds a covered purchase from a buyer carrying an open default', async () => {
        membersList.set([member(1), member(2, { open_default: 40 })]);
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    /** What would leave the seller an IOU is the seller's to judge: held
     *  under the threshold, declined at or above it, never signed on it. */
    it('declines an IOU from a buyer scoring past the threshold, and holds one under it', async () => {
        membersList.set([member(1), member(2, { capacity: 20, backing: 100, debt: 0, d_in: 0, d_out: 0 })]);
        expect(await processEntry(entry(SALE))).toBe('declined');
        membersList.set([member(1), member(2, { capacity: 20 })]);
        expect(await processEntry({ ...entry(SALE), digest: 'cd'.repeat(32) })).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });
});

/**
 * **The score reads BACKING**, and a row without it is held, never scored
 * off the residual capacity — which has the buyer's covered debt taken off
 * already and would count it twice.
 */
describe('backing', () => {
    it('holds an IOU from a row that carries capacity and no backing, and declines nothing', async () => {
        const noBacking = member(2, { capacity: 20 });
        delete (noBacking as { backing?: number }).backing;
        membersList.set([member(1), noBacking]);
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    /** A covered purchase is signed on a score, and a row served without
     *  backing has none: it waits, never scored off the residual. */
    it('holds a covered purchase from a row served without backing, and declines nothing', async () => {
        const noBacking = member(2);
        delete (noBacking as { backing?: number }).backing;
        membersList.set([member(1), noBacking]);
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    it('signs a covered purchase from a buyer whose residual capacity alone would have scored them out of the accept band', async () => {
        // 2,000 of 5,000 backing already drawn as covered debt: read on the
        // residual (3,000) the debt is counted twice and the score leaves a
        // 0.6 accept band; read on backing it stays inside it.
        membersList.set([member(1), member(2, { capacity: 3_000, backing: 5_000, debt: 2_000, d_in: 0, d_out: 0 })]);
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000, accept: 0.6 });
        expect(await processEntry(entry(SALE))).toBe('signed');
    });

    it('does not decline an IOU from a buyer whose residual capacity alone would score them past the threshold', async () => {
        // 2,000 of 5,000 backing already drawn as covered debt, 20 of
        // capacity left under a purchase of 30: read on backing the buyer
        // scores 0.48, under a threshold of 0.6, and the IOU waits; read on
        // the residual it would score 0.97 and be declined.
        membersList.set([member(1), member(2, { capacity: 20, backing: 5_000, debt: 2_000, d_in: 0, d_out: 0 })]);
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000, reject: 0.6 });
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    it('holds a cold start by its backing, whatever its residual capacity reads', async () => {
        membersList.set([member(1), member(2, { capacity: 0, backing: 0, debt: 0, open_default: 0 })]);
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    /**
     * A defaulter with standing on a second seed, its piece of 600 in default:
     * while the leg is owed the seed stands behind the piece and the buyer is
     * served a backing of 975.92, scoring 0.78; once its seed member's sale
     * pays 250 of the leg, the seed no longer stands behind that much and the
     * backing served is 725.92: 0.91. The score reads the lifted backing, and
     * the rule decides on the default either way: a purchase its capacity of
     * 375.92 covers is held, one past it declined.
     */
    it('scores a defaulter on the backing a paid leg lifts, and decides on its default', () => {
        const defaulter = (backing: number) =>
            member(2, { capacity: 375.92, backing, debt: 600, open_default: 600, d_in: 0, d_out: 0 });
        const judged = (backing: number, amount: number) =>
            judgeEntry({ Sale: { ...SALE.Sale, amount } }, 1, get(acceptancePolicy), { ...reading(), row: defaulter(backing) }, get(subjectivePricing));
        expect(judged(975.92, 30)).toMatchObject({ held: 'in-default' });
        expect((judged(975.92, 30) as { risk: number }).risk).toBeCloseTo(0.78, 2);
        expect(judged(725.92, 30)).toMatchObject({ held: 'in-default' });
        expect((judged(725.92, 30) as { risk: number }).risk).toBeCloseTo(0.91, 2);
        expect(judged(975.92, 400)).toMatchObject({ band: 'reject', debtor: 2, defaulted: true });
        expect(judged(725.92, 400)).toMatchObject({ band: 'reject', debtor: 2, defaulted: true });
    });
});

/**
 * **A rounded row is scored at the bound that makes it riskier.** With
 * `SealAmounts` on, a node rounds another member's amounts UP to a power of
 * two for a viewer who is not a validator; taken as served, a bucket reads up
 * to twice the backing the buyer has.
 */
describe('a sealed ledger', () => {
    const sealed = (value: number) =>
        paramsView.set({
            governed: [
                { key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null },
                { key: 'SealAmounts', value, min: 0, max: 1, last_amend_epoch: null },
            ],
        } as any);

    it('scores a rounded-up backing at the half known to be there', async () => {
        // Served 2,048 (true value in (1,024, 2,048]) and 16 of capacity
        // under 30, so the purchase would leave an IOU either way: exact,
        // the buyer scores 0.27, under a 0.35 threshold, and the IOU waits;
        // halved they score 0.42 and it is declined.
        membersList.set([member(1), member(2, { capacity: 16, backing: 2_048, debt: 0, d_in: 0, d_out: 0 })]);
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000, reject: 0.35 });
        sealed(0);
        expect(await processEntry(entry(SALE))).toBe('left');
        vi.clearAllMocks();
        vi.mocked(submit.checkPending).mockResolvedValue({ ok: true });
        vi.mocked(submit.declinePending).mockResolvedValue(true);
        sealed(1);
        expect(await processEntry(entry(SALE))).toBe('declined');
    });

    it('does not sign a covered purchase on a rounded-up backing it would not sign on halved', async () => {
        // Served 2,048 (true value in (1,024, 2,048]): exact, it scores inside
        // a 0.35 accept band (0.27); halved it does not (0.42), and waits.
        membersList.set([member(1), member(2, { capacity: 2_048, backing: 2_048, debt: 0, d_in: 0, d_out: 0 })]);
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000, accept: 0.35 });
        sealed(0);
        expect(await processEntry(entry(SALE))).toBe('signed');
        vi.clearAllMocks();
        vi.mocked(submit.checkPending).mockResolvedValue({ ok: true });
        sealed(1);
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
    });

    it('reads the row exactly for a validator, who is served exact figures', async () => {
        membersList.set([member(1), member(2, { capacity: 16, backing: 2_048, debt: 0, d_in: 0, d_out: 0 })]);
        setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 1_000, reject: 0.35 });
        sealed(1);
        myMember.set({ id: 1, is_validator: true, owed: [], owes: [] } as any);
        expect(await processEntry(entry(SALE))).toBe('left');
        expect(submit.declinePending).not.toHaveBeenCalled();
    });
});


describe('an entry a node made up', () => {
    // Forgets every grant, as the app's teardown does.
    beforeEach(() => stopAcceptance());

    // The served epoch is 100 and the ledger admits a window of 30 epochs
    // (`MAX_TX_LIFETIME_EPOCHS`): an entry reaching past 130 is no envelope
    // any ledger would take, whoever served it.
    const reaching = (notAfter: number): PendingEntryView => ({ ...entry(SALE), not_after_epoch: notAfter });

    it('is left for its owner when its window is longer than the ledger admits', async () => {
        expect(await processEntry(reaching(131))).toBe('left');
        expect(await processEntry(reaching(1_000_000))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(submit.declinePending).not.toHaveBeenCalled();
        expect(grantedTo(1, 2)).toBe(0);
    });

    it('is signed at the longest window the ledger admits', async () => {
        expect(await processEntry(reaching(130))).toBe('signed');
    });

    it('leaves a grant that a made-up window would have kept for good', async () => {
        // Signed by hand, so no guard of the sweep stands before it.
        noteSigned(reaching(1_000_000));
        expect(grantedTo(1, 2)).toBe(30);
        networkView.set({ epoch: 131, cover_horizon_epochs: 365, min_maturity_epochs: 30, dust: 0.01 } as any);
        await settleGrants(1_000);
        expect(grantedTo(1, 2)).toBe(0);
        expect(submit.outcomeOf).not.toHaveBeenCalled();
    });
});

describe('a node that never says what became of a signature', () => {
    beforeEach(() => stopAcceptance());

    // Inside its window at the served epoch, so only the node's silence is in question.
    const live: PendingEntryView = { ...entry(SALE), not_after_epoch: 130 };

    it('holds the grant through a silence shorter than the bound, then releases it', async () => {
        expect(await processEntry(live)).toBe('signed');
        expect(grantedTo(1, 2)).toBe(30);
        for (let i = 0; i < GRANT_SILENCE_POLLS - 1; i++) await settleGrants(1_000 + i);
        expect(grantedTo(1, 2)).toBe(30);
        await settleGrants(2_000);
        expect(grantedTo(1, 2)).toBe(0);
    });

    it('counts only unbroken silence: an answer starts the count again', async () => {
        expect(await processEntry(live)).toBe('signed');
        for (let i = 0; i < GRANT_SILENCE_POLLS - 1; i++) await settleGrants(1_000 + i);
        vi.mocked(submit.outcomeOf).mockResolvedValueOnce('pending');
        await settleGrants(2_000);
        for (let i = 0; i < GRANT_SILENCE_POLLS - 1; i++) await settleGrants(3_000 + i);
        expect(grantedTo(1, 2)).toBe(30);
    });

    describe('that accepts the connection and never answers', () => {
        // A call that never returns is not an error a catch can see: the poll of
        // an outcome is bounded, and a poll that timed out is a silent one.
        beforeEach(() => {
            vi.useFakeTimers();
            vi.mocked(submit.outcomeOf).mockImplementation(() => new Promise(() => {}));
        });
        afterEach(() => vi.useRealTimers());

        /** One sweep's settling, run to its end under the fake clock. */
        const settleOnce = async (now: number): Promise<boolean> => {
            let returned = false;
            void settleGrants(now).then(() => (returned = true));
            await vi.advanceTimersByTimeAsync(10_000);
            return returned;
        };

        it('lets the settling return, and counts the poll as silence', async () => {
            expect(await processEntry(live)).toBe('signed');
            expect(await settleOnce(1_000)).toBe(true);
            expect(grantedTo(1, 2)).toBe(30);
        });

        it('releases the grant after the bound, with the node still hanging', async () => {
            expect(await processEntry(live)).toBe('signed');
            for (let i = 0; i < GRANT_SILENCE_POLLS - 1; i++) expect(await settleOnce(1_000 + i)).toBe(true);
            expect(grantedTo(1, 2)).toBe(30);
            expect(await settleOnce(2_000)).toBe(true);
            expect(grantedTo(1, 2)).toBe(0);
        });

        it('asks every grant together, so one hanging node holds the sweep for one deadline', async () => {
            const other = (i: number): PendingEntryView => ({ ...live, digest: String(i).repeat(64) });
            for (const i of [1, 2, 3]) expect(await processEntry(other(i))).toBe('signed');
            let returned = false;
            void settleGrants(1_000).then(() => (returned = true));
            await vi.advanceTimersByTimeAsync(10_000);
            expect(returned).toBe(true);
            expect(vi.mocked(submit.outcomeOf)).toHaveBeenCalledTimes(3);
        });

        it('goes on to the next entry of the sweep', async () => {
            expect(await processEntry(live)).toBe('signed');
            const next: PendingEntryView = { ...live, digest: 'cd'.repeat(32), tx: { Sale: { ...SALE.Sale, amount: 10 } } };
            vi.mocked(submit.signPending).mockClear();
            pendingView.set({ awaiting_me: [next] } as any);
            firstLoadDone.set(true);
            nodeUp.set(true);
            startAcceptance();
            await vi.advanceTimersByTimeAsync(10_000);
            expect(submit.signPending).toHaveBeenCalledTimes(1);
            expect(vi.mocked(submit.signPending).mock.calls[0][0]).toMatchObject({ digest: next.digest });
        });
    });
});
