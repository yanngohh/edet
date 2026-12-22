/**
 * A trusted member is signed on their name up to their ceiling, and held
 * above it like anybody else; the list reaches past none of the other
 * guards.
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
    rejectionMessage: (code: string) => code,
}));

import * as submit from '../submit';
import { currentActorId } from '../actors';
import { membersList, myMember, networkView, paramsView } from '../node';
import { processEntry } from '../autosign';
import { normalizePolicy, setPolicy, termCeiling, trustedCeiling, DEFAULT_POLICY } from '../policy';
import type { ContractView, MemberDetail, MemberSummary, PendingEntryView } from '../api';

// A buyer nobody has backed: backing zero, so they score at the ceiling and
// the rule alone holds them for a human.
const stranger = (id: number): MemberSummary => ({
    id,
    address: `0x${String(id).repeat(40).slice(0, 40)}`,
    keys: ['aa'.repeat(32)],
    status: 'active',
    capacity: 0,
    backing: 0,
    debt: 0,
    balance: 0,
    open_default: 0,
    d_in: 0,
    d_out: 0,
});

const entry = (amount: number): PendingEntryView =>
    ({
        digest: 'ab'.repeat(32),
        tx: { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount, maturity_epochs: 30, arb: null } },
        nonce: Array(16).fill(0),
        not_after_epoch: 30,
        required: [{ Member: 1 }, { Member: 2 }],
        min_sigs: 2,
        signed_by: [{ Member: 2 }],
        initiator: 2,
        created_secs: 0,
    }) as PendingEntryView;

/** An IOU of member 2's that I hold, as my own detail view serves it; `covered`
 *  of it owed to the community instead. */
const claim = (id: number, outstanding: number, status: ContractView['status'] = 'active', covered = 0): ContractView =>
    ({
        id,
        debtor: 2,
        creditor: 1,
        outstanding,
        original: outstanding,
        status,
        maturity_epoch: 130,
        created_epoch: 100,
        accepted_epoch: 100,
        owed: 'purchase',
        community_part: covered,
        creditor_part: outstanding - covered,
        covered: covered > 0,
        uncovered: outstanding - covered,
    }) as ContractView;

const book = (owed: ContractView[]): MemberDetail => ({ id: 1, is_validator: false, owed, owes: [] }) as unknown as MemberDetail;

beforeEach(() => {
    vi.clearAllMocks();
    window.localStorage.clear();
    vi.mocked(submit.checkPending).mockResolvedValue({ ok: true });
    currentActorId.set(1);
    membersList.set([stranger(1), stranger(2)]);
    paramsView.set(null);
    networkView.set({ epoch: 100, cover_horizon_epochs: 365, min_maturity_epochs: 30, dust: 0.01 } as any);
    // My own book, as the node serves it to me: nothing owed to me yet.
    myMember.set(book([]));
    setPolicy({ ...DEFAULT_POLICY, auto: true, maxAmount: 0 });
});

describe('a trusted member', () => {
    it('is read at the highest ceiling listed, and only when listed', () => {
        const p = normalizePolicy({ trusted: [{ member: 2, maxAmount: 50 }, { member: 2, maxAmount: 80 }] });
        expect(trustedCeiling(p, 2)).toBe(80);
        expect(trustedCeiling(p, 3)).toBeNull();
        // Malformed entries are dropped, never read as unlimited.
        expect(normalizePolicy({ trusted: [{ member: 'x', maxAmount: 5 }, { member: 2 }] } as any).trusted).toEqual([]);
        expect(normalizePolicy({}).trusted).toEqual([]);
    });

    it('is signed on their name up to the ceiling, where the score alone would hold them', async () => {
        expect(await processEntry(entry(30))).toBe('left');
        setPolicy({ ...DEFAULT_POLICY, auto: true, trusted: [{ member: 2, maxAmount: 50 }] });
        expect(await processEntry(entry(30))).toBe('signed');
        expect(submit.signPending).toHaveBeenCalledOnce();
    });

    it('is held above the ceiling like anybody else', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, trusted: [{ member: 2, maxAmount: 50 }] });
        expect(await processEntry(entry(51))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('does not reach past the ledger, the master switch or the debtor side', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, trusted: [{ member: 2, maxAmount: 50 }] });
        vi.mocked(submit.checkPending).mockResolvedValue({ ok: false, code: 'ET-BND-001' });
        expect(await processEntry(entry(30))).toBe('left');
        vi.mocked(submit.checkPending).mockResolvedValue({ ok: true });
        setPolicy({ ...DEFAULT_POLICY, auto: false, trusted: [{ member: 2, maxAmount: 50 }] });
        expect(await processEntry(entry(30))).toBe('left');
        setPolicy({ ...DEFAULT_POLICY, auto: true, trusted: [{ member: 1, maxAmount: 50 }] });
        // Me as the buyer: the debtor side is never signed, trusted or not.
        const mine = { ...entry(30), tx: { Sale: { seller: { Member: 2 }, buyer: { Member: 1 }, amount: 30, maturity_epochs: 30, arb: null } } };
        expect(await processEntry(mine as PendingEntryView)).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    /**
     * **The ceiling bounds what they OWE this member, not one request.** Per
     * request, ten purchases under a ceiling of 50 were 500 signed on a name
     * the member trusted for 50.
     */
    it('counts what they already owe towards the ceiling', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, trusted: [{ member: 2, maxAmount: 50 }] });
        myMember.set(book([claim(7, 25)]));
        // 25 outstanding + 30 asked = 55 > 50: held, where the request alone
        // (30) is under the ceiling.
        expect(await processEntry(entry(30))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        // 25 + 25 = 50: inside it.
        expect(await processEntry(entry(25))).toBe('signed');
    });

    /**
     * **What they owe this member is their IOUs**: the covered part of a
     * purchase they made from this member is owed to the community — this
     * member was paid for it at once — so it is not this member's exposure.
     */
    it('counts only the IOU part of a row, never the part owed to the community', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, trusted: [{ member: 2, maxAmount: 50 }] });
        // 100 outstanding, 90 of it covered: 10 is theirs to me.
        myMember.set(book([claim(7, 100, 'active', 90)]));
        expect(await processEntry(entry(40))).toBe('signed');
        vi.clearAllMocks();
        vi.mocked(submit.checkPending).mockResolvedValue({ ok: true });
        expect(await processEntry(entry(41))).toBe('left');
    });

    it('counts a defaulted claim and ignores a closed one', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, trusted: [{ member: 2, maxAmount: 50 }] });
        myMember.set(book([claim(7, 25, 'expired'), claim(8, 400, 'settled')]));
        expect(await processEntry(entry(30))).toBe('left');
        expect(await processEntry(entry(20))).toBe('signed');
    });

    it('signs nothing on the name while this member\'s own book is not loaded', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, trusted: [{ member: 2, maxAmount: 50 }] });
        myMember.set(null);
        expect(await processEntry(entry(30))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });

    it('does not reach past the cover horizon', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, trusted: [{ member: 2, maxAmount: 50 }] });
        const long = { ...entry(30), tx: { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 366, arb: null } } };
        expect(await processEntry(long as PendingEntryView)).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
    });
});

/**
 * **The longest term the rule signs reaches a name too.** The list says whom
 * the member trusts and for how much; it says nothing about how long the
 * community's cover is locked or what the buyer pays for it, so a trusted
 * member's request past the ceiling waits like anybody's.
 */
describe('the longest term the rule signs', () => {
    const termed = (maturity_epochs: number): PendingEntryView => {
        const e = entry(30);
        return { ...e, tx: { Sale: { ...(e.tx as any).Sale, maturity_epochs } } } as PendingEntryView;
    };

    it('holds a trusted member past it, and signs them inside it', async () => {
        setPolicy({ ...DEFAULT_POLICY, auto: true, trusted: [{ member: 2, maxAmount: 50 }] });
        expect(await processEntry(termed(91))).toBe('left');
        expect(submit.signPending).not.toHaveBeenCalled();
        expect(await processEntry(termed(90))).toBe('signed');
    });

    it('is three of the chain’s terms by default, held inside one term and the horizon', () => {
        expect(termCeiling({ maxTermEpochs: null }, 30, 365)).toBe(90);
        expect(termCeiling({ maxTermEpochs: null }, 7, 365)).toBe(21);
        expect(termCeiling({ maxTermEpochs: null }, 200, 365)).toBe(365);
        expect(termCeiling({ maxTermEpochs: 10 }, 30, 365)).toBe(30);
        expect(termCeiling({ maxTermEpochs: 1000 }, 30, 365)).toBe(365);
        expect(termCeiling({ maxTermEpochs: null }, undefined, 365)).toBeNull();
    });

    it('reads a stored ceiling that is not a whole number of epochs as the default, never as none', () => {
        expect(normalizePolicy({}).maxTermEpochs).toBeNull();
        expect(normalizePolicy({ maxTermEpochs: 120 }).maxTermEpochs).toBe(120);
        for (const bad of [0, -30, 12.5, Number.NaN, '90', null]) {
            expect(normalizePolicy({ maxTermEpochs: bad } as any).maxTermEpochs).toBeNull();
        }
    });
});

describe('the ceiling on one buyer while no node answers', () => {
    it('is none by default: only a figure the member writes sets one', () => {
        expect(DEFAULT_POLICY.offlineMax).toBeNull();
        expect(normalizePolicy(DEFAULT_POLICY).offlineMax).toBeNull();
        expect(normalizePolicy({ offlineMax: 0 }).offlineMax).toBe(0);
    });

    it('reads a stored figure that is not an amount as none, the default', () => {
        expect(normalizePolicy({}).offlineMax).toBeNull();
        expect(normalizePolicy({ offlineMax: 75.5 }).offlineMax).toBe(75.5);
        for (const bad of [-1, Number.NaN, Number.POSITIVE_INFINITY, '50', null]) {
            expect(normalizePolicy({ offlineMax: bad } as any).offlineMax).toBeNull();
        }
    });
});

