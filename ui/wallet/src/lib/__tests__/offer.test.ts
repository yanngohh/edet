import { describe, expect, it } from 'vitest';

import { asKey, asMember } from '../api';
import { bytesToHex, derivePublicKey, hexToBytes, signDigest } from '../crypto';
import {
    encodeOffer,
    offerDigestHex,
    offerEnvelope,
    offerTx,
    parseOffer,
    settledOffers,
    verifyOffer,
    type Offer,
    type OfferContext,
    type OpenOffer,
} from '../offer';
import { NOT_AFTER_WINDOW_EPOCHS, toHex, txDigestLocal } from '../txdigest';

const CHAIN = 'edet-test-1';
const buyerSecret = new Uint8Array(32).fill(7);
const sellerSecret = new Uint8Array(32).fill(9);
const buyerKey = derivePublicKey(buyerSecret);
const buyerKeyHex = bytesToHex(Uint8Array.from(buyerKey));
const sellerKeyHex = bytesToHex(Uint8Array.from(derivePublicKey(sellerSecret)));

function signed(partial: Partial<Offer> = {}): Offer {
    const base: Offer = {
        chainId: CHAIN,
        seller: asMember(3),
        buyerKeyHex,
        amount: 50.25,
        maturityEpochs: 30,
        arb: null,
        nonce: Array.from({ length: 16 }, (_, i) => i + 1),
        notAfterEpoch: 20_700,
        signature: [],
        ...partial,
    };
    const digest = txDigestLocal(base.chainId, offerTx(base), base.nonce, base.notAfterEpoch);
    return { ...base, signature: signDigest(digest, buyerSecret) };
}

const ctx: OfferContext = { chainId: CHAIN, epoch: 20_680, me: { member: 3, keyHex: sellerKeyHex } };

describe('a buyer code', () => {
    it('round-trips through its text form', () => {
        const o = signed();
        expect(parseOffer(encodeOffer(o))).toEqual(o);
    });

    it('carries arbitration terms on the purchase itself, and a seller named by key', () => {
        const o = signed({
            seller: asKey(Array.from(hexToBytes(sellerKeyHex))),
            arb: { arbiters: [4, 5], quorum: 2, window_epochs: 10, award_cap: 40 },
        });
        expect(parseOffer(encodeOffer(o))).toEqual(o);
        expect(offerTx(o)).toEqual({
            Sale: {
                seller: o.seller,
                buyer: asKey(buyerKey),
                amount: 50.25,
                maturity_epochs: 30,
                arb: { arbiters: [4, 5], quorum: 2, window_epochs: 10, award_cap: 40 },
            },
        });
    });

    it('is a purchase with no panel unless it carries one', () => {
        expect(offerTx(signed())).toEqual({
            Sale: { seller: asMember(3), buyer: asKey(buyerKey), amount: 50.25, maturity_epochs: 30, arb: null },
        });
    });

    it('carries the offline terms inside what the buyer signs, and the pass beside them', () => {
        const pass = { bytes: 'aa'.repeat(40), signers: [{ key: '11'.repeat(32), sig: '22'.repeat(64) }, { key: '33'.repeat(32), sig: '44'.repeat(64) }] };
        const o = signed({ offline: { passEpoch: 20_690, lo: 1_500, hi: 4_000 }, notAfterEpoch: 20_700 });
        const shown = { ...o, pass };
        expect(parseOffer(encodeOffer(shown))).toEqual(shown);
        expect(offerTx(o)).toEqual({
            Sale: {
                seller: asMember(3),
                buyer: asKey(buyerKey),
                amount: 50.25,
                maturity_epochs: 30,
                arb: null,
                offline: { pass_epoch: 20_690, stretch: { lo: 1_500, hi: 4_000 } },
            },
        });
        // The terms are signed: the same purchase with another stretch is another digest.
        const other = offerTx({ ...o, offline: { passEpoch: 20_690, lo: 1_500, hi: 4_001 } });
        expect(txDigestLocal(CHAIN, other, o.nonce, o.notAfterEpoch)).not.toEqual(txDigestLocal(CHAIN, offerTx(o), o.nonce, o.notAfterEpoch));
        // An empty stretch is an offline purchase the community covers none of; still terms.
        const empty = signed({ offline: { passEpoch: 20_690, lo: 4_000, hi: 4_000 } });
        expect(parseOffer(encodeOffer(empty))?.offline).toEqual({ passEpoch: 20_690, lo: 4_000, hi: 4_000 });
    });

    it('reads no code whose terms or pass are malformed', () => {
        const pass = { bytes: 'aa'.repeat(40), signers: [{ key: '11'.repeat(32), sig: '22'.repeat(64) }] };
        const text = encodeOffer({ ...signed({ offline: { passEpoch: 20_690, lo: 0, hi: 10 } }), pass });
        expect(parseOffer(text.replace(/o=[0-9.]+/, 'o=20690.0'))).toBeNull();
        expect(parseOffer(text.replace(/o=[0-9.]+/, 'o=20690.-1.10'))).toBeNull();
        expect(parseOffer(text.replace(/o=[0-9.]+/, 'o=20690.0.99999999999999999999'))).toBeNull();
        // The signers are key then signature, 96 bytes each: one short is unreadable.
        expect(parseOffer(text.replace(/w=([A-Za-z0-9_-]+)/, (_, w: string) => `w=${w.slice(0, -4)}`))).toBeNull();
        expect(parseOffer(text.replace(/p=[A-Za-z0-9_-]+/, 'p=%%%'))).toBeNull();
    });

    it('keeps an awkward chain id and an awkward amount exact', () => {
        const o = signed({ chainId: 'coöp ledger/2026&co', amount: 0.1 + 0.2 });
        const back = parseOffer(encodeOffer(o));
        expect(back?.chainId).toBe('coöp ledger/2026&co');
        expect(back?.amount).toBe(0.1 + 0.2);
    });

    it('is not something else', () => {
        expect(parseOffer('')).toBeNull();
        expect(parseOffer(`edet://join?c=x&k=${buyerKeyHex}`)).toBeNull();
        expect(parseOffer('https://example.com/?v=1')).toBeNull();
        const text = encodeOffer(signed());
        // A code in another format signs other bytes: unreadable, not unverified.
        expect(parseOffer(text.replace('v=3', 'v=2'))).toBeNull();
        expect(parseOffer(text.replace('v=3', 'v=4'))).toBeNull();
        expect(parseOffer(`${text}&arb=%%%`)).toBeNull();
        expect(parseOffer(text.replace(/g=[0-9a-f]+/, 'g=abc'))).toBeNull();
        expect(parseOffer(text.replace(/a=[0-9.]+/, 'a=-5'))).toBeNull();
        expect(parseOffer(text.replace(/s=m3/, 's=q3'))).toBeNull();
    });
});

describe('checking a buyer code', () => {
    it('accepts a code signed for this seller on this chain', () => {
        const o = signed();
        const r = verifyOffer(o, ctx);
        expect(r.ok).toBe(true);
        if (!r.ok) return;
        expect(r.verified.me).toEqual(asMember(3));
        expect(r.verified.buyer).toEqual(asKey(buyerKey));
        expect(r.verified.digestHex).toBe(toHex(txDigestLocal(CHAIN, offerTx(o), o.nonce, o.notAfterEpoch)));
    });

    it('accepts a seller named by key when that key is this device', () => {
        const o = signed({ seller: asKey(Array.from(hexToBytes(sellerKeyHex))) });
        expect(verifyOffer(o, { ...ctx, me: { member: null, keyHex: sellerKeyHex } }).ok).toBe(true);
    });

    it('refuses a code for another chain before reading anything else', () => {
        expect(verifyOffer(signed({ chainId: 'other' }), ctx)).toEqual({ ok: false, problem: 'chain' });
    });

    it('refuses a code whose fields no longer match its signature', () => {
        const o = signed();
        expect(verifyOffer({ ...o, amount: 500.25 }, ctx)).toEqual({ ok: false, problem: 'signature' });
        expect(verifyOffer({ ...o, seller: asMember(4) }, { ...ctx, me: { member: 4, keyHex: sellerKeyHex } })).toEqual({
            ok: false,
            problem: 'signature',
        });
        expect(verifyOffer({ ...o, notAfterEpoch: o.notAfterEpoch + 1 }, ctx)).toEqual({ ok: false, problem: 'signature' });
    });

    it('refuses a code signed by a key other than the buyer it names', () => {
        const o = signed();
        const digest = txDigestLocal(CHAIN, offerTx(o), o.nonce, o.notAfterEpoch);
        expect(verifyOffer({ ...o, signature: signDigest(digest, sellerSecret) }, ctx)).toEqual({ ok: false, problem: 'signature' });
    });

    it('refuses a code that names a different seller', () => {
        expect(verifyOffer(signed(), { ...ctx, me: { member: 4, keyHex: sellerKeyHex } })).toEqual({ ok: false, problem: 'not-for-me' });
        expect(verifyOffer(signed(), { ...ctx, me: { member: null, keyHex: sellerKeyHex } })).toEqual({ ok: false, problem: 'not-for-me' });
    });

    /**
     * **After a rotation a buyer names the seller by the key the account was
     * seated with** (the pay code's `o=`): it names this member, though this
     * device signs with another key, so the code is this member's to complete
     * and is signed as the member. A key that names nobody here is not.
     */
    it('takes a code naming the key this member was seated with, and signs it as the member', () => {
        const origin = 'aa'.repeat(32);
        const o = signed({ seller: asKey(Array.from(hexToBytes(origin))) });
        const rotated = { ...ctx, me: { member: 3, keyHex: sellerKeyHex, keys: [sellerKeyHex, origin] } };
        const r = verifyOffer(o, rotated);
        expect(r.ok).toBe(true);
        if (r.ok) expect(r.verified.me).toEqual(asMember(3));
        // Without the served keys, or for a device with no member, it is somebody else's.
        expect(verifyOffer(o, ctx)).toEqual({ ok: false, problem: 'not-for-me' });
        expect(verifyOffer(o, { ...rotated, me: { ...rotated.me, member: null } })).toEqual({ ok: false, problem: 'not-for-me' });
        // A code naming this device's own key is signed by that key, as before.
        const own = verifyOffer(signed({ seller: asKey(Array.from(hexToBytes(sellerKeyHex))) }), rotated);
        expect(own.ok && own.verified.me).toEqual(asKey(Array.from(hexToBytes(sellerKeyHex))));
    });

    it('refuses a code whose window has closed', () => {
        expect(verifyOffer(signed({ notAfterEpoch: 20_679 }), ctx)).toEqual({ ok: false, problem: 'expired' });
        expect(verifyOffer(signed({ notAfterEpoch: 20_680 }), ctx).ok).toBe(true);
    });

    /**
     * **A window no ledger takes is refused from above too.** `not_after` is
     * in epochs, and the ledger admits none further than
     * `NOT_AFTER_WINDOW_EPOCHS` past its epoch (`ET-TX-003`), the bound
     * inclusive. An epoch not yet read judges neither end.
     *
     * Mutation that bites: drop the check, or make it `>=`; the code one past
     * the bound is shown for review, or the one at it refused.
     */
    it('refuses a code whose window reaches past the ledger’s longest', () => {
        const at = ctx.epoch! + NOT_AFTER_WINDOW_EPOCHS;
        expect(verifyOffer(signed({ notAfterEpoch: at }), ctx).ok).toBe(true);
        expect(verifyOffer(signed({ notAfterEpoch: at + 1 }), ctx)).toEqual({ ok: false, problem: 'too-long' });
        expect(verifyOffer(signed({ notAfterEpoch: at + 1 }), { ...ctx, epoch: undefined }).ok).toBe(true);
    });
});

describe('the envelope the seller submits', () => {
    it('carries both signatures over the one digest, parties in the transition order', () => {
        const o = signed();
        const r = verifyOffer(o, ctx);
        if (!r.ok) throw new Error(r.problem);
        const myKey = derivePublicKey(sellerSecret);
        const mySig = signDigest(hexToBytes(r.verified.digestHex), sellerSecret);
        const env = offerEnvelope(r.verified, myKey, mySig);
        expect(env.tx).toEqual(offerTx(o));
        expect(env.nonce).toEqual(o.nonce);
        expect(env.not_after_epoch).toBe(o.notAfterEpoch);
        // Sale names seller then buyer.
        expect(env.signers).toEqual([myKey, buyerKey]);
        expect(env.signatures).toEqual([mySig, o.signature]);
    });

    it('keeps the same order when the purchase carries a panel', () => {
        const o = signed({ arb: { arbiters: [4], quorum: 1, window_epochs: 5, award_cap: 10 } });
        const r = verifyOffer(o, ctx);
        if (!r.ok) throw new Error(r.problem);
        const myKey = derivePublicKey(sellerSecret);
        const env = offerEnvelope(r.verified, myKey, [1]);
        expect(env.signers).toEqual([myKey, buyerKey]);
        expect(env.signatures).toEqual([[1], o.signature]);
    });
});

describe('a code once the seller has completed it', () => {
    const offerOf = (nonceByte: number): Offer => {
        const nonce = new Array(16).fill(nonceByte);
        const unsigned: Offer = {
            chainId: CHAIN,
            seller: asMember(1),
            buyerKeyHex,
            amount: 30,
            maturityEpochs: 30,
            arb: null,
            nonce,
            notAfterEpoch: 100,
            signature: [],
        };
        const digest = txDigestLocal(CHAIN, offerTx(unsigned), nonce, 100);
        return { ...unsigned, signature: signDigest(digest, buyerSecret) };
    };
    const openOf = (o: Offer): OpenOffer => ({
        payload: encodeOffer(o),
        seller: o.seller,
        amount: o.amount,
        maturityEpochs: o.maturityEpochs,
        notAfterEpoch: o.notAfterEpoch,
        createdSecs: 0,
    });

    it('commits under the digest its buyer signed, recomputed from the code alone', () => {
        const o = offerOf(1);
        expect(offerDigestHex(openOf(o))).toBe(toHex(txDigestLocal(CHAIN, offerTx(o), o.nonce, o.notAfterEpoch)));
        expect(offerDigestHex({ ...openOf(o), payload: 'edet://buy?v=2&garbage' })).toBeNull();
    });

    it('is retired by a decided outcome and by nothing else', () => {
        const a = openOf(offerOf(1)), b = openOf(offerOf(2)), c = openOf(offerOf(3)), d = openOf(offerOf(4));
        const answers: Record<string, any> = {
            [offerDigestHex(a)!]: { status: 'ok' },
            [offerDigestHex(b)!]: { status: 'rejected', code: 'ET-BND-001' },
            [offerDigestHex(c)!]: { status: 'unknown' },
        };
        const settled = settledOffers([a, b, c, d], (h) => answers[h]);
        expect(settled.map((s) => s.offer.payload)).toEqual([a.payload, b.payload]);
        expect(settled[1].outcome).toEqual({ status: 'rejected', code: 'ET-BND-001' });
    });
});
