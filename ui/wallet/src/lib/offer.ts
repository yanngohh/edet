/**
 * A purchase that travels by hand.
 *
 * A row is seated by the first bonded trade that names its key, and that
 * trade needs the newcomer's signature like any other. But a key cannot OPEN
 * an entry in the node's pending pool (`serve/driver.rs::pending_sign`,
 * `PendingPool::awaits`): keys are free, so the pool's occupancy is paid by a
 * member, and a signer with no account may only co-sign an entry a member
 * already opened naming that exact key. A newcomer who wants to buy first has
 * nowhere on the node to put their half. Nor has a member whose wallet reads
 * no node at all (`offline.ts`): it buys the same way, naming itself by its
 * key, which the ledger resolves to its account.
 *
 * So it does not go through the node. The wallet signs the purchase here and
 * hands the seller a CODE — a QR, or the same text pasted into a chat — that
 * carries the trade, the envelope fields and the buyer's signature. The
 * seller's wallet rebuilds the envelope, recomputes the digest itself (never
 * trusting the code's word for it), checks the signature, shows the trade for
 * review, co-signs and submits both signatures to `/tx` in one envelope — or,
 * reading no node, keeps that envelope and shows it back as a signed code
 * (`cosigned.ts`) until one of the two reaches a node. On the ledger it is the
 * trade the pool would have assembled; only the transport differs, and the
 * seller sees an ordinary purchase request.
 *
 * What a code cannot do: it names ONE seller, so nobody else can complete it;
 * it expires with `not_after_epoch`, which reaches no further than the
 * ledger's longest window (`NOT_AFTER_WINDOW_EPOCHS`); and the buyer's
 * signature covers exactly the fields it carries, so a code altered in transit
 * fails verification rather than booking something else.
 *
 * **A member's code made with no node answering** carries the offline terms
 * the ledger reads (`OfflineTerms`: the epoch of the buyer's pass and the
 * stretch of its count the purchase claims, `pass.ts`), inside what the buyer
 * signs, and beside them the pass itself with the validators' signatures,
 * which the buyer does not sign and the seller checks on its own
 * (`pass.ts::judgePass`). The signed code the seller shows back leaves the
 * pass out: the buyer holds it.
 */

import { writable } from 'svelte/store';

import { formatNumber } from '../common/functions';
import type { ArbTermsView, Party, SignedTx, Tx } from './api';
import { asKey, asMember, partyKeyHex, partyMember } from './api';
import { bytesToHex, hexToBytes, verifyDigest } from './crypto';
import { actingKeyFiling, filedUnder, fileUnder, keyFilingNow, type KeyFiling } from './filing';
import type { ShownPass } from './pass';
import { toHex, txDigestLocal, windowTooLong } from './txdigest';

/**
 * **What a purchase made with no node answering adds**, as the buyer signs it
 * (`OfflineTerms`): the epoch of the pass it was made under, then the
 * stretch `(lo, hi]` of the buyer's count it claims, minor units.
 */
export interface OfflineTerms {
    passEpoch: number;
    lo: number;
    hi: number;
}

/** A signed purchase, as the code carries it. */
export interface Offer {
    chainId: string;
    /** The seller: a member by id, or by one of their keys when the buyer
     *  could not look the id up. The node resolves a key to its holder. */
    seller: Party;
    buyerKeyHex: string;
    amount: number;
    maturityEpochs: number;
    /** The arbitration panel the buyer named, or `null`. */
    arb: ArbTermsView | null;
    nonce: number[];
    notAfterEpoch: number;
    /** The buyer's Ed25519 signature over the envelope digest. */
    signature: number[];
    /** The offline terms the buyer signed, or absent for a code made while a
     *  node answered: an ordinary purchase. */
    offline?: OfflineTerms | null;
    /** The buyer's pass, shown beside the code and signed by validators, not
     *  by the buyer (`pass.ts`); absent where the buyer held none. */
    pass?: ShownPass | null;
}

const SCHEME = /^edet:\/\/buy\?(.*)$/i;
const HEX = (n: number) => new RegExp(`^[0-9a-f]{${n}}$`);

function b64url(s: string): string {
    return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}
function unb64url(s: string): string | null {
    try {
        const padded = s.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - (s.length % 4)) % 4);
        return atob(padded);
    } catch {
        return null;
    }
}
const bytesB64url = (b: Uint8Array) => b64url(String.fromCharCode(...b));
function unb64urlBytes(s: string): Uint8Array | null {
    if (!/^[A-Za-z0-9_-]*$/.test(s)) return null;
    const raw = unb64url(s);
    return raw === null ? null : Uint8Array.from(raw, (c) => c.charCodeAt(0));
}

/** One validator's signature on a shown pass, as the code carries it: its key, then the signature. */
const SIGNER_BYTES = 32 + 64;

/** The pass as the code carries it: its bytes (`p`), and the signers end to end (`w`). */
function encodePass(pass: ShownPass, q: URLSearchParams): void {
    q.set('p', bytesB64url(hexToBytes(pass.bytes)));
    q.set('w', bytesB64url(Uint8Array.from(pass.signers.flatMap((s) => [...hexToBytes(s.key), ...hexToBytes(s.sig)]))));
}

/** The pass a code carries, null where it carries none, undefined where what it carries is malformed. */
function parsePassParams(q: URLSearchParams): ShownPass | null | undefined {
    const p = q.get('p');
    const w = q.get('w');
    if (p === null && w === null) return null;
    if (p === null || w === null) return undefined;
    const bytes = unb64urlBytes(p);
    const signers = unb64urlBytes(w);
    if (bytes === null || signers === null || bytes.length === 0 || signers.length === 0 || signers.length % SIGNER_BYTES !== 0) {
        return undefined;
    }
    const list: { key: string; sig: string }[] = [];
    for (let at = 0; at < signers.length; at += SIGNER_BYTES) {
        list.push({ key: bytesToHex(signers.subarray(at, at + 32)), sig: bytesToHex(signers.subarray(at + 32, at + SIGNER_BYTES)) });
    }
    return { bytes: bytesToHex(bytes), signers: list };
}

/** The offline terms a code carries (`o=<pass epoch>.<lo>.<hi>`), null where
 *  it carries none, undefined where they are malformed or past what this
 *  device signs exactly. */
function parseTerms(raw: string | null): OfflineTerms | null | undefined {
    if (raw === null) return null;
    const m = raw.match(/^(\d{1,16})\.(\d{1,19})\.(\d{1,19})$/);
    if (!m) return undefined;
    const [passEpoch, lo, hi] = [m[1], m[2], m[3]].map(Number);
    return [passEpoch, lo, hi].every(Number.isSafeInteger) ? { passEpoch, lo, hi } : undefined;
}

/** The transaction a code stands for, rebuilt field by field: the offline
 *  terms where the buyer signed some, and none otherwise. */
export function offerTx(o: Offer): Tx {
    const buyer = asKey(Array.from(hexToBytes(o.buyerKeyHex)));
    const sale = { seller: o.seller, buyer, amount: o.amount, maturity_epochs: o.maturityEpochs, arb: o.arb };
    return o.offline
        ? { Sale: { ...sale, offline: { pass_epoch: o.offline.passEpoch, stretch: { lo: o.offline.lo, hi: o.offline.hi } } } }
        : { Sale: sale };
}

/**
 * The code's format. A code is a signature over one encoding of one
 * transaction, so a code in another format is not one this device can check:
 * it is refused as unreadable rather than verified against the wrong bytes.
 */
const FORMAT = '3';

/** `edet://buy?…`: the text behind the QR, and what a chat message carries. */
export function encodeOffer(o: Offer): string {
    const q = new URLSearchParams();
    q.set('v', FORMAT);
    q.set('c', o.chainId);
    const id = partyMember(o.seller);
    q.set('s', id !== null ? `m${id}` : `k${partyKeyHex(o.seller)}`);
    // The shortest decimal that round-trips the double: `Number()` of it is
    // the same amount the buyer signed, so the seller's rebuilt envelope
    // digests to the same bytes.
    q.set('a', String(o.amount));
    q.set('m', String(o.maturityEpochs));
    if (o.arb) q.set('arb', b64url(JSON.stringify(o.arb)));
    q.set('n', toHex(Uint8Array.from(o.nonce)));
    q.set('e', String(o.notAfterEpoch));
    q.set('k', o.buyerKeyHex.toLowerCase());
    q.set('g', toHex(Uint8Array.from(o.signature)));
    if (o.offline) q.set('o', `${o.offline.passEpoch}.${o.offline.lo}.${o.offline.hi}`);
    if (o.pass) encodePass(o.pass, q);
    return `edet://buy?${q.toString()}`;
}

function parseArb(raw: string | null): ArbTermsView | null | undefined {
    if (raw === null) return null;
    const json = unb64url(raw);
    if (json === null) return undefined;
    try {
        const a = JSON.parse(json) as Partial<ArbTermsView>;
        if (
            !Array.isArray(a.arbiters) ||
            !a.arbiters.every((x) => Number.isInteger(x) && x >= 0) ||
            !Number.isInteger(a.quorum) ||
            !Number.isInteger(a.window_epochs) ||
            typeof a.award_cap !== 'number' ||
            !Number.isFinite(a.award_cap)
        ) {
            return undefined;
        }
        return { arbiters: a.arbiters, quorum: a.quorum!, window_epochs: a.window_epochs!, award_cap: a.award_cap };
    } catch {
        return undefined;
    }
}

/**
 * Parse whatever was scanned or pasted. `null` when it is not a buyer's code
 * at all, or when any field is malformed — a code that half-parses is worth
 * nothing, since the signature is over all of it.
 */
export function parseOffer(raw: string): Offer | null {
    const m = raw.trim().match(SCHEME);
    if (!m) return null;
    const q = new URLSearchParams(m[1]);
    if (q.get('v') !== FORMAT) return null;
    const chainId = q.get('c');
    const s = q.get('s') ?? '';
    const a = q.get('a') ?? '';
    const mat = q.get('m') ?? '';
    const n = (q.get('n') ?? '').toLowerCase();
    const e = q.get('e') ?? '';
    const k = (q.get('k') ?? '').toLowerCase();
    const g = (q.get('g') ?? '').toLowerCase();
    if (chainId === null || chainId === '') return null;
    let seller: Party;
    if (/^m\d{1,18}$/.test(s)) seller = asMember(Number(s.slice(1)));
    else if (/^k[0-9a-f]{64}$/i.test(s)) seller = asKey(Array.from(hexToBytes(s.slice(1).toLowerCase())));
    else return null;
    const amount = Number(a);
    if (!/^[0-9.eE+-]+$/.test(a) || !Number.isFinite(amount) || !(amount > 0)) return null;
    if (!/^\d{1,9}$/.test(mat)) return null;
    if (!HEX(32).test(n) || !/^\d{1,12}$/.test(e) || !HEX(64).test(k) || !HEX(128).test(g)) return null;
    const arb = parseArb(q.get('arb'));
    if (arb === undefined) return null;
    const offline = parseTerms(q.get('o'));
    const pass = parsePassParams(q);
    if (offline === undefined || pass === undefined) return null;
    return {
        chainId,
        seller,
        buyerKeyHex: k,
        amount,
        maturityEpochs: Number(mat),
        arb,
        nonce: Array.from(hexToBytes(n)),
        notAfterEpoch: Number(e),
        signature: Array.from(hexToBytes(g)),
        ...(offline ? { offline } : {}),
        ...(pass ? { pass } : {}),
    };
}

/** Why a code was refused, in the order the checks run. */
export type OfferProblem = 'chain' | 'signature' | 'not-for-me' | 'expired' | 'too-long';

/** A code this device checked and may sign. */
export interface VerifiedOffer {
    offer: Offer;
    tx: Tx;
    /** Computed here, over the rebuilt envelope. */
    digestHex: string;
    buyer: Party;
    /** The party this device signs as, exactly as the code names it. */
    me: Party;
}

/** What the checker knows about this device. */
export interface OfferContext {
    /** The chain this device signs for: the network's declaration, checked
     *  against the node, never the code's own claim. */
    chainId: string;
    /** The ledger's epoch as last read; unknown before the first read, which
     *  judges neither end of the window. */
    epoch: number | undefined;
    /** This device's member id, if seated, and its signing key; and, where
     *  the ledger serves them, every key that names this member (`keys` and
     *  `retired_keys`): after a rotation a buyer names the seller by the key
     *  the account was seated with, which the pay code carries (`o=`). */
    me: { member: number | null; keyHex: string; keys?: readonly string[] };
}

/**
 * **Does this code say what it will sign?** The digest is recomputed from
 * the rebuilt envelope and the buyer's signature checked against it, so the
 * trade shown for review is the trade the buyer consented to and nothing
 * else. The seller named must be this device, and the window still open and
 * no longer than the ledger admits: `not_after_epoch` is in epochs, as the
 * ledger's own clock counts them, and one further ahead than
 * `NOT_AFTER_WINDOW_EPOCHS` past the epoch is refused by every ledger
 * (`ET-TX-003`), so a code reaching past it is one no seller can complete.
 */
export function verifyOffer(o: Offer, ctx: OfferContext): { ok: true; verified: VerifiedOffer } | { ok: false; problem: OfferProblem } {
    if (o.chainId !== ctx.chainId) return { ok: false, problem: 'chain' };
    const tx = offerTx(o);
    const digest = txDigestLocal(ctx.chainId, tx, o.nonce, o.notAfterEpoch);
    if (!verifyDigest(o.signature, digest, hexToBytes(o.buyerKeyHex))) return { ok: false, problem: 'signature' };
    const sellerId = partyMember(o.seller);
    const sellerKey = partyKeyHex(o.seller)?.toLowerCase() ?? null;
    const ownKey = sellerKey !== null && sellerKey === ctx.me.keyHex.toLowerCase();
    // **A key that names this member and is not the one it signs with**: the
    // key the account was seated with, which a buyer names it by after a
    // rotation. The ledger resolves it to the account, which signs with the
    // key it holds now, so this device signs as the member.
    const namesMe =
        !ownKey && sellerKey !== null && ctx.me.member !== null && (ctx.me.keys ?? []).some((k) => k.toLowerCase() === sellerKey);
    const forMe = sellerId !== null ? ctx.me.member !== null && sellerId === ctx.me.member : ownKey || namesMe;
    if (!forMe) return { ok: false, problem: 'not-for-me' };
    if (ctx.epoch !== undefined && o.notAfterEpoch < ctx.epoch) return { ok: false, problem: 'expired' };
    if (windowTooLong(o.notAfterEpoch, ctx.epoch)) return { ok: false, problem: 'too-long' };
    return {
        ok: true,
        verified: {
            offer: o,
            tx,
            digestHex: toHex(digest),
            buyer: asKey(Array.from(hexToBytes(o.buyerKeyHex))),
            me: namesMe && ctx.me.member !== null ? asMember(ctx.me.member) : o.seller,
        },
    };
}

/**
 * The envelope the seller submits: both signatures over the one digest, in
 * the order the transition names its parties — the seller, then the buyer,
 * as a `tx.sale` plan signs.
 */
export function offerEnvelope(v: VerifiedOffer, myKey: number[], mySignature: number[]): SignedTx {
    const buyerKey = Array.from(hexToBytes(v.offer.buyerKeyHex));
    return {
        tx: v.tx as unknown as Record<string, unknown>,
        nonce: v.offer.nonce,
        not_after_epoch: v.offer.notAfterEpoch,
        signers: [myKey, buyerKey],
        signatures: [mySignature, v.offer.signature],
    };
}

/**
 * **How a purchase made with no node answering is expected to be paid**, as
 * the device that signed it worked it out, in major units: covered by the
 * community and as an IOU, beside the epoch of the pass it rests on (null:
 * no pass) and the last epoch it is covered in (`pass.ts::coverUntilOf`).
 */
export interface ExpectedSplit {
    covered: number;
    iou: number;
    passEpoch: number | null;
    coverUntil: number | null;
}

/**
 * **An `ExpectedSplit`, in one line**, told from the side that signed it: the
 * buyer's figures and the day it must reach the ledger by for them to hold, or
 * the seller's "up to"; none covered where it rests on no pass or the pass left
 * no room. One wording for every screen that lists such a purchase: the codes
 * a buyer has shown (`OpenOffers.svelte`) and the purchases waiting for the
 * ledger (`WaitingForLedger.svelte`).
 */
export function expectedPhrase(
    e: ExpectedSplit,
    role: 'buyer' | 'seller',
    name: string,
    t: (key: string, opts?: { values?: Record<string, any>; default?: string }) => string,
    dateOf: (epoch: number) => string,
): string {
    const covered = formatNumber(e.covered);
    const iou = formatNumber(e.iou);
    if (e.coverUntil === null || e.passEpoch === null) {
        return t('cosigned.expectedNone', {
            default: 'Expected: none of it covered by the community, since it was signed with no pass to count on.',
        });
    }
    const date = dateOf(e.coverUntil);
    if (role === 'buyer') {
        // A buyer whose pass left no room for it is told so, and not
        // "0.00 covered".
        if (e.covered <= 0) {
            return t('cosigned.expectedBuyNone', {
                values: { iou },
                default: `Expected: none of it covered by the community, since your pass leaves no room for it; ${iou} as an IOU.`,
            });
        }
        return t('cosigned.expectedBuy', {
            values: { covered, iou, date },
            default: `Expected: ${covered} covered by the community and ${iou} as an IOU, if it reaches the ledger by ${date}.`,
        });
    }
    // A seller that expected nothing of it covered — the pass left none to
    // claim — is told so, and not "up to 0.00".
    return e.covered > 0
        ? t('cosigned.expectedSell', {
              values: { covered, name, date },
              default: `Expected: up to ${covered} covered by the community, the rest from ${name}'s negative debt or as an IOU you hold, if it reaches the ledger by ${date}.`,
          })
        : t('cosigned.expectedSellNone', {
              values: { name },
              default: `Expected: none of it covered by the community; all of it from ${name}'s negative debt or as an IOU you hold.`,
          });
}

// ------------------------------------------------------------- stores ------

/** A code this device produced and may need to show again. */
export interface OpenOffer {
    payload: string;
    seller: Party;
    amount: number;
    maturityEpochs: number;
    notAfterEpoch: number;
    createdSecs: number;
    /** Made with no node answering: how it was expected to be paid when it
     *  was signed (`pass.ts`), what it rests on, kept for the screens. */
    expected?: ExpectedSplit;
    /** True when the pool took it on the seller's invitation, so their app
     *  already shows it and the code is only a fallback. */
    sent?: boolean;
}

const OFFERS_KEY = 'edet.offers';

function loadOffers(filing: KeyFiling | null): OpenOffer[] {
    const list = filedUnder(OFFERS_KEY, filing);
    // A stored code this device cannot read back is one no seller can
    // complete either, so it is not shown as waiting.
    return Array.isArray(list) ? list.filter((o) => typeof o?.payload === 'string' && parseOffer(o.payload) !== null) : [];
}

/**
 * Codes this device signed that a seller may still complete. Kept on the
 * device because the node never sees them: a member who has not scanned yet
 * needs the code shown again, and a code the holder loses is a purchase that
 * silently never happens.
 *
 * **The acting key's codes, and no other's**: filed under the key that signed
 * them and the chain this device declares (`filing.ts::keyFilingNow`), so an
 * identity on the device is shown the codes it signed, and keeps them once
 * the ledger seats it under a number. A list stored in any other shape is
 * shown to nobody.
 */
export const myOffers = writable<OpenOffer[]>([], (set) => actingKeyFiling().subscribe((filing) => set(loadOffers(filing))));

/** Change the acting key's codes, and write them back under it; with no key
 *  to file them under, nothing is kept. */
function changeOffers(change: (list: OpenOffer[]) => OpenOffer[]): void {
    const filing = keyFilingNow();
    if (filing === null) return;
    const list = loadOffers(filing);
    const next = change(list);
    if (next === list) return;
    fileUnder(OFFERS_KEY, filing, next);
    myOffers.set(next);
}

export function rememberOffer(o: OpenOffer): void {
    changeOffers((list) => [o, ...list.filter((x) => x.payload !== o.payload)]);
}

/** Forgetting is local: a seller who already holds the code can still complete it. */
export function forgetOffer(payload: string): void {
    changeOffers((list) => list.filter((x) => x.payload !== payload));
}

/**
 * **The digest a code's trade commits under**, recomputed from the code
 * itself: the one the buyer signed, which the node also keys the trade's
 * outcome on (`/tx/outcome/:hash`, `SignedTx::id`). Null for a code this
 * device cannot read back.
 */
export function offerDigestHex(o: OpenOffer): string | null {
    const parsed = parseOffer(o.payload);
    if (!parsed) return null;
    return toHex(txDigestLocal(parsed.chainId, offerTx(parsed), parsed.nonce, parsed.notAfterEpoch));
}

/** What a node says became of a code's trade. */
export type OfferOutcome = { status: 'ok' } | { status: 'rejected'; code?: string } | { status: 'pending' | 'unknown' };

/**
 * **The codes the ledger has decided**, read off what the nodes answer for
 * each code's digest: `ok` once the seller's signature completed it and the
 * trade committed, `rejected` when it committed and the ledger refused it.
 * A code still waiting, or one no node remembers, stays: the outcome window
 * is bounded and in memory, so a node restarted since says `unknown`, and
 * the list asks every node it reads from before it gives up.
 */
export function settledOffers(
    list: OpenOffer[],
    outcomeOf: (digestHex: string) => OfferOutcome | undefined,
): { offer: OpenOffer; outcome: OfferOutcome }[] {
    const out: { offer: OpenOffer; outcome: OfferOutcome }[] = [];
    for (const offer of list) {
        const digest = offerDigestHex(offer);
        if (!digest) continue;
        const outcome = outcomeOf(digest);
        if (outcome && (outcome.status === 'ok' || outcome.status === 'rejected')) out.push({ offer, outcome });
    }
    return out;
}

/** Drop the codes whose window has closed; nothing can complete them now.
 *  Only the buyer's unsigned code: a purchase both parties signed is kept
 *  past its window until dismissed (`cosigned.ts`). */
export function pruneOffers(epoch: number): void {
    changeOffers((list) => (list.some((o) => o.notAfterEpoch < epoch) ? list.filter((o) => o.notAfterEpoch >= epoch) : list));
}

/** Codes scanned on this device and not yet signed or discarded. Session only. */
export const scannedOffers = writable<VerifiedOffer[]>([]);

export function addScannedOffer(v: VerifiedOffer): void {
    scannedOffers.update((list) => (list.some((x) => x.digestHex === v.digestHex) ? list : [...list, v]));
}

export function dropScannedOffer(digestHex: string): void {
    scannedOffers.update((list) => list.filter((x) => x.digestHex !== digestHex));
}
