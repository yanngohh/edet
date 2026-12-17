/**
 * Two things the node says only to a party, and one it says only once.
 *
 * **A completing signature is not a queued transaction.** The node assembles
 * a completed request and pushes it through the `/tx` ingress, which may drop
 * it — the bond screen, the authorisation screen — and answers
 * `queued: false`. The entry has left the pool by then; reported as signed, the
 * member (or the acceptance rule, signing while nobody watches) is told a
 * trade went through that nothing will record, and `watchOutcome` never hears
 * of an envelope that was never queued.
 *
 * **A bond quote is asked as a party.** The node serves whether the free
 * allowance can apply at all only to a caller one of whose keys the draft
 * claims (`views::check_tx`); a quote naming nobody is answered without it,
 * and a trade opening an account then reads as free.
 *
 * Nothing a test starts runs on after it. A completion on its way starts
 * `watchOutcome`, which polls on a timer after its test has returned; each test
 * stops it (`stopWatchingOutcomes`), or its next poll reads the mock the next
 * test reset and rejects where nobody waits. And `signPending` asks for a
 * refresh 400 and 1,200 ms on (`refreshSoon`), which polls whatever node
 * `local` names: a node running on this box answers, and its epoch closes the
 * window of the request a later test signs. It is stubbed.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { get } from 'svelte/store';

import en from '../../locales/en.json';

const { checkTx, pendingSign, txOutcome, SECRET } = vi.hoisted(() => ({
    checkTx: vi.fn(),
    pendingSign: vi.fn(),
    txOutcome: vi.fn(),
    SECRET: new Uint8Array(32).fill(7),
}));

vi.mock('../api', async () => {
    const actual = await vi.importActual<typeof import('../api')>('../api');
    return {
        ...actual,
        checkTx: (...a: unknown[]) => checkTx(...a),
        pendingSign: (...a: unknown[]) => pendingSign(...a),
        txOutcome: (...a: unknown[]) => txOutcome(...a),
    };
});

vi.mock('../node', async () => {
    const actual = await vi.importActual<typeof import('../node')>('../node');
    return { ...actual, refreshSoon: () => {} };
});

vi.mock('../actors', async () => {
    const { writable } = await import('svelte/store');
    const own = (p: any) => typeof p === 'object' && p && 'Member' in p && p.Member === 1;
    return {
        currentActorId: writable<number | null>(1),
        holdsSecret: (id: number) => id === 1,
        heldSecret: (id: number) => (id === 1 ? SECRET : null),
        heldSecretOfParty: (p: any) => (own(p) ? SECRET : null),
        holdsParty: (p: any) => own(p),
        secretOfParty: () => SECRET,
        setNickname: () => {},
    };
});

import { asKey, asMember, tx, type PendingEntryView } from '../api';
import { derivePublicKey } from '../crypto';
import { toHex, txDigestLocal } from '../txdigest';
import { membersList, networkId, networkView, paramsView } from '../node';
import { bondClass, quoteBond, signPending, stopWatchingOutcomes } from '../submit';
import { errorStore } from '../../common/errorStore';

addMessages('en', en as never);
init({ fallbackLocale: 'en', initialLocale: 'en' });

const KEY1 = Array.from(derivePublicKey(SECRET))
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('');

beforeEach(() => {
    checkTx.mockReset();
    pendingSign.mockReset();
    txOutcome.mockReset();
    errorStore.clearErrors();
    networkId.set('local');
    networkView.set({ chain_id: 'edet-dev', epoch: 20_470 } as never);
    paramsView.set({ governed: [], bond_unit: 20 } as never);
    membersList.set([
        { id: 1, address: '0x' + '11'.repeat(20), keys: [KEY1], status: 'active', debt: 0, balance: 0 },
        { id: 2, address: '0x' + '22'.repeat(20), keys: ['bb'.repeat(32)], status: 'active', debt: 0, balance: 0 },
    ]);
});

afterEach(() => stopWatchingOutcomes());

// A purchase member 2 opened from me (member 1): my signature completes it.
function entry(): PendingEntryView {
    const sale = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 30 } };
    const nonce = Array(16).fill(4);
    const notAfter = 20_500;
    return {
        digest: toHex(txDigestLocal('edet-dev', sale as never, nonce, notAfter)),
        tx: sale,
        nonce,
        not_after_epoch: notAfter,
        required: [{ Member: 1 }, { Member: 2 }],
        min_sigs: 2,
        signed_by: [{ Member: 2 }],
        initiator: 2,
        created_secs: 0,
    } as PendingEntryView;
}

const messages = () => get(errorStore).map((e) => e.message);

describe('a signature that completes a request', () => {
    it('is a success when the node queued what it assembled', async () => {
        pendingSign.mockResolvedValue({ ok: true, completed: true, queued: true, hash: 'ab'.repeat(32) });
        txOutcome.mockResolvedValue({ status: 'ok' });
        expect(await signPending(entry())).toBe(true);
    });

    it('is a failure, with the ledger\'s reason, when the ingress dropped it', async () => {
        pendingSign.mockResolvedValue({ ok: true, completed: true, queued: false, hash: 'ab'.repeat(32) });
        // Never queued, so no outcome: the node has not heard of it.
        txOutcome.mockResolvedValue({ status: 'unknown' });
        // What this device's half runs into once the pool no longer holds the
        // other signature: the bond screen that dropped it.
        checkTx.mockResolvedValue({ ok: false, code: 'ET-BND-001' });
        expect(await signPending(entry())).toBe(false);
        expect(checkTx).toHaveBeenCalledOnce();
        expect(messages().some((m) => m.includes('set aside'))).toBe(true);
    });

    it('says so plainly when the check cannot name the reason', async () => {
        pendingSign.mockResolvedValue({ ok: true, completed: true, queued: false, hash: 'ab'.repeat(32) });
        txOutcome.mockResolvedValue({ status: 'unknown' });
        checkTx.mockResolvedValue({ ok: false, code: 'ET-MEM-003' });
        expect(await signPending(entry())).toBe(false);
        expect(messages().some((m) => m.includes('nothing was recorded'))).toBe(true);
    });

    it('is on its way after all when an identical envelope is already queued', async () => {
        pendingSign.mockResolvedValue({ ok: true, completed: true, queued: false, hash: 'ab'.repeat(32) });
        txOutcome.mockResolvedValue({ status: 'pending' });
        expect(await signPending(entry())).toBe(true);
        expect(checkTx).not.toHaveBeenCalled();
    });

    it('takes a node that does not report queuing at its word', async () => {
        pendingSign.mockResolvedValue({ ok: true, completed: true, hash: null });
        expect(await signPending(entry())).toBe(true);
    });
});

describe('a bond quote', () => {
    it('names this member, so the node answers it as a party', async () => {
        checkTx.mockResolvedValue({ bond: { amount: 20, release_epochs: 1, allowance_applies: false } });
        const quote = await quoteBond(tx.sale({ seller: asKey(Array(32).fill(0xcc)), buyer: asMember(1), amount: 0, maturityEpochs: 30, sellerConfirmed: true }));
        expect(quote?.allowance_applies).toBe(false);
        const envelope = checkTx.mock.calls[0][1] as { signers: number[][]; signatures: unknown[] };
        expect(envelope.signers).toEqual([derivePublicKey(SECRET)]);
        // Named, never signed: a signature sent to a dry run is one the node holds.
        expect(envelope.signatures).toEqual([]);
    });

    it('asks again for another key, since whether it has a row is the question', () => {
        const a = tx.sale({ seller: asKey(Array(32).fill(0xcc)), buyer: asMember(1), amount: 0, maturityEpochs: 30, sellerConfirmed: true });
        const b = tx.sale({ seller: asKey(Array(32).fill(0xdd)), buyer: asMember(1), amount: 0, maturityEpochs: 30, sellerConfirmed: true });
        const m = tx.sale({ seller: asMember(2), buyer: asMember(1), amount: 0, maturityEpochs: 30, sellerConfirmed: true });
        expect(bondClass(a.tx)).not.toBe(bondClass(b.tx));
        expect(bondClass(a.tx)).not.toBe(bondClass(m.tx));
        expect(bondClass(m.tx)).toBe('Sale');
    });
});
