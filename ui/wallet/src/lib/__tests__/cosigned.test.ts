/**
 * **A purchase both parties signed while no node answered.** The seller's
 * device shows it back as a signed code that is the buyer's code, field for
 * field, with the seller's key and signature beside it; the envelope either
 * side rebuilds from it is the one the seller kept, byte for byte, so the
 * ledger sees one transaction whoever sends it. The buyer's device takes it
 * only as the completion of a code it showed, both signatures checked over
 * the digest it computes itself. Before signing offline the seller's device
 * refuses what it can see the ledger would refuse, a buyer it cannot place,
 * a closed window and a buyer past the ceiling the member wrote, in that
 * order — with none written, any amount is signed; and the list
 * keeps a refused or expired purchase, marked, until it is dismissed.
 *
 * Mutations that bite: put the seller's signature second in the envelope;
 * take a signed code the device never showed, or one whose seller signature
 * does not verify; let a dust-sized amount, a suspended seller or a bad panel
 * through offline; count a decided purchase toward the ceiling; refuse an
 * amount with no ceiling written; drop a refused purchase from the list;
 * count a code read again beside itself, or sign it twice.
 */
import { beforeEach, describe, expect, it } from 'vitest';
import { get } from 'svelte/store';

import { chooseActor, clearActor, keyring, rememberSecret } from '../actors';
import { asKey, asMember } from '../api';
import { bytesToHex, derivePublicKey, signDigest } from '../crypto';
import {
    ET_ARB_BAD_TERMS,
    ET_CTR_BAD_AMOUNT,
    ET_CTR_MATURITY_TOO_LONG,
    ET_CTR_MATURITY_TOO_SHORT,
    ET_CTR_SELF_DEAL,
    ET_MEM_NOT_ACTIVE,
    ET_MEM_SUSPENDED_NO_ORIGINATION,
    buyerWaiting,
    dropWaiting,
    encodeSigned,
    holdRefusal,
    keepWaiting,
    localSaleRefusal,
    markWaiting,
    parseSigned,
    signedEnvelope,
    signedUnderPass,
    stillWaiting,
    takeSignedCode,
    waitingFrom,
    waitingPurchases,
    type SignedOffer,
    type WaitingPurchase,
} from '../cosigned';
import { DEFAULT_NETWORK, declaredChainId } from '../networks';
import { customChainId, networkId } from '../node';
import { encodeOffer, offerDigestHex, offerEnvelope, offerTx, verifyOffer, type Offer, type OpenOffer } from '../offer';
import { toHex, txDigestLocal } from '../txdigest';

const CHAIN = declaredChainId(DEFAULT_NETWORK)!;
const buyerSecret = new Uint8Array(32).fill(7);
const sellerSecret = new Uint8Array(32).fill(9);
const buyerKey = derivePublicKey(buyerSecret);
const buyerKeyHex = bytesToHex(Uint8Array.from(buyerKey));
const sellerKey = derivePublicKey(sellerSecret);
const sellerKeyHex = bytesToHex(Uint8Array.from(sellerKey));

function buyerCode(partial: Partial<Offer> = {}): Offer {
    const base: Offer = {
        chainId: CHAIN,
        seller: asMember(3),
        buyerKeyHex,
        amount: 40,
        maturityEpochs: 30,
        arb: null,
        nonce: Array.from({ length: 16 }, (_, i) => i + 1),
        notAfterEpoch: 20_030,
        signature: [],
        ...partial,
    };
    return { ...base, signature: signDigest(digestOf(base), buyerSecret) };
}

function digestOf(o: Offer): Uint8Array {
    return txDigestLocal(o.chainId, offerTx(o), o.nonce, o.notAfterEpoch);
}

function sellerSigned(o: Offer): SignedOffer {
    return { offer: o, sellerKeyHex, sellerSignature: signDigest(digestOf(o), sellerSecret) };
}

const shownOf = (o: Offer): OpenOffer => ({
    payload: encodeOffer(o),
    seller: o.seller,
    amount: o.amount,
    maturityEpochs: o.maturityEpochs,
    notAfterEpoch: o.notAfterEpoch,
    createdSecs: 1,
});

describe('the signed code', () => {
    it('round-trips, and carries the buyer’s code field for field', () => {
        const s = sellerSigned(buyerCode());
        const text = encodeSigned(s);
        expect(text.startsWith('edet://signed?')).toBe(true);
        expect(parseSigned(text)).toEqual(s);
        expect(offerDigestHex(shownOf(parseSigned(text)!.offer))).toBe(toHex(digestOf(s.offer)));
    });

    it('is nothing with a seller key or signature missing or malformed', () => {
        const text = encodeSigned(sellerSigned(buyerCode()));
        expect(parseSigned(encodeOffer(buyerCode()))).toBeNull();
        expect(parseSigned(text.replace(/&sg=[0-9a-f]+/, ''))).toBeNull();
        expect(parseSigned(text.replace(/sk=[0-9a-f]{2}/, 'sk=zz'))).toBeNull();
        expect(parseSigned('edet://signed?sk=00&sg=00')).toBeNull();
    });

    it('stands for the very envelope the seller kept, seller first', () => {
        const o = buyerCode();
        const s = sellerSigned(o);
        const verified = verifyOffer(o, { chainId: CHAIN, epoch: 20_000, me: { member: 3, keyHex: sellerKeyHex } });
        expect(verified.ok).toBe(true);
        if (!verified.ok) return;
        const kept = offerEnvelope(verified.verified, sellerKey, s.sellerSignature);
        expect(JSON.stringify(signedEnvelope(parseSigned(encodeSigned(s))!))).toBe(JSON.stringify(kept));
        expect(kept.signers).toEqual([sellerKey, buyerKey]);
    });
});

describe('the buyer takes a signed code back', () => {
    const ctx = (shown: OpenOffer[]) => ({ chainId: CHAIN, myKeyHex: buyerKeyHex, shown });

    it('as the completion of a code it showed', () => {
        const o = buyerCode();
        const r = takeSignedCode(encodeSigned(sellerSigned(o)), ctx([shownOf(buyerCode({ amount: 12 })), shownOf(o)]));
        expect(r.ok).toBe(true);
        if (!r.ok) return;
        expect(r.digestHex).toBe(toHex(digestOf(o)));
        expect(r.shown.payload).toBe(encodeOffer(o));
        const w = buyerWaiting(r.signed, r.digestHex, ` ${encodeSigned(sellerSigned(o))} `, 5);
        expect(w).toMatchObject({ role: 'buyer', counterparty: asMember(3), amount: 40, notAfterEpoch: 20_030, createdSecs: 5 });
        expect(w.code).toBe(encodeSigned(sellerSigned(o)));
    });

    it('and as nothing else, saying why', () => {
        const o = buyerCode();
        const text = encodeSigned(sellerSigned(o));
        const problem = (raw: string, c = ctx([shownOf(o)])) => {
            const r = takeSignedCode(raw, c);
            return r.ok ? 'taken' : r.problem;
        };
        expect(problem('edet://buy?v=2')).toBe('unreadable');
        expect(problem(text, { ...ctx([shownOf(o)]), chainId: 'edet-other' })).toBe('chain');
        expect(problem(text, { ...ctx([shownOf(o)]), myKeyHex: sellerKeyHex })).toBe('not-mine');
        expect(problem(text, ctx([]))).toBe('unknown-code');
        const forged: SignedOffer = { ...sellerSigned(o), sellerSignature: signDigest(digestOf(buyerCode({ amount: 1 })), sellerSecret) };
        expect(problem(encodeSigned(forged))).toBe('signature');
        expect(problem(text)).toBe('taken');
    });
});

describe('what a device checks offline', () => {
    const terms = { dust: 0.01, minMaturity: 7 };
    const sale = { amount: 40, maturityEpochs: 30, arb: null, seller: 3, buyer: 5 };

    it('passes an ordinary purchase', () => {
        expect(localSaleRefusal(sale, terms)).toBeNull();
        expect(localSaleRefusal({ ...sale, maturityEpochs: 0 }, terms)).toBeNull();
    });

    it('refuses what the ledger would refuse on the purchase’s own fields and the terms', () => {
        expect(localSaleRefusal({ ...sale, amount: 0.01 }, terms)).toBe(ET_CTR_BAD_AMOUNT);
        expect(localSaleRefusal({ ...sale, amount: Number.NaN }, terms)).toBe(ET_CTR_BAD_AMOUNT);
        expect(localSaleRefusal({ ...sale, buyer: 3 }, terms)).toBe(ET_CTR_SELF_DEAL);
        expect(localSaleRefusal({ ...sale, maturityEpochs: 6 }, terms)).toBe(ET_CTR_MATURITY_TOO_SHORT);
        expect(localSaleRefusal({ ...sale, maturityEpochs: 10_001 }, terms)).toBe(ET_CTR_MATURITY_TOO_LONG);
    });

    it('refuses on the parties’ status as last read', () => {
        expect(localSaleRefusal({ ...sale, sellerStatus: 'suspended' }, terms)).toBe(ET_MEM_SUSPENDED_NO_ORIGINATION);
        expect(localSaleRefusal({ ...sale, sellerStatus: 'exited' }, terms)).toBe(ET_MEM_NOT_ACTIVE);
        expect(localSaleRefusal({ ...sale, buyerStatus: 'suspended' }, terms)).toBe(ET_MEM_NOT_ACTIVE);
        expect(localSaleRefusal({ ...sale, sellerStatus: 'active', buyerStatus: 'active' }, terms)).toBeNull();
    });

    it('refuses a panel the ledger would not seat', () => {
        const arb = { arbiters: [8, 9], quorum: 2, window_epochs: 10, award_cap: 40 };
        expect(localSaleRefusal({ ...sale, arb }, terms)).toBeNull();
        for (const bad of [
            { ...arb, quorum: 0 },
            { ...arb, quorum: 3 },
            { ...arb, arbiters: Array.from({ length: 17 }, (_, i) => 10 + i) },
            { ...arb, window_epochs: 0 },
            { ...arb, window_epochs: 10_001 },
            { ...arb, award_cap: -1 },
            { ...arb, arbiters: [5, 9] },
            { ...arb, arbiters: [3, 9] },
        ]) {
            expect(localSaleRefusal({ ...sale, arb: bad }, terms)).toBe(ET_ARB_BAD_TERMS);
        }
    });
});

const waiting = (over: Partial<WaitingPurchase> = {}): WaitingPurchase => ({
    digestHex: 'ab'.repeat(32),
    role: 'seller',
    counterparty: asMember(5),
    amount: 20,
    maturityEpochs: 30,
    notAfterEpoch: 20_030,
    createdSecs: 1,
    envelope: { tx: {}, nonce: [], not_after_epoch: 20_030, signers: [], signatures: [] },
    code: 'edet://signed?x',
    ...over,
});

describe('whether a seller’s device signs offline', () => {
    const input = (over: Partial<Parameters<typeof holdRefusal>[0]> = {}) => ({
        buyer: 5 as number | null,
        seller: 3,
        amount: 20,
        maturityEpochs: 30,
        arb: null,
        notAfterEpoch: 20_030,
        epochNow: 20_010 as number | null,
        terms: { dust: 0.01, minMaturity: 7 },
        waiting: [] as WaitingPurchase[],
        ceiling: 50 as number | null,
        ...over,
    });

    it('signs a named buyer within the ceiling', () => {
        expect(holdRefusal(input())).toBeNull();
        expect(holdRefusal(input({ amount: 50 }))).toBeNull();
    });

    it('refuses, in order: a buyer it cannot place, a closed window, the ledger’s refusal, the ceiling', () => {
        expect(holdRefusal(input({ buyer: null, notAfterEpoch: 1, amount: 0 }))).toEqual({ kind: 'unnamed' });
        expect(holdRefusal(input({ epochNow: 20_031, amount: 0 }))).toEqual({ kind: 'expired' });
        expect(holdRefusal(input({ amount: 0 }))).toEqual({ kind: 'ledger', code: ET_CTR_BAD_AMOUNT });
        expect(holdRefusal(input({ amount: 50.01 }))).toEqual({ kind: 'ceiling', ceiling: 50, total: 50.01 });
    });

    it('judges no window with nothing read', () => {
        expect(holdRefusal(input({ epochNow: null, notAfterEpoch: 1 }))).toBeNull();
    });

    it('counts that buyer’s purchases still waiting here, and only those', () => {
        const list = [
            waiting({ digestHex: '01', amount: 20 }),
            waiting({ digestHex: '02', amount: 15 }),
            waiting({ digestHex: '03', amount: 100, refused: 'ET-CTR-004' }),
            waiting({ digestHex: '04', amount: 100, expired: true }),
            waiting({ digestHex: '05', amount: 100, counterparty: asMember(6) }),
            waiting({ digestHex: '06', amount: 100, role: 'buyer' }),
            waiting({ digestHex: '07', amount: 100, counterparty: asKey(Array(32).fill(5)) }),
        ];
        expect(waitingFrom(list, 5)).toBe(35);
        expect(holdRefusal(input({ waiting: list, amount: 15 }))).toBeNull();
        expect(holdRefusal(input({ waiting: list, amount: 15.5 }))).toEqual({ kind: 'ceiling', ceiling: 50, total: 50.5 });
    });

    it('counts a code it reads again once, not beside itself', () => {
        const list = [
            waiting({ digestHex: '01', amount: 30, offline: { passEpoch: 20_000, lo: 0, hi: 3_000 } }),
            waiting({ digestHex: '02', amount: 10, offline: { passEpoch: 20_000, lo: 3_000, hi: 4_000 } }),
        ];
        expect(waitingFrom(list, 5)).toBe(40);
        expect(waitingFrom(list, 5, '01')).toBe(10);
        expect(signedUnderPass(list, 5, 20_000)).toBe(4_000);
        expect(signedUnderPass(list, 5, 20_000, '02')).toBe(3_000);
        expect(signedUnderPass(list, 5, 20_000, '01')).toBe(4_000);
    });

    it('signs no purchase it signed already and keeps, whatever became of it, before any other check', () => {
        const kept = waiting({ digestHex: '01', amount: 30 });
        expect(holdRefusal(input({ digestHex: '01', waiting: [kept], amount: 30 }))).toEqual({ kind: 'held' });
        expect(holdRefusal(input({ digestHex: '01', waiting: [{ ...kept, refused: 'ET-MEM-001' }], buyer: null }))).toEqual({ kind: 'held' });
        expect(holdRefusal(input({ digestHex: '01', waiting: [{ ...kept, role: 'buyer' }], amount: 30 }))).toBeNull();
        expect(holdRefusal(input({ digestHex: '02', waiting: [kept], amount: 20 }))).toBeNull();
        expect(holdRefusal(input({ digestHex: '02', waiting: [kept], amount: 20.5 }))).toEqual({ kind: 'ceiling', ceiling: 50, total: 50.5 });
    });

    it('signs any amount where the member wrote no ceiling, and still refuses what the ledger would', () => {
        const list = [waiting({ digestHex: '01', amount: 900 })];
        expect(holdRefusal(input({ ceiling: null, amount: 1_000_000 }))).toBeNull();
        expect(holdRefusal(input({ ceiling: null, waiting: list, amount: 5_000 }))).toBeNull();
        expect(holdRefusal(input({ ceiling: null, amount: 0 }))).toEqual({ kind: 'ledger', code: ET_CTR_BAD_AMOUNT });
        expect(holdRefusal(input({ ceiling: null, buyer: null }))).toEqual({ kind: 'unnamed' });
    });
});

describe('the list of purchases waiting for the ledger', () => {
    beforeEach(() => {
        window.localStorage.clear();
        keyring.set({});
        clearActor();
        networkId.set(DEFAULT_NETWORK);
        customChainId.set('');
        rememberSecret(1, new Uint8Array(32).fill(1));
        chooseActor(1);
    });

    const digests = () => get(waitingPurchases).map((w) => w.digestHex);

    it('keeps a purchase once, marks it refused or expired, and lets it go only when told', () => {
        const stop = waitingPurchases.subscribe(() => {});
        try {
            keepWaiting(waiting({ digestHex: '01' }));
            keepWaiting(waiting({ digestHex: '02' }));
            keepWaiting(waiting({ digestHex: '01', amount: 30 }));
            expect(digests()).toEqual(['01', '02']);
            expect(get(waitingPurchases)[0].amount).toBe(30);
            markWaiting('01', { refused: 'ET-CTR-004' });
            markWaiting('02', { expired: true });
            expect(get(waitingPurchases).map(stillWaiting)).toEqual([false, false]);
            expect(digests()).toEqual(['01', '02']);
            dropWaiting('01');
            expect(digests()).toEqual(['02']);
        } finally {
            stop();
        }
    });

    it('is the identity’s own', () => {
        const stop = waitingPurchases.subscribe(() => {});
        try {
            keepWaiting(waiting({ digestHex: '01' }));
            rememberSecret(2, new Uint8Array(32).fill(2));
            chooseActor(2);
            expect(digests()).toEqual([]);
            chooseActor(1);
            expect(digests()).toEqual(['01']);
        } finally {
            stop();
        }
    });
});
