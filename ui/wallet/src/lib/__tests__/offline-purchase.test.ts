/**
 * **A member's purchase while no node answers, end to end on two devices.**
 * The buyer signs a code against the epoch last read, with the stretch of its
 * count it claims and the epoch of its pass, and shows the pass beside it;
 * the seller signs it for a buyer the pass names, or the validators named to
 * that device, within the ceiling the seller wrote, if any, keeps the
 * envelope with how it expects it to be paid and shows it back signed; the
 * buyer takes the signed code back as the completion of its own; and
 * whichever device a node answers first sends it, the other reading the
 * ledger's decision instead of sending again, and says how the ledger books
 * it and, where less is covered than expected, why. A decision is never
 * lost: booked, it leaves the list with a word; refused, it stays marked
 * until dismissed; past its window, expired.
 *
 * The real ring, network declaration, digest, signatures and pass; the
 * node's three endpoints (`/tx`, `/tx/check`, `/tx/outcome`) are stand-ins.
 *
 * There is no ceiling on one buyer unless the seller wrote one: the cover is
 * the pass's to bound, and the rest is an IOU the card shows before signing.
 *
 * Mutations that bite: let `holdOffer` sign for a key neither a pass nor the
 * record names, or past the seller's own ceiling; refuse an amount with no
 * ceiling written; send from `holdOffer` while offline; expect cover below
 * the pass's top or twice for a stretch this device signed already; sign an
 * offline code naming a panel, a stretch longer than the amount, a window
 * past the pass's epoch and the ledger's longest, or no term; sign while the
 * seller's own account waits to be retired; take a signed code without
 * retiring the code it completes; send a purchase the ledger already
 * decided; drop a refused purchase; tell the member a replay of their own
 * purchase was refused; blame anybody for less cover; give up on a purchase
 * the seller's bond budget turned away; leave out of the sent line what
 * the ledger paid at once, or say it where nothing was; sign offline on a read too old to
 * leave a useful window, or with no read at all; sign a code this device
 * signed already again, with its pass or another, or count it against itself.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';
import { addMessages, init } from 'svelte-i18n';

import en from '../../locales/en.json';

const { submitTx, txOutcome, checkTx } = vi.hoisted(() => ({
    submitTx: vi.fn(async (..._a: unknown[]) => ({ queued: true, hash: null }) as { queued: boolean; hash: null; refused?: string }),
    txOutcome: vi.fn(async (..._a: unknown[]) => ({ status: 'unknown' }) as { status: string; code?: string }),
    checkTx: vi.fn(async (..._a: unknown[]): Promise<{ ok: boolean; booked?: { covered: number; uncovered: number } }> => {
        throw new Error('no dry run');
    }),
}));

vi.mock('../api', async () => {
    const actual = await vi.importActual<typeof import('../api')>('../api');
    return {
        ...actual,
        submitTx: (...a: unknown[]) => submitTx(...a),
        txOutcome: (...a: unknown[]) => txOutcome(...a),
        checkTx: (...a: unknown[]) => checkTx(...a),
    };
});

vi.mock('../node', async () => {
    const actual = await vi.importActual<typeof import('../node')>('../node');
    return { ...actual, refreshSoon: () => {} };
});

import { chooseActor, clearActor, keyring, rememberSecret } from '../actors';
import { asMember, partyMember, type ArbTermsView, type NetworkView, type Party } from '../api';
import { parseSigned, waitingPurchases, type WaitingPurchase } from '../cosigned';
import { bytesToHex, derivePublicKey, signDigest } from '../crypto';
import { filingOf } from '../filing';
import { buyerPlan, keepPass, keptPass, promisesOf, stretchFor, type Pass, type ShownPass } from '../pass';
import { knownSet } from '../vouch';
import { keyOf, shownBy } from './passFixture';
import { addressOfKey } from '../invite';
import { recordNamed } from '../named';
import { DEFAULT_POLICY, setPolicy } from '../policy';
import { customChainId, networkId, networkView, nodeUp } from '../node';
import { encodeOffer, myOffers, offerTx, parseOffer, rememberOffer, verifyOffer, type Offer, type OfflineTerms, type OpenOffer } from '../offer';
import { lastRead, rememberRead } from '../offline';
import { composeOffer, holdOffer, offlineReading, sendWaiting, takeSignedOffer } from '../submit';
import { NOT_AFTER_WINDOW_EPOCHS, toHex, txDigestLocal } from '../txdigest';
import { errorStore } from '../../common/errorStore';

addMessages('en', en as never);
init({ fallbackLocale: 'en', initialLocale: 'en' });

const CHAIN = 'edet-dev';
const SELLER = new Uint8Array(32).fill(3);
const BUYER = new Uint8Array(32).fill(5);
const STRANGER = new Uint8Array(32).fill(6);
const SELLER_ID = 1;
const BUYER_ID = 5;
const keyHexOf = (s: Uint8Array) => bytesToHex(Uint8Array.from(derivePublicKey(s)));
/** Today's ledger epoch, for a chain that never halted. */
const TODAY = Math.floor((Date.now() / 1000 - 600) / 86_400);

const view = (over: Partial<NetworkView> = {}): NetworkView =>
    ({
        chain_id: CHAIN,
        epoch: TODAY,
        epoch_secs: 86_400,
        epoch_offset_secs: 600,
        pauses: [],
        dust: 0.01,
        min_maturity_epochs: 7,
        v_base: 1000,
        ...over,
    }) as NetworkView;

const said = () => get(errorStore).map((e) => e.message).join('\n');
const nameOf = (p: Party) => `member ${partyMember(p)}`;
const holding = () => get(waitingPurchases);

function actAs(id: number, secret: Uint8Array): void {
    rememberSecret(id, secret);
    chooseActor(id);
}

function code(buyer: Uint8Array, amount = 40, over: Partial<Offer> = {}): Offer {
    const base: Offer = {
        chainId: CHAIN,
        seller: asMember(SELLER_ID),
        buyerKeyHex: keyHexOf(buyer),
        amount,
        maturityEpochs: 30,
        arb: null,
        nonce: Array.from({ length: 16 }, (_, i) => i + amount + (over.offline?.lo ?? 0) % 200),
        notAfterEpoch: TODAY + NOT_AFTER_WINDOW_EPOCHS,
        signature: [],
        ...over,
    };
    const { pass, ...signed } = base;
    const digest = txDigestLocal(CHAIN, offerTx(signed), signed.nonce, signed.notAfterEpoch);
    return { ...signed, signature: signDigest(digest, buyer), ...(pass ? { pass } : {}) };
}

// The validators, four of equal power, as this device last confirmed them.
const V = [21, 22, 23, 24].map((n) => new Uint8Array(32).fill(n));
const SET = V.map((s) => ({ key: keyOf(s), power: 1 }));
/** A pass the validators read yesterday, for `member` and the key `buyer`. */
const passFor = (member: number, buyer: Uint8Array, over: Partial<Pass> = {}): Pass => ({
    chainId: CHAIN,
    member,
    keys: [keyOf(buyer)],
    readEpoch: TODAY - 1,
    goodUntil: TODAY + 2,
    top: 0,
    ceiling: 10_000,
    ...over,
});
/** A code made under `pass`, claiming `[lo, hi)` of the count, its window ending with the pass's. */
function codeOnPass(buyer: Uint8Array, amount: number, pass: Pass, lo: number, hi: number, shown: ShownPass = shownBy(pass, V), over: Partial<Offer> = {}): Offer {
    const offline: OfflineTerms = { passEpoch: pass.readEpoch, lo, hi };
    return code(buyer, amount, { offline, pass: shown, notAfterEpoch: pass.readEpoch + 30, ...over });
}

function scanned(o: Offer) {
    const r = verifyOffer(o, { chainId: CHAIN, epoch: TODAY, me: { member: SELLER_ID, keyHex: keyHexOf(SELLER) } });
    if (!r.ok) throw new Error(r.problem);
    return r.verified;
}

const shownOf = (o: Offer): OpenOffer => ({
    payload: encodeOffer(o),
    seller: o.seller,
    amount: o.amount,
    maturityEpochs: o.maturityEpochs,
    notAfterEpoch: o.notAfterEpoch,
    createdSecs: 1,
});

let unsubscribe: (() => void)[] = [];

beforeEach(() => {
    for (const u of unsubscribe) u();
    unsubscribe = [waitingPurchases.subscribe(() => {}), myOffers.subscribe(() => {})];
    window.localStorage.clear();
    keyring.set({});
    clearActor();
    networkId.set('local');
    customChainId.set('');
    networkView.set(view());
    nodeUp.set(false);
    lastRead.set(null);
    errorStore.clearErrors();
    submitTx.mockClear();
    txOutcome.mockReset();
    txOutcome.mockResolvedValue({ status: 'unknown' });
    checkTx.mockReset();
    checkTx.mockRejectedValue(new Error('no dry run'));
    knownSet.set({ chain: CHAIN, fingerprint: 'f', set: SET, confirmedAt: Date.now(), anchor: null });
    actAs(SELLER_ID, SELLER);
    // The validators named the buyer to the seller's device while it was online.
    recordNamed(BUYER_ID, addressOfKey(CHAIN, keyHexOf(BUYER)));
});

describe('the seller, offline', () => {
    it('signs a named buyer’s code, keeps the envelope, sends nothing and shows it back signed', () => {
        const o = code(BUYER);
        const v = scanned(o);
        const w = holdOffer(v);
        expect(w).not.toBeNull();
        expect(submitTx).not.toHaveBeenCalled();
        expect(holding().map((x) => [x.role, x.counterparty, x.amount, x.digestHex])).toEqual([
            ['seller', asMember(BUYER_ID), 40, v.digestHex],
        ]);
        const back = parseSigned(w!.code)!;
        expect(back.offer).toEqual(o);
        expect(back.sellerKeyHex).toBe(keyHexOf(SELLER));
        expect(w!.envelope.signers).toEqual([derivePublicKey(SELLER), derivePublicKey(BUYER)]);
    });

    it('signs nothing for a key the validators never named to it', () => {
        expect(holdOffer(scanned(code(STRANGER)))).toBeNull();
        expect(holding()).toEqual([]);
        expect(said()).toContain('shows no pass this device can count on and is not an account the validators named to it');
    });

    it('signs any amount from a named buyer where the seller wrote no ceiling', () => {
        expect(holdOffer(scanned(code(BUYER, 40)))).not.toBeNull();
        expect(holdOffer(scanned(code(BUYER, 5_000)))).not.toBeNull();
        expect(holdOffer(scanned(code(BUYER, 250_000)))).not.toBeNull();
        expect(holding().map((w) => w.amount)).toEqual([250_000, 5_000, 40]);
        expect(said()).toBe('');
    });

    it('signs nothing past the ceiling the seller wrote, naming it and the total', () => {
        setPolicy({ ...DEFAULT_POLICY, offlineMax: 50 });
        expect(holdOffer(scanned(code(BUYER, 30)))).not.toBeNull();
        expect(holdOffer(scanned(code(BUYER, 25)))).toBeNull();
        expect(holding()).toHaveLength(1);
        expect(said()).toContain('at most 50.00 from one buyer, the figure you set under Limits in your acceptance rule');
        expect(said()).toContain('55.00');
        setPolicy({ ...DEFAULT_POLICY, offlineMax: 300 });
        expect(holdOffer(scanned(code(BUYER, 25)))).not.toBeNull();
    });
});

describe('the buyer, offline', () => {
    it('signs a code on the epoch last read', async () => {
        actAs(BUYER_ID, BUYER);
        const made = await composeOffer(
            { seller: asMember(SELLER_ID), amount: 40, maturityEpochs: 30, arb: null, sellerConfirmed: true },
            BUYER,
        );
        expect(made?.offer.notAfterEpoch).toBe(TODAY + NOT_AFTER_WINDOW_EPOCHS);
    });

    it('signs nothing on a read too old to leave a week, saying when it was read', async () => {
        actAs(BUYER_ID, BUYER);
        const old = view({ epoch: TODAY - NOT_AFTER_WINDOW_EPOCHS + 3 });
        rememberRead(old, CHAIN, Date.UTC(2026, 0, 2, 12));
        networkView.set(old);
        const made = await composeOffer(
            { seller: asMember(SELLER_ID), amount: 40, maturityEpochs: 30, arb: null, sellerConfirmed: true },
            BUYER,
        );
        expect(made).toBeNull();
        expect(said()).toContain('too little time left to reach it');
    });

    it('takes the seller’s signed code back as the completion of its own, and retires the code', () => {
        const o = code(BUYER);
        const signedCode = holdOffer(scanned(o))!.code;
        actAs(BUYER_ID, BUYER);
        rememberOffer(shownOf(o));
        expect(get(myOffers)).toHaveLength(1);
        expect(takeSignedOffer(signedCode, nameOf)).toBe(true);
        expect(get(myOffers)).toEqual([]);
        expect(holding().map((x) => [x.role, x.counterparty, x.amount])).toEqual([['buyer', asMember(SELLER_ID), 40]]);
        expect(submitTx).not.toHaveBeenCalled();
        expect(said()).toContain('Whichever of you reaches a node first sends it; until the ledger books it, it waits under Transactions');
    });

    it('refuses a signed code for a purchase it never showed', () => {
        const signedCode = holdOffer(scanned(code(BUYER)))!.code;
        actAs(BUYER_ID, BUYER);
        expect(takeSignedOffer(signedCode, nameOf)).toBe(false);
        expect(holding()).toEqual([]);
        expect(said()).toContain('completes none of the codes this device showed');
    });
});

describe('once a node answers', () => {
    const kept = (): WaitingPurchase => {
        const w = holdOffer(scanned(code(BUYER)))!;
        nodeUp.set(true);
        errorStore.clearErrors();
        return w;
    };

    it('sends what nobody sent, the very envelope kept', async () => {
        const w = kept();
        await sendWaiting(nameOf, Date.now(), true);
        expect(submitTx).toHaveBeenCalledOnce();
        expect(submitTx.mock.calls[0][1]).toEqual(w.envelope);
        expect(holding()).toHaveLength(1);
    });

    it('keeps one the node already holds on its way, and reads its outcome next', async () => {
        kept();
        submitTx.mockResolvedValueOnce({ queued: false, hash: null, refused: 'ET-ING-003' });
        await sendWaiting(nameOf, Date.now(), true);
        expect(holding()).toHaveLength(1);
        expect(said()).toBe('');
    });

    it('sends nothing the other party already booked, and says it is in the history', async () => {
        const w = kept();
        txOutcome.mockImplementation(async (_base, digest) => (digest === w.digestHex ? { status: 'ok' } : { status: 'unknown' }));
        await sendWaiting(nameOf, Date.now(), true);
        expect(submitTx).not.toHaveBeenCalled();
        expect(holding()).toEqual([]);
        expect(said()).toContain('is on the ledger');
    });

    it('keeps a refused purchase, marked, and says why', async () => {
        kept();
        txOutcome.mockResolvedValue({ status: 'rejected', code: 'ET-CTR-005' });
        await sendWaiting(nameOf, Date.now(), true);
        expect(holding().map((x) => x.refused)).toEqual(['ET-CTR-005']);
        expect(said()).toContain('The ledger refused');
    });

    it('reads a replay of the same envelope as decided before, with no alarm', async () => {
        kept();
        txOutcome.mockResolvedValue({ status: 'rejected', code: 'ET-TX-001' });
        await sendWaiting(nameOf, Date.now(), true);
        expect(holding().map((x) => x.refused)).toEqual(['ET-TX-001']);
        expect(said()).toBe('');
    });

    it('marks one the ledger’s window closed on expired, and keeps it', async () => {
        kept();
        networkView.set(view({ epoch: TODAY + NOT_AFTER_WINDOW_EPOCHS + 1 }));
        await sendWaiting(nameOf, Date.now(), true);
        expect(submitTx).not.toHaveBeenCalled();
        expect(holding().map((x) => x.expired)).toEqual([true]);
    });

    it('sends nothing while no node answers', async () => {
        holdOffer(scanned(code(BUYER)));
        await sendWaiting(nameOf, Date.now(), true);
        expect(submitTx).not.toHaveBeenCalled();
        expect(txOutcome).not.toHaveBeenCalled();
    });

    it('digests what it sends exactly as the buyer signed it', () => {
        const o = code(BUYER);
        const w = holdOffer(scanned(o))!;
        expect(w.digestHex).toBe(toHex(txDigestLocal(CHAIN, offerTx(o), o.nonce, o.notAfterEpoch)));
    });
});

describe('the buyer, offline, under its pass', () => {
    const PASS = passFor(BUYER_ID, BUYER);

    beforeEach(() => actAs(BUYER_ID, BUYER));

    it('signs the stretch and the pass’s epoch inside the code, shows the pass beside it, and keeps the stretch across a restart', async () => {
        const shown = shownBy(PASS, V);
        const terms = { passEpoch: PASS.readEpoch, lo: 0, hi: 3_000 };
        const expected = { covered: 30, iou: 10, passEpoch: PASS.readEpoch, coverUntil: PASS.readEpoch + 7 };
        const made = await composeOffer(
            { seller: asMember(SELLER_ID), amount: 40, maturityEpochs: 30, arb: null, sellerConfirmed: true, offline: { terms, pass: shown, expected, window: 7 } },
            BUYER,
        );
        expect(made?.offer.offline).toEqual(terms);
        expect(made?.offer.notAfterEpoch).toBe(Math.min(TODAY + NOT_AFTER_WINDOW_EPOCHS, PASS.readEpoch + 30));
        expect(made?.open.expected).toEqual(expected);
        const back = parseOffer(made!.open.payload)!;
        expect(back.pass).toEqual(shown);
        expect(offerTx(back)).toMatchObject({ Sale: { offline: { pass_epoch: PASS.readEpoch, stretch: { lo: 0, hi: 3_000 } } } });
        // Read back as a restarted wallet reads it: the next stretch starts past this one.
        const kept = promisesOf(filingOf(BUYER_ID));
        expect(kept.map((x) => [x.lo, x.hi])).toEqual([[0, 3_000]]);
        const plan = buyerPlan({ shown, pass: PASS, refusal: null, at: 1 }, kept, TODAY, TODAY, 7);
        expect(plan).toMatchObject({ position: 3_000, room: 7_000 });
        expect(stretchFor(plan.position, plan.position + plan.room, 4_000)).toEqual({ lo: 3_000, hi: 7_000 });
    });

    it('with no pass, signs an empty stretch where its count stands, and promises nothing', async () => {
        const plan = buyerPlan(null, [], TODAY, TODAY, 7);
        expect(plan).toMatchObject({ pass: null, room: 0, passEpoch: TODAY, noPass: 'unread' });
        const stretch = stretchFor(plan.position, plan.position, 4_000);
        const made = await composeOffer(
            {
                seller: asMember(SELLER_ID),
                amount: 40,
                maturityEpochs: 30,
                arb: null,
                sellerConfirmed: true,
                offline: { terms: { passEpoch: plan.passEpoch, ...stretch }, pass: null, expected: { covered: 0, iou: 40, passEpoch: null, coverUntil: null }, window: 7 },
            },
            BUYER,
        );
        expect(made?.offer.offline).toEqual({ passEpoch: TODAY, lo: 0, hi: 0 });
        expect(made?.offer.pass).toBeUndefined();
        expect(promisesOf(filingOf(BUYER_ID))).toEqual([]);
    });
});

describe('the seller, offline, on a pass', () => {
    const expectedOf = () => holding().map((w) => w.expected);

    it('signs a stranger’s code on a pass validators holding more than a third signed, as the account the pass names', () => {
        const pass = passFor(9, STRANGER);
        const v = scanned(codeOnPass(STRANGER, 40, pass, 0, 4_000, shownBy(pass, [V[0], V[1]])));
        const reading = offlineReading(v);
        expect(reading).toMatchObject({ buyer: 9, doubt: null, room: 4_000, refusal: null });
        expect(holdOffer(v)).not.toBeNull();
        expect(holding().map((w) => w.counterparty)).toEqual([asMember(9)]);
        expect(expectedOf()).toEqual([{ covered: 40, iou: 0, passEpoch: pass.readEpoch, coverUntil: pass.goodUntil }]);
    });

    it('signs no stranger on a pass that has ended', () => {
        const pass = passFor(9, STRANGER, { readEpoch: TODAY - 4, goodUntil: TODAY - 1 });
        const v = scanned(codeOnPass(STRANGER, 40, pass, 0, 4_000));
        expect(offlineReading(v)).toMatchObject({ buyer: null, doubt: 'ended', room: 0 });
        expect(holdOffer(v)).toBeNull();
    });

    it('signs no stranger whose pass a third of the voting power signed, or no more', () => {
        const pass = passFor(9, STRANGER);
        const v = scanned(codeOnPass(STRANGER, 40, pass, 0, 4_000, shownBy(pass, [V[0]])));
        expect(offlineReading(v)).toMatchObject({ buyer: null, doubt: 'too-few', room: 0 });
        expect(holdOffer(v)).toBeNull();
        expect(said()).toContain('shows no pass this device can count on');
    });

    it('expects covered only what lies past the pass’s top and past what it signed under that pass already', () => {
        const pass = passFor(BUYER_ID, BUYER, { top: 1_000 });
        // Claims [0, 3000): the first 1000 lies below the top, already claimed.
        expect(holdOffer(scanned(codeOnPass(BUYER, 40, pass, 0, 3_000)))).not.toBeNull();
        // Claims [2000, 5000): up to 3000 this device signed already.
        expect(holdOffer(scanned(codeOnPass(BUYER, 30, pass, 2_000, 5_000)))).not.toBeNull();
        // Newest first.
        expect(expectedOf().map((e) => [e?.covered, e?.iou])).toEqual([
            [20, 10],
            [20, 20],
        ]);
    });

    it('reads a code it signed already as itself, signs it no second time, and keeps what it expected', () => {
        setPolicy({ ...DEFAULT_POLICY, offlineMax: 50 });
        const pass = passFor(BUYER_ID, BUYER);
        const o = codeOnPass(BUYER, 30, pass, 0, 3_000);
        expect(holdOffer(scanned(o))).not.toBeNull();
        const kept = holding();
        expect(kept.map((w) => w.expected)).toEqual([{ covered: 30, iou: 0, passEpoch: pass.readEpoch, coverUntil: pass.goodUntil }]);
        // The same code again: its own stretch is not what it signed already,
        // nor its own amount beside itself under the ceiling.
        const again = scanned(o);
        expect(offlineReading(again)).toMatchObject({ buyer: BUYER_ID, room: 3_000, refusal: { kind: 'held' } });
        errorStore.clearErrors();
        expect(holdOffer(again)).toBeNull();
        expect(said()).toContain('You signed this purchase already: it waits on this device, under Transactions');
        // The same purchase with a pass too few validators signed beside it:
        // the pass is no part of the digest, so it is the purchase kept.
        const otherPass = scanned(codeOnPass(BUYER, 30, pass, 0, 3_000, shownBy(pass, [V[0]])));
        expect(otherPass.digestHex).toBe(again.digestHex);
        expect(offlineReading(otherPass)).toMatchObject({ doubt: 'too-few', refusal: { kind: 'held' } });
        expect(holdOffer(otherPass)).toBeNull();
        expect(holding()).toEqual(kept);
        // Another purchase of that buyer's counts the one kept, once.
        expect(offlineReading(scanned(codeOnPass(BUYER, 20, pass, 3_000, 5_000)))).toMatchObject({ room: 2_000, refusal: null });
        expect(offlineReading(scanned(codeOnPass(BUYER, 21, pass, 3_000, 5_100)))).toMatchObject({
            refusal: { kind: 'ceiling', ceiling: 50, total: 51 },
        });
    });

    it('expects none of it covered on a pass it cannot count on, and says why, for a buyer it can place', () => {
        const pass = passFor(BUYER_ID, BUYER, { goodUntil: TODAY - 1, readEpoch: TODAY - 3 });
        const v = scanned(codeOnPass(BUYER, 40, pass, 0, 4_000));
        expect(offlineReading(v)).toMatchObject({ buyer: BUYER_ID, doubt: 'ended', room: 0, coverUntil: null });
        expect(holdOffer(v)).not.toBeNull();
        expect(expectedOf()).toEqual([{ covered: 0, iou: 40, passEpoch: null, coverUntil: null }]);
    });

    it('refuses, with the ledger’s reason, an offline code the ledger would refuse', () => {
        const pass = passFor(BUYER_ID, BUYER);
        const arb: ArbTermsView = { arbiters: [4, 5], quorum: 2, window_epochs: 10, award_cap: 40 };
        const cases: [Offer, string][] = [
            [codeOnPass(BUYER, 40, pass, 0, 4_000, undefined, { arb }), 'ET-CNT-004'],
            [codeOnPass(BUYER, 40, pass, 0, 4_001), 'ET-CNT-001'],
            [codeOnPass(BUYER, 40, pass, 3_000, 2_000), 'ET-CNT-001'],
            [codeOnPass(BUYER, 40, pass, 0, 4_000, undefined, { notAfterEpoch: pass.readEpoch + 31 }), 'ET-CNT-004'],
            [codeOnPass(BUYER, 40, pass, 0, 4_000, undefined, { maturityEpochs: 0 }), 'ET-CNT-004'],
        ];
        for (const [o, want] of cases) {
            errorStore.clearErrors();
            expect(holdOffer(scanned(o)), want).toBeNull();
            expect(said(), want).toContain((en.errors as Record<string, string>)[want]);
        }
        expect(holding()).toEqual([]);
    });

    it('signs nothing offline while its own account waits to be retired', () => {
        keepPass(filingOf(SELLER_ID)!, { shown: null, pass: null, refusal: 'empty', at: 1 });
        expect(get(keptPass)?.refusal).toBe('empty');
        expect(holdOffer(scanned(codeOnPass(BUYER, 40, passFor(BUYER_ID, BUYER), 0, 4_000)))).toBeNull();
        expect(said()).toContain('The validators found your account holding nothing, and it waits to be retired');
    });

    it('signs with no pass of its own still good, and reads that its account went unchecked', () => {
        const code = () => scanned(codeOnPass(BUYER, 40, passFor(BUYER_ID, BUYER), 0, 4_000));
        expect(offlineReading(code())).toMatchObject({ refusal: null, sellerUnchecked: true });
        const own = passFor(SELLER_ID, SELLER);
        keepPass(filingOf(SELLER_ID)!, { shown: { bytes: '00', signers: [] }, pass: own, refusal: null, at: 1 });
        expect(offlineReading(code())).toMatchObject({ refusal: null, sellerUnchecked: false });
        const ended = passFor(SELLER_ID, SELLER, { readEpoch: TODAY - 4, goodUntil: TODAY - 1 });
        keepPass(filingOf(SELLER_ID)!, { shown: { bytes: '00', signers: [] }, pass: ended, refusal: null, at: 2 });
        expect(offlineReading(code())).toMatchObject({ refusal: null, sellerUnchecked: true });
        expect(holdOffer(code())).not.toBeNull();
    });
});

describe('sending a purchase made under a pass', () => {
    const PASS = passFor(BUYER_ID, BUYER);
    const kept = (): WaitingPurchase => {
        const w = holdOffer(scanned(codeOnPass(BUYER, 40, PASS, 0, 3_000)))!;
        nodeUp.set(true);
        errorStore.clearErrors();
        return w;
    };

    it('says how the ledger books it, and that purchases that reached it first drew on the same cover', async () => {
        kept();
        checkTx.mockResolvedValue({ ok: true, booked: { covered: 10, uncovered: 30 } });
        await sendWaiting(nameOf, Date.now(), true);
        expect(submitTx).toHaveBeenCalledOnce();
        expect(holding()[0].sentSplit).toEqual({ covered: 10, iou: 30 });
        expect(said()).toContain('which books 10.00 of it covered by the community and 30.00 as an IOU you hold, as it reads it now');
        expect(said()).toContain('When it was signed, 30.00 was expected to be covered. Purchases that reached the ledger before it drew on the same cover first');
    });

    it('says the cover window had passed when it reaches the ledger after it', async () => {
        kept();
        // The cover window is not known here, so the cover is dated by the pass's own end.
        networkView.set(view({ epoch: PASS.goodUntil + 1 }));
        checkTx.mockResolvedValue({ ok: true, booked: { covered: 0, uncovered: 40 } });
        await sendWaiting(nameOf, Date.now(), true);
        expect(said()).toContain('when the cover window of the pass it was signed under ended');
        expect(said()).not.toContain('drew on the same cover first');
    });

    it('says nothing more where the ledger books what was expected', async () => {
        kept();
        checkTx.mockResolvedValue({ ok: true, booked: { covered: 30, uncovered: 10 } });
        await sendWaiting(nameOf, Date.now(), true);
        expect(said()).not.toContain('When it was signed');
        expect(said()).not.toContain('paid at once');
    });

    it('says what the ledger pays at once, from what the seller owes the buyer and the buyer’s negative debt', async () => {
        kept();
        // 40 bought: 10 covered, 4 as an IOU, so 26 paid at once.
        checkTx.mockResolvedValue({ ok: true, booked: { covered: 10, uncovered: 4 } });
        await sendWaiting(nameOf, Date.now(), true);
        expect(said()).toContain('which books 10.00 of it covered by the community and 4.00 as an IOU you hold, as it reads it now');
        expect(said()).toContain(`The other 26.00 is paid at once, by what you owe member ${BUYER_ID} first and then by member ${BUYER_ID}'s negative debt.`);
    });

    it('sends again what the seller’s bond budget turned away, saying so once', async () => {
        kept();
        submitTx.mockResolvedValue({ queued: false, hash: null, refused: 'ET-BND-005' });
        await sendWaiting(nameOf, Date.now(), true);
        await sendWaiting(nameOf, Date.now() + 61_000, true);
        expect(submitTx).toHaveBeenCalledTimes(2);
        expect(holding().map((w) => [w.later, w.refused])).toEqual([['ET-BND-005', undefined]]);
        expect(said().match(/The ledger cannot take the purchase of 40\.00/g)).toHaveLength(1);
        submitTx.mockResolvedValue({ queued: true, hash: null });
    });
});

