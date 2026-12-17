/**
 * **A dry run executes as the signers who signed** (`views::counted_signers`):
 * the caller's own keys, and any other claimed key only with a signature over
 * the envelope's digest — in the request, or already held by the pending pool.
 * A draft whose co-signers have not signed therefore answers `ET-MEM-003`
 * after the caller's own bond gate.
 *
 * On a draft that still needs somebody this device cannot sign for, that is
 * "waiting for their signature" and not a refusal: a purchase from another
 * member read it as a rejection and was never parked. So is the billing
 * gate's refusal there: the ledger bills the first signer who can pay, and
 * the co-signer the dry run did not count may be the one. And the dry run itself
 * must never carry this device's signature — a signed draft the dry run
 * refused is one the node could submit later, after the member was told it
 * had failed.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { get } from 'svelte/store';

import en from '../../locales/en.json';

const { checkTx, pendingSign, submitTx, SECRET, held } = vi.hoisted(() => ({
    checkTx: vi.fn(),
    pendingSign: vi.fn(async () => ({ ok: true, completed: false })),
    submitTx: vi.fn(async () => ({ queued: true, hash: null })),
    SECRET: new Uint8Array(32).fill(7),
    held: new Set<number>([1]),
}));

vi.mock('../api', async () => {
    const actual = await vi.importActual<typeof import('../api')>('../api');
    return {
        ...actual,
        checkTx: (...a: unknown[]) => checkTx(...a),
        pendingSign: (...a: unknown[]) => pendingSign(...(a as [])),
        submitTx: (...a: unknown[]) => submitTx(...(a as [])),
    };
});

vi.mock('../actors', async () => {
    const { writable } = await import('svelte/store');
    const own = (p: any) => typeof p === 'object' && p && 'Member' in p && held.has(p.Member);
    return {
        currentActorId: writable<number | null>(1),
        holdsSecret: (id: number) => held.has(id),
        heldSecret: (id: number) => (held.has(id) ? SECRET : null),
        heldSecretOfParty: (p: any) => (own(p) ? SECRET : null),
        holdsParty: (p: any) => own(p),
        secretOfParty: () => SECRET,
        setNickname: () => {},
    };
});

import { asKey, asMember, tx, type PendingEntryView } from '../api';
import { derivePublicKey } from '../crypto';
import { membersList, myMember, networkId, networkView } from '../node';
import {
    checkOffer,
    checkPending,
    precheck,
    readVerdict,
    rejectionMessage,
    rotationNotDue,
    send,
} from '../submit';
import type { VerifiedOffer } from '../offer';
import { errorStore } from '../../common/errorStore';

const KEY2 = 'bb'.repeat(32);
const KEY1 = Array.from(derivePublicKey(SECRET))
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('');

addMessages('en', en as never);
init({ fallbackLocale: 'en', initialLocale: 'en' });

beforeEach(() => {
    checkTx.mockReset();
    pendingSign.mockClear();
    submitTx.mockClear();
    errorStore.clearErrors();
    held.clear();
    held.add(1);
    networkId.set('local');
    networkView.set({ chain_id: 'edet-dev', epoch: 20_470 } as never);
    membersList.set([
        { id: 1, address: '0x' + '11'.repeat(20), keys: [KEY1], status: 'active', debt: 0, balance: 0 },
        { id: 2, address: '0x' + '22'.repeat(20), keys: [KEY2], status: 'active', debt: 0, balance: 0 },
    ]);
});

// A purchase from member 2: I (member 1) am the buyer; the seller signs later.
const purchase = () => tx.sale({ seller: asMember(2), buyer: asMember(1), amount: 30, maturityEpochs: 30, sellerConfirmed: true });

describe('readVerdict', () => {
    it('reads ET-MEM-003 as a co-signature still to come, only where one is', () => {
        expect(readVerdict({ ok: false, code: 'ET-MEM-003' }, false)).toEqual({ ok: true, awaitingCosign: true });
        expect(readVerdict({ ok: false, code: 'ET-MEM-003' }, true)).toEqual({ ok: false, code: 'ET-MEM-003' });
        expect(readVerdict({ ok: false, code: 'ET-CTR-004' }, false)).toEqual({ ok: false, code: 'ET-CTR-004' });
        expect(readVerdict({ ok: true }, false)).toEqual({ ok: true, code: undefined });
    });

    /**
     * **The billing gate's refusal waits for the co-signer it may bill**: the
     * ledger bills the first signer in canonical order who can pay
     * (`bond::bonded_party`), and the dry run counted only this device, so a
     * member nobody backs buying from an established seller is not refused
     * before the seller is asked. Once every party is counted it is the
     * ledger's verdict; a non-billing refusal never waits.
     */
    it('reads a billing refusal as the co-signer still to come, only where one is', () => {
        for (const code of ['ET-BND-001', 'ET-BND-004', 'ET-BND-005', 'ET-BND-006']) {
            expect(readVerdict({ ok: false, code }, false)).toEqual({ ok: true, awaitingCosign: true });
            expect(readVerdict({ ok: false, code }, true)).toEqual({ ok: false, code });
        }
        expect(readVerdict({ ok: false, code: 'ET-BND-002' }, false)).toEqual({ ok: false, code: 'ET-BND-002' });
    });

    /**
     * **A new device that has not signed its own rotation is a co-signer still
     * to come** (`ET-ROT-008`), exactly as an unsigned guardian is: the request
     * is parked in the pending pool for it, not refused.
     */
    it('reads ET-ROT-008 as the new device\'s signature still to come, only where one is', () => {
        expect(readVerdict({ ok: false, code: 'ET-ROT-008' }, false)).toEqual({ ok: true, awaitingCosign: true });
        expect(readVerdict({ ok: false, code: 'ET-ROT-008' }, true)).toEqual({ ok: false, code: 'ET-ROT-008' });
    });

    /** What a sale books reaches the payment line, which shows it as exact. */
    it('carries what the sale books where the node served it', () => {
        const booked = { covered: 60, uncovered: 10 };
        expect(readVerdict({ ok: true, booked }, true)).toEqual({ ok: true, code: undefined, booked });
        expect(readVerdict({ ok: true }, true)).not.toHaveProperty('booked');
    });
});

describe('a draft waiting on a co-signer', () => {
    it('is parked for their signature, not refused', async () => {
        checkTx.mockResolvedValue({ ok: false, code: 'ET-MEM-003' });
        expect(await send(purchase())).toBe(true);
        expect(pendingSign).toHaveBeenCalledOnce();
        expect(get(errorStore).some((e) => e.message.includes('ET-MEM-003'))).toBe(false);
    });

    it('is still refused for any other reason the node gives', async () => {
        checkTx.mockResolvedValue({ ok: false, code: 'ET-CTR-004' });
        expect(await send(purchase())).toBe(false);
        expect(pendingSign).not.toHaveBeenCalled();
    });

    /** A buyer whose half cannot carry the bond asks the seller, who may. */
    it('is parked when the buyer cannot carry the bond, for the seller to', async () => {
        checkTx.mockResolvedValue({ ok: false, code: 'ET-BND-001' });
        expect(await send(purchase())).toBe(true);
        expect(pendingSign).toHaveBeenCalledOnce();
        expect(get(errorStore).some((e) => e.message.includes('capacity had to be set aside'))).toBe(false);
    });

    it('is refused when nobody else could carry the bond', async () => {
        checkTx.mockResolvedValue({ ok: false, code: 'ET-BND-001' });
        expect(await send(tx.exit(1))).toBe(false);
        expect(submitTx).not.toHaveBeenCalled();
    });

    /**
     * **A rotation is parked for the device it moves the account to**: the
     * guardian this device signs for opens the entry, the new key is a
     * required party that always signs, and `min_sigs` counts it beside the
     * threshold. The node's dry run answers `ET-ROT-008` until it has.
     */
    it('parks a rotation for the new key\'s signature, which the entry asks for by key', async () => {
        checkTx.mockResolvedValue({ ok: false, code: 'ET-ROT-008' });
        const newKey = Array(32).fill(9);
        expect(await send(tx.rotateRequest(2, [newKey], [1, 3], 1))).toBe(true);
        expect(pendingSign).toHaveBeenCalledOnce();
        const [, req] = pendingSign.mock.calls[0] as unknown as [string, { required: unknown[]; min_sigs: number }];
        expect(req.required).toEqual([asMember(1), asMember(3), asKey(newKey)]);
        expect(req.min_sigs).toBe(2);
        expect(get(errorStore).some((e) => e.message.includes('ET-ROT-008'))).toBe(false);
    });

    it('is refused on ET-MEM-003 when nobody else is needed', async () => {
        checkTx.mockResolvedValue({ ok: false, code: 'ET-MEM-003' });
        expect(await send(tx.exit(1))).toBe(false);
        expect(submitTx).not.toHaveBeenCalled();
    });

    it('lets the purchase stand, so the co-signer runs the rest', async () => {
        checkTx.mockResolvedValue({ ok: false, code: 'ET-MEM-003' });
        expect(await precheck(purchase())).toEqual({ ok: true, awaitingCosign: true });
    });

    /** A signature sent to a dry run is one the node holds. */
    it('never carries this device\'s signature', async () => {
        checkTx.mockResolvedValue({ ok: false, code: 'ET-MEM-003' });
        await precheck(purchase());
        await send(purchase());
        for (const [, envelope] of checkTx.mock.calls) {
            expect((envelope as { signatures: unknown[] }).signatures).toEqual([]);
        }
    });
});

describe('a pending entry under review', () => {
    const entry = (signedBy: unknown[]): PendingEntryView =>
        ({
            digest: '00'.repeat(32),
            tx: { Sale: { seller: { Member: 2 }, buyer: { Member: 1 }, amount: 3, maturity_epochs: 0, arb: null } },
            nonce: Array(16).fill(1),
            not_after_epoch: 20_500,
            required: [{ Member: 1 }, { Member: 2 }],
            min_sigs: 2,
            signed_by: signedBy,
            initiator: 2,
            created_secs: 0,
        }) as PendingEntryView;

    it('reads as healthy when the co-signer has signed in the pool', async () => {
        checkTx.mockResolvedValue({ ok: true });
        expect(await checkPending(entry([{ Member: 2 }]))).toEqual({ ok: true, code: undefined });
    });

    it('reads ET-MEM-003 as waiting when somebody else has not signed yet', async () => {
        checkTx.mockResolvedValue({ ok: false, code: 'ET-MEM-003' });
        expect(await checkPending(entry([]))).toEqual({ ok: true, awaitingCosign: true });
    });

    it('reads ET-MEM-003 as a refusal once everybody else has signed', async () => {
        checkTx.mockResolvedValue({ ok: false, code: 'ET-MEM-003' });
        expect(await checkPending(entry([{ Member: 2 }]))).toEqual({ ok: false, code: 'ET-MEM-003' });
    });

    /** The seller reviewing a purchase the buyer signed counts both: a bond
     *  neither can carry is the ledger's verdict, never signed for. */
    it('reads a billing refusal as the verdict once the buyer has signed in the pool', async () => {
        checkTx.mockResolvedValue({ ok: false, code: 'ET-BND-001' });
        expect(await checkPending(entry([{ Member: 2 }]))).toEqual({ ok: false, code: 'ET-BND-001' });
        expect(await checkPending(entry([]))).toEqual({ ok: true, awaitingCosign: true });
    });
});

/**
 * **A scanned code dry-runs as the buyer who signed it.** The buyer's key is
 * nobody's the caller holds, so their signature from the code rides at their
 * index; this device's slot stays empty.
 */
describe('a scanned code', () => {
    const buyerSig = Array(64).fill(9);
    const verified = (): VerifiedOffer =>
        ({
            offer: {
                chainId: 'edet-dev',
                seller: asMember(1),
                buyerKeyHex: 'cc'.repeat(32),
                amount: 30,
                maturityEpochs: 30,
                arb: null,
                nonce: Array(16).fill(3),
                notAfterEpoch: 20_500,
                signature: buyerSig,
            },
            tx: { Sale: { seller: { Member: 1 }, buyer: { Key: Array(32).fill(0xcc) }, amount: 30, maturity_epochs: 30, arb: null } },
            digestHex: '00'.repeat(32),
            buyer: { Key: Array(32).fill(0xcc) },
            me: asMember(1),
        }) as unknown as VerifiedOffer;

    it("carries the buyer's signature at the buyer's index, and none of this device's", async () => {
        checkTx.mockResolvedValue({ ok: true });
        await checkOffer(verified());
        const sale = checkTx.mock.calls[0][1] as { signers: number[][]; signatures: number[][] };
        expect(sale.signers[1]).toEqual(Array(32).fill(0xcc));
        expect(sale.signatures).toEqual([[], buyerSig]);
    });
});

/**
 * **A crank and its one refusal.** A finalize requires nobody's signature, so
 * the node tells nobody but a validator its dry run's outcome: the wallet sends
 * it without one, where it read the public bond quote as "the ledger could not
 * verify who you are" and never sent it. The ledger refuses a finalize with
 * one code whatever is missing (`ET-ROT-004`); the member reads which it is
 * off its own view.
 */
describe('a crank and its one refusal', () => {
    it('sends a crank without a dry run', async () => {
        checkTx.mockResolvedValue({ bond: { amount: 0, release_epochs: 1 } });
        expect(await send(tx.rotateFinalize(1))).toBe(true);
        expect(checkTx).not.toHaveBeenCalled();
        expect(submitTx).toHaveBeenCalledTimes(1);
        expect(get(errorStore).some((e) => e.message.includes('could not verify who you are'))).toBe(false);
    });

    it('still dry-runs a draft a party signs', async () => {
        checkTx.mockResolvedValue({ ok: true });
        await send(tx.rotateVeto(1));
        expect(checkTx).toHaveBeenCalledTimes(1);
    });

    it("reads a finalize refusal off the member's own view", () => {
        const guardian = { guardians: [2, 3], threshold: 2, veto_window_epochs: 30 };
        const me = (pending: { opened_epoch: number } | null) => ({ id: 1, guardian, pending_rotation: pending }) as never;
        expect(rotationNotDue(me(null), 20_470)).toEqual({ pending: false });
        expect(rotationNotDue({ id: 1 } as never, 20_470)).toEqual({ pending: false });
        expect(rotationNotDue(me({ opened_epoch: 20_450 }), 20_470)).toEqual({ pending: true, until: 20_480 });
        expect(rotationNotDue(me({ opened_epoch: 20_440 }), 20_470)).toBeNull();

        myMember.set(me(null));
        expect(rejectionMessage('ET-ROT-004')).toBe('There is no pending rotation.');
        myMember.set(me({ opened_epoch: 20_450 }));
        expect(rejectionMessage('ET-ROT-004')).toContain('The veto window is still open, until');
        myMember.set(me({ opened_epoch: 20_440 }));
        expect(rejectionMessage('ET-ROT-004')).toBe(en.errors['ET-ROT-004']);
        myMember.set(null);
        // No view, no reason read off it.
        expect(rejectionMessage('ET-ROT-004')).toBe(en.errors['ET-ROT-004']);
    });
});
