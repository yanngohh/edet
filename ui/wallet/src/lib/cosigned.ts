/**
 * **A purchase both parties signed while no node answered.**
 *
 * Offline a member's purchase leaves the buyer's device as the same code a
 * buyer with no account shows (`offer.ts`), and the seller signs it on theirs
 * as they would online. What they cannot do is send it: so the seller's
 * device keeps the whole envelope, both signatures on it, until a node
 * answers, and shows it back as a SECOND code — the buyer's code with the
 * seller's signature beside it — which the buyer may scan too. Whichever of
 * the two reaches a node first sends it; the ledger applies one envelope once
 * (its id is the digest both signed, `apply::replay`), and the other's send
 * then reads as already there.
 *
 * It is paid when the ledger orders it, as any purchase is: from the buyer's
 * negative debt, then covered by the community as far as the stretch of the
 * buyer's count it claims is free and the buyer's room reaches, provided it
 * is ordered within the cover window of the buyer's pass (`pass.ts`), and the
 * rest an IOU the seller holds alone. Each device keeps how it expected it to
 * be paid when it signed (`ExpectedSplit`), and says so when the ledger books
 * it otherwise. Each is kept here, filed under
 * the identity that signed it and the chain (`filing.ts::keyFilingNow`), and
 * shown under Transactions with the day it must reach the ledger by; it
 * leaves this list when the ledger books it, and stays, marked, when the
 * ledger refused it or its window closed before it was sent, until the member
 * dismisses it. Nothing here is ever dropped unseen.
 *
 * Signing and sending are `submit.ts`'s (`holdOffer`, `sendWaiting`); this
 * module holds the code's format, the list, and the checks a device can make
 * on what it last read before it signs offline (`localSaleRefusal`).
 */
import { writable } from 'svelte/store';

import type { ArbTermsView, MemberStatus, Party, SignedTx } from './api';
import { partyMember } from './api';
import { hexToBytes, verifyDigest } from './crypto';
import { actingKeyFiling, filedUnder, fileUnder, keyFilingNow, type KeyFiling } from './filing';
import {
    encodeOffer,
    offerDigestHex,
    offerTx,
    parseOffer,
    type ExpectedSplit,
    type Offer,
    type OfflineTerms,
    type OpenOffer,
} from './offer';
import { MAX_COUNT, OFFLINE_WINDOW_EPOCHS } from './pass';
import { MINOR, toMinor } from './repay';
import { toHex, txDigestLocal } from './txdigest';

// ------------------------------------------------------------ the code ------

const SIGNED = /^edet:\/\/signed\?(.*)$/i;
const HEX = (n: number) => new RegExp(`^[0-9a-f]{${n}}$`);

/** A buyer's code as the seller signed it back. */
export interface SignedOffer {
    offer: Offer;
    /** The key the seller signed with: the account's own, now. */
    sellerKeyHex: string;
    /** The seller's Ed25519 signature over the same digest. */
    sellerSignature: number[];
}

/**
 * `edet://signed?…`: the buyer's code, field for field, with the seller's key
 * (`sk`) and signature (`sg`) beside it. Nothing the buyer signed is written
 * again in another form, so the buyer's device recomputes the same digest
 * from it and recognises the code it showed. The buyer's pass is left out:
 * the buyer holds it, and nobody signed it into the purchase.
 */
export function encodeSigned(s: SignedOffer): string {
    const rest = encodeOffer({ ...s.offer, pass: null }).replace(/^edet:\/\/buy\?/, '');
    const q = new URLSearchParams(rest);
    q.set('sk', s.sellerKeyHex.toLowerCase());
    q.set('sg', toHex(Uint8Array.from(s.sellerSignature)));
    return `edet://signed?${q.toString()}`;
}

/** Parse a signed code; null for anything else, or any field malformed. */
export function parseSigned(raw: string): SignedOffer | null {
    const m = raw.trim().match(SIGNED);
    if (!m) return null;
    const q = new URLSearchParams(m[1]);
    const sk = (q.get('sk') ?? '').toLowerCase();
    const sg = (q.get('sg') ?? '').toLowerCase();
    if (!HEX(64).test(sk) || !HEX(128).test(sg)) return null;
    q.delete('sk');
    q.delete('sg');
    const offer = parseOffer(`edet://buy?${q.toString()}`);
    if (!offer) return null;
    return { offer, sellerKeyHex: sk, sellerSignature: Array.from(hexToBytes(sg)) };
}

/** The envelope a signed code stands for: both signatures, seller first. */
export function signedEnvelope(s: SignedOffer): SignedTx {
    return {
        tx: offerTx(s.offer) as unknown as Record<string, unknown>,
        nonce: s.offer.nonce,
        not_after_epoch: s.offer.notAfterEpoch,
        signers: [Array.from(hexToBytes(s.sellerKeyHex)), Array.from(hexToBytes(s.offer.buyerKeyHex))],
        signatures: [s.sellerSignature, s.offer.signature],
    };
}

// ------------------------------------------------------------ the list ------

/** A purchase both parties signed, waiting for the ledger on this device. */
export interface WaitingPurchase {
    /** The digest both signed: the trade's id on the ledger, and what its
     *  outcome is asked by. */
    digestHex: string;
    /** Which side of it this device signed. */
    role: 'buyer' | 'seller';
    /** The other party: the seller as the code names them, or the buyer's account. */
    counterparty: Party;
    amount: number;
    maturityEpochs: number;
    /** The last epoch the ledger may still apply it in. */
    notAfterEpoch: number;
    createdSecs: number;
    /** The whole envelope, both signatures on it. */
    envelope: SignedTx;
    /** The signed code, for the other party to send it too. */
    code: string;
    /** The ledger refused it, with this code. */
    refused?: string;
    /** Its window closed before this device sent it. */
    expired?: boolean;
    /** The offline terms the buyer signed, where it carries any. */
    offline?: OfflineTerms | null;
    /** How this device expected it to be paid when it was signed. */
    expected?: ExpectedSplit;
    /** How the ledger read it when this device sent it, major units: what a
     *  dry run of the envelope said it books then (`CheckResult.booked`). */
    sentSplit?: { covered: number; iou: number };
    /** The ledger turned it away for a while (a seller's bond budget): it is
     *  sent again, and the code is why. */
    later?: string;
}

const WAITING_KEY = 'edet.cosigned';

function isWaiting(w: unknown): w is WaitingPurchase {
    const o = w as Partial<WaitingPurchase> | null;
    return (
        !!o &&
        typeof o.digestHex === 'string' &&
        (o.role === 'buyer' || o.role === 'seller') &&
        !!o.counterparty &&
        typeof o.amount === 'number' &&
        typeof o.notAfterEpoch === 'number' &&
        !!o.envelope &&
        typeof o.code === 'string'
    );
}

function load(filing: KeyFiling | null): WaitingPurchase[] {
    const list = filedUnder(WAITING_KEY, filing);
    return Array.isArray(list) ? list.filter(isWaiting) : [];
}

/** The acting identity's purchases waiting for the ledger. */
export const waitingPurchases = writable<WaitingPurchase[]>([], (set) =>
    actingKeyFiling().subscribe((filing) => set(load(filing))),
);

function change(edit: (list: WaitingPurchase[]) => WaitingPurchase[]): void {
    const filing = keyFilingNow();
    if (filing === null) return;
    const list = load(filing);
    const next = edit(list);
    if (next === list) return;
    fileUnder(WAITING_KEY, filing, next);
    waitingPurchases.set(next);
}

/** Keep `w`, in place of any with the same digest. */
export function keepWaiting(w: WaitingPurchase): void {
    change((list) => [w, ...list.filter((x) => x.digestHex !== w.digestHex)]);
}

/**
 * **What a booking pays at once**, major units: the part of `amount` neither
 * the cover nor the IOU carries, so what the seller owes the buyer and the
 * buyer's negative debt pay, as the dry run that read `covered` and `iou`
 * books it (`sentSplit`). Taken in minor units, so the rounding of the two
 * figures never shows as a part of its own.
 */
export function paidAtOnce(amount: number, covered: number, iou: number): number {
    return Math.max(0, toMinor(amount) - toMinor(covered) - toMinor(iou)) / MINOR;
}

/** Mark a kept purchase: refused, expired, turned away for a while, or how the ledger read it when sent. */
export function markWaiting(digestHex: string, mark: Partial<Pick<WaitingPurchase, 'refused' | 'expired' | 'later' | 'sentSplit'>>): void {
    change((list) => (list.some((x) => x.digestHex === digestHex) ? list.map((x) => (x.digestHex === digestHex ? { ...x, ...mark } : x)) : list));
}

/** Take a purchase off the list: booked, or dismissed by the member. */
export function dropWaiting(digestHex: string): void {
    change((list) => (list.some((x) => x.digestHex === digestHex) ? list.filter((x) => x.digestHex !== digestHex) : list));
}

/** A purchase still on its way: neither refused nor past its window. */
export function stillWaiting(w: WaitingPurchase): boolean {
    return w.refused === undefined && w.expired !== true;
}

/**
 * **What one buyer's purchases waiting on this device come to**, the ones
 * this device signed as their seller and the ledger has not decided, other
 * than the purchase of digest `except`: a code read again is not counted
 * beside itself.
 */
export function waitingFrom(list: readonly WaitingPurchase[], buyer: number, except?: string): number {
    return list
        .filter((w) => w.role === 'seller' && stillWaiting(w) && partyMember(w.counterparty) === buyer && w.digestHex !== except)
        .reduce((sum, w) => sum + w.amount, 0);
}

// ------------------------------------------- the buyer takes it back ------

/** Why a signed code was not taken, in the order the checks run. */
export type SignedCodeProblem = 'unreadable' | 'chain' | 'not-mine' | 'unknown-code' | 'signature';

/**
 * **Is this the seller's signature on a code this device showed?** The
 * digest is recomputed from the code's own fields; the buyer's signature on
 * it must be this device's key's, the code one of the codes this device
 * showed (`offer.ts::myOffers`, the same digest), and the seller's signature
 * must verify over it. Whether the seller's key is the account's is the
 * ledger's to say: a key that is not authorises nothing, and the outcome
 * says so.
 */
export function takeSignedCode(
    raw: string,
    ctx: { chainId: string; myKeyHex: string; shown: readonly OpenOffer[] },
): { ok: true; signed: SignedOffer; digestHex: string; shown: OpenOffer } | { ok: false; problem: SignedCodeProblem } {
    const signed = parseSigned(raw);
    if (!signed) return { ok: false, problem: 'unreadable' };
    const o = signed.offer;
    if (o.chainId !== ctx.chainId) return { ok: false, problem: 'chain' };
    if (o.buyerKeyHex.toLowerCase() !== ctx.myKeyHex.toLowerCase()) return { ok: false, problem: 'not-mine' };
    const digest = txDigestLocal(o.chainId, offerTx(o), o.nonce, o.notAfterEpoch);
    const digestHex = toHex(digest);
    const shown = ctx.shown.find((s) => offerDigestHex(s) === digestHex);
    if (!shown) return { ok: false, problem: 'unknown-code' };
    if (!verifyDigest(o.signature, digest, hexToBytes(o.buyerKeyHex))) return { ok: false, problem: 'signature' };
    if (!verifyDigest(signed.sellerSignature, digest, hexToBytes(signed.sellerKeyHex))) return { ok: false, problem: 'signature' };
    return { ok: true, signed, digestHex, shown };
}

/** The buyer's own entry for a signed code it took, with how it expected it
 *  to be paid when it showed it (`OpenOffer.expected`). */
export function buyerWaiting(
    signed: SignedOffer,
    digestHex: string,
    raw: string,
    nowSecs = Math.floor(Date.now() / 1000),
    expected?: ExpectedSplit,
): WaitingPurchase {
    return {
        digestHex,
        role: 'buyer',
        counterparty: signed.offer.seller,
        amount: signed.offer.amount,
        maturityEpochs: signed.offer.maturityEpochs,
        notAfterEpoch: signed.offer.notAfterEpoch,
        createdSecs: nowSecs,
        envelope: signedEnvelope(signed),
        code: raw.trim(),
        ...(signed.offer.offline ? { offline: signed.offer.offline } : {}),
        ...(expected ? { expected } : {}),
    };
}

/**
 * **How far this device already signed under one buyer's pass**, as their
 * seller: the end of the highest stretch of the buyer's count, under the pass
 * of `passEpoch`, of the purchases waiting here. A stretch below it overlaps
 * one this device holds already, and only one of the two can be covered.
 * The purchase of digest `except` is left out: a code this device signed
 * already, read again, does not overlap itself.
 */
export function signedUnderPass(list: readonly WaitingPurchase[], buyer: number, passEpoch: number, except?: string): number {
    let top = 0;
    for (const w of list) {
        if (w.role !== 'seller' || !stillWaiting(w) || partyMember(w.counterparty) !== buyer || w.digestHex === except) continue;
        if (w.offline && w.offline.passEpoch === passEpoch && w.offline.hi > top) top = w.offline.hi;
    }
    return top;
}

// ------------------------------------ what a device can check offline ------

/**
 * The ledger's refusals a purchase can be checked for on the figures this
 * device last read (`crates/state/src/errors.rs`), and the only ones: each is
 * decided by the purchase's own fields, the network's terms, or a status as
 * last read. Everything else the ledger decides on the day it applies it.
 */
export const ET_CTR_BAD_AMOUNT = 'ET-CTR-004';
export const ET_CTR_MATURITY_TOO_SHORT = 'ET-CTR-005';
export const ET_CTR_SELF_DEAL = 'ET-CTR-007';
export const ET_CTR_MATURITY_TOO_LONG = 'ET-CTR-008';
export const ET_MEM_NOT_ACTIVE = 'ET-MEM-002';
export const ET_MEM_SUSPENDED_NO_ORIGINATION = 'ET-MEM-004';
export const ET_ARB_BAD_TERMS = 'ET-ARB-006';
/** A stretch no purchase can claim: backwards, longer than the purchase, or past `MAX_COUNT`. */
export const ET_CNT_BAD_STRETCH = 'ET-CNT-001';
/** An offline purchase the ledger cannot take (`count::screen`). */
export const ET_CNT_OFFLINE = 'ET-CNT-004';

/** `kernel::constants::MAX_HORIZON_EPOCHS`: the longest term the ledger books. */
export const MAX_HORIZON_EPOCHS = 10_000;
/** `kernel::constants::N_ARB`: the most arbiters one panel names. */
export const N_ARB = 16;

/** A purchase as checked offline: its fields, and the parties as accounts where known. */
export interface LocalSale {
    amount: number;
    maturityEpochs: number;
    arb: ArbTermsView | null;
    seller: number | null;
    buyer: number | null;
    /** The parties' status as last read, where this device read it. */
    sellerStatus?: MemberStatus;
    buyerStatus?: MemberStatus;
    /** The offline terms the buyer signs, and the last epoch it applies in:
     *  a purchase made with no node answering (`count::screen`). */
    offline?: OfflineTerms | null;
    notAfterEpoch?: number;
}

/**
 * **The refusal the ledger would make, of those a device can see offline**,
 * or null. Fails closed where the figure it would need is not on the device:
 * an amount at or below dust books only when it pays a debt down, which
 * needs the book; and a suspended seller may not extend credit of its own,
 * which needs the buyer's cover — so both are refused offline.
 *
 * **A purchase carrying offline terms** is screened as `count::screen`
 * screens it: a stretch that runs backwards, is longer than the purchase or
 * reaches past `MAX_COUNT` (`ET-CNT-001`); a panel, a window reaching past
 * `OFFLINE_WINDOW_EPOCHS` from the pass, a term outside
 * `[max(minimum, 1), MAX_HORIZON_EPOCHS]`, or a party with no account
 * (`ET-CNT-004`).
 */
export function localSaleRefusal(s: LocalSale, terms: { dust: number; minMaturity: number }): string | null {
    if (!Number.isFinite(s.amount) || !(s.amount > terms.dust)) return ET_CTR_BAD_AMOUNT;
    if (s.seller !== null && s.seller === s.buyer) return ET_CTR_SELF_DEAL;
    const o = s.offline;
    if (o) {
        if (o.lo > o.hi || o.hi - o.lo > toMinor(s.amount) || BigInt(o.hi) > MAX_COUNT) return ET_CNT_BAD_STRETCH;
        if (
            s.arb !== null ||
            s.seller === null ||
            s.buyer === null ||
            (s.notAfterEpoch !== undefined && s.notAfterEpoch > o.passEpoch + OFFLINE_WINDOW_EPOCHS) ||
            s.maturityEpochs < Math.max(terms.minMaturity, 1) ||
            s.maturityEpochs > MAX_HORIZON_EPOCHS
        ) {
            return ET_CNT_OFFLINE;
        }
    }
    if (s.sellerStatus === 'suspended') return ET_MEM_SUSPENDED_NO_ORIGINATION;
    if (s.sellerStatus === 'exited' || (s.buyerStatus !== undefined && s.buyerStatus !== 'active')) return ET_MEM_NOT_ACTIVE;
    const a = s.arb;
    if (
        a &&
        (a.quorum < 1 ||
            a.arbiters.length < a.quorum ||
            a.arbiters.length > N_ARB ||
            a.window_epochs < 1 ||
            a.window_epochs > MAX_HORIZON_EPOCHS ||
            !Number.isFinite(a.award_cap) ||
            a.award_cap < 0 ||
            a.arbiters.some((id) => id === s.seller || id === s.buyer))
    ) {
        return ET_ARB_BAD_TERMS;
    }
    if (s.maturityEpochs > 0 && s.maturityEpochs < terms.minMaturity) return ET_CTR_MATURITY_TOO_SHORT;
    if (s.maturityEpochs > MAX_HORIZON_EPOCHS) return ET_CTR_MATURITY_TOO_LONG;
    return null;
}

/** Why a seller's device will not sign a buyer's code while no node answers. */
export type HoldRefusal =
    /** This device signed this very purchase already and keeps it, whatever
     *  the ledger made of it since: signed again, it would be kept in place
     *  of the first, and how it was expected to be paid with it. */
    | { kind: 'held' }
    /** The buyer shows no pass this device stands on, and its key maps to no
     *  account the validators named to this device. */
    | { kind: 'unnamed' }
    /** Its window has closed, by the clock. */
    | { kind: 'expired' }
    /** The ledger would refuse it, on what this device last read. */
    | { kind: 'ledger'; code: string }
    /** The buyer's waiting purchases would pass the member's own ceiling. */
    | { kind: 'ceiling'; ceiling: number; total: number }
    /** The validators found the seller's own account empty and give it no
     *  pass: retired before the purchase reaches the ledger, it would be
     *  refused (`apply::retire_empty_rows`). */
    | { kind: 'retiring' };

/**
 * **Whether this device signs a buyer's code offline**: never a purchase it
 * signed already and keeps (the same digest: a pass shown with it is not
 * part of the purchase); then, in the order the member can do something
 * about it, a buyer the device cannot place, a code
 * whose window has closed by the clock (`offline.ts::estimatedEpoch`), a
 * refusal the ledger would make on the figures last read
 * (`localSaleRefusal`), and, where the member wrote one, their ceiling on what
 * one buyer's purchases waiting here come to, this one included once
 * (`policy.ts::AcceptancePolicy.offlineMax`). With none written, any amount
 * is signed: how much of it is expected to be covered is what the card shows
 * (`pass.ts`), and the ledger books it when it orders it. A buyer is placed by
 * the pass it shows, which validators signed, or by the accounts the
 * validators named to this device. Null: sign.
 */
export function holdRefusal(input: {
    /** The digest the buyer signed: the purchase's own id. */
    digestHex?: string;
    /** The account the buyer is: the one its pass names, where this device
     *  stands on it, or the one its key maps to in the record (`named.ts`);
     *  null where neither places it. */
    buyer: number | null;
    seller: number | null;
    amount: number;
    maturityEpochs: number;
    arb: ArbTermsView | null;
    notAfterEpoch: number;
    /** The ledger's epoch by the clock, or null with nothing read. */
    epochNow: number | null;
    terms: { dust: number; minMaturity: number };
    sellerStatus?: MemberStatus;
    buyerStatus?: MemberStatus;
    waiting: readonly WaitingPurchase[];
    /** The member's own ceiling on one buyer, or null for none. */
    ceiling: number | null;
    /** The offline terms the buyer signed, where the code carries any. */
    offline?: OfflineTerms | null;
    /** The seller's own pass was refused because its account waits to be
     *  retired (`pass.ts::PassRefusal` `empty`). */
    sellerRetiring?: boolean;
}): HoldRefusal | null {
    const digest = input.digestHex;
    if (digest !== undefined && input.waiting.some((w) => w.role === 'seller' && w.digestHex === digest)) return { kind: 'held' };
    if (input.buyer === null) return { kind: 'unnamed' };
    if (input.sellerRetiring === true) return { kind: 'retiring' };
    if (input.epochNow !== null && input.notAfterEpoch < input.epochNow) return { kind: 'expired' };
    const code = localSaleRefusal(
        {
            amount: input.amount,
            maturityEpochs: input.maturityEpochs,
            arb: input.arb,
            seller: input.seller,
            buyer: input.buyer,
            sellerStatus: input.sellerStatus,
            buyerStatus: input.buyerStatus,
            offline: input.offline ?? null,
            notAfterEpoch: input.notAfterEpoch,
        },
        input.terms,
    );
    if (code !== null) return { kind: 'ledger', code };
    if (input.ceiling === null) return null;
    const total = Math.round((waitingFrom(input.waiting, input.buyer, digest) + input.amount) * 100) / 100;
    if (total > input.ceiling) return { kind: 'ceiling', ceiling: input.ceiling, total };
    return null;
}
