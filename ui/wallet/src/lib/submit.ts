/**
 * One shared write path, production-shaped:
 *
 *   - dry-run check against the claimed on-ledger keys of every required
 *     signer (so protocol rejections surface before anything moves);
 *   - if this device holds enough of the required secrets (usually: the
 *     action is unilateral and I am the signer) → sign and submit;
 *   - otherwise → sign my part and park it in the node's pending pool;
 *     the counterparties see it in their own app and co-sign there.
 *
 * No device ever signs for a party whose secret it does not hold.
 */

import { get } from 'svelte/store';
import { _ } from 'svelte-i18n';
import { sha256 } from '@noble/hashes/sha2';

import * as api from './api';
import { oppositeOf } from './counterparty';
import { currentActorId, heldSecret, heldSecretOfParty, holdsParty, holdsSecret, secretOfParty } from './actors';
import { formatDate, formatNumber } from '../common/functions';
import {
    activeBase,
    contractsList,
    customChainId,
    distrustedNodes,
    memberKeyOf,
    membersList,
    myMember,
    networkId,
    networkNodes,
    networkView,
    paramsView,
    pendingHome,
    refreshSoon,
} from './node';
import { epochDate } from './epoch';
import { declaredChainId } from './networks';
import { bytesToHex, derivePublicKey, hexToBytes, randomNonce, signDigest } from './crypto';
import { NOT_AFTER_WINDOW_EPOCHS, toHex, txDigestLocal, windowTooLong } from './txdigest';
import {
    dropScannedOffer,
    encodeOffer,
    forgetOffer,
    myOffers,
    offerDigestHex,
    offerEnvelope,
    offerTx,
    settledOffers,
    type ExpectedSplit,
    type Offer,
    type OfferOutcome,
    type OfflineTerms,
    type OpenOffer,
    type VerifiedOffer,
} from './offer';
import { inviteWire, type Invite } from './invite';
import {
    buyerWaiting,
    dropWaiting,
    encodeSigned,
    holdRefusal,
    keepWaiting,
    markWaiting,
    paidAtOnce,
    signedUnderPass,
    takeSignedCode,
    waitingPurchases,
    type HoldRefusal,
    type WaitingPurchase,
} from './cosigned';
import { filingNow, keyFilingNow } from './filing';
import {
    claimable,
    coverUntilOf,
    coverWindowOf,
    keepPromise,
    keptPass,
    OFFLINE_WINDOW_EPOCHS,
    standOnPass,
    usablePass,
    type Pass,
    type PassDoubt,
    type ShownPass,
} from './pass';
import { owedTo, totalOwed, MINOR } from './repay';
import { paymentLine } from './trade';
import { usableSet } from './vouch';
import { namedByKey } from './named';
import { estimatedEpoch, lastRead, lastReadOf, offline, offlineWindow, OFFLINE_MIN_WINDOW_EPOCHS } from './offline';
import { acceptancePolicy } from './policy';
import { keyProof } from './viewer';
import { errorStore } from '../common/errorStore';
import { custodyDowngrade, custodyDowngradeAcknowledged, lockState } from '../common/vault';

/**
 * The epoch a fresh envelope's `not_after_epoch` is computed from — the
 * LEDGER's own logical clock as last read (`lib/node.ts`'s polled
 * `networkView.epoch`, else the read this device kept, `offline.ts::lastRead`),
 * never a value invented client-side: with no read of the declared chain at
 * all, it refuses (`unread`) rather than guess an absolute epoch. The window
 * is the widest legal margin (`NOT_AFTER_WINDOW_EPOCHS`), on purpose: a
 * purchase or a rotation signed here may sit in the pending pool a while
 * awaiting counterparties, or travel by hand while no node answers, and the
 * window cannot be widened after the fact (it is baked into the digest every
 * signer already signed) — see `PendingEntryView`'s doc comment in
 * `lib/api/views.ts`.
 *
 * **Offline the last read may be old**, and the window counts from it: a
 * read so old that fewer than `OFFLINE_MIN_WINDOW_EPOCHS` days of it would be
 * left by the clock (`offline.ts::offlineWindow`) is refused (`stale`), since
 * a code signed on it may close before either party finds a node.
 */
function defaultNotAfterEpoch(now = Date.now()): number {
    const chain = declaredChainId(get(networkId), get(customChainId));
    const live = get(networkView);
    const own = live !== null && (chain === null || live.chain_id === chain);
    const view = own ? live : (lastReadOf(chain)?.view ?? live);
    if (!view || typeof view.epoch !== 'number') throw new SigningRefused('unread');
    if (get(offline)) {
        const window = offlineWindow(view, now);
        if (window.daysLeft < OFFLINE_MIN_WINDOW_EPOCHS) {
            const at = get(lastRead)?.at ?? lastReadOf(chain)?.at;
            throw new SigningRefused('stale', { date: at !== undefined ? formatDate(at) : '—' });
        }
    }
    return view.epoch + NOT_AFTER_WINDOW_EPOCHS;
}

/**
 * The chain id this device binds its signatures to.
 *
 * **Declared out of the node's reach** — by the network (`networks.ts`) or,
 * for `custom`, by the member (`node.ts::customChainId`) — and only then
 * checked against what the node reports. The digest is computed here, so the
 * chain id is the one remaining input a node could supply, and a hostile one
 * that named another ledger would collect a signature valid THERE, on a
 * transaction the member approved for here. So the node's answer is never
 * what a signature binds to: with nothing declared this device refuses, and
 * with a declaration the node contradicts it refuses too.
 *
 * Exported for its tests; nothing outside this module signs.
 */
export function signingChainId(): string {
    const declared = declaredChainId(get(networkId), get(customChainId));
    if (declared === null) {
        throw new SigningRefused('undeclared');
    }
    const reported = get(networkView)?.chain_id;
    if (reported === undefined || reported === null || reported === '') {
        throw new Error('cannot sign a transaction before the node chain id is known');
    }
    if (declared !== reported) {
        throw new SigningRefused('chain');
    }
    return declared;
}

/**
 * The digest for an envelope, computed on this device.
 *
 * Never a fetch to `/tx/digest` on the node the wallet happens to be reading:
 * that lets the node choose the bytes the wallet signs, and `/tx/check` is no
 * help because the same node answers it. `txdigest.ts` is cross-pinned to
 * `block.rs::tx_digest` by generated vectors (`just tx-digest-check`).
 */
function digestFor(tx: api.Tx, nonce: number[], notAfterEpoch: number): Uint8Array {
    requireCustody();
    return txDigestLocal(signingChainId(), tx, nonce, notAfterEpoch);
}

/**
 * **Does this pending entry's digest actually cover the transaction it
 * shows?** Recomputed from `(tx, nonce, not_after_epoch)` and compared against
 * the `digest` the node served.
 *
 * The inbox renders `entry.tx`; signing `entry.digest` without checking that
 * the two correspond is the same hole as `/tx/digest`, one step later and
 * harder to see, because the member is looking at a transaction the app is not
 * signing.
 *
 * Returns the digest to sign, or throws. There is deliberately no fallback to
 * the served value: a mismatch is either a hostile node or a client that has
 * drifted from the encoding, and signing is wrong in both cases.
 */
function digestOfPending(entry: api.PendingEntryView): Uint8Array {
    requireCustody();
    const local = txDigestLocal(signingChainId(), entry.tx as api.Tx, entry.nonce, entry.not_after_epoch);
    if (toHex(local) !== entry.digest.toLowerCase()) {
        throw new SigningRefused('mismatch');
    }
    return local;
}

/**
 * **Does a pending entry's served digest cover the transaction it shows?**
 * The same comparison `digestOfPending` makes before a signature, asked
 * without signing, for the inbox and the acceptance rule: `contradicted` when
 * it does not (or the transaction cannot be encoded at all, so nothing here
 * could show that it does), `unknown` while this device has no chain to
 * compute it on (`signingChainId` refuses).
 *
 * A contradicted entry is neither signed NOR declined. A decline names a
 * digest, and the node removes whatever entry it keys on that digest
 * (`crates/view/src/pending.rs::decline`): the junk `{digest: D, tx: junk}` a
 * node or anybody on the plain-HTTP path serves would otherwise have the
 * member — or the rule, unattended — remove their real request D on every
 * honest node.
 */
export function pendingCoverage(entry: api.PendingEntryView): 'covers' | 'contradicted' | 'unknown' {
    let chain: string;
    try {
        chain = signingChainId();
    } catch {
        return 'unknown';
    }
    try {
        const local = txDigestLocal(chain, entry.tx as api.Tx, entry.nonce, entry.not_after_epoch);
        return toHex(local) === String(entry.digest).toLowerCase() ? 'covers' : 'contradicted';
    } catch {
        return 'contradicted';
    }
}

/**
 * This device refused to sign, and it is not a transport failure.
 *
 * The distinction is the whole message. "Could not reach the node" is what a
 * member does something about by waiting; this is what they do something about
 * by not trusting the node — so it carries its own copy, and `transportError`
 * is not allowed to swallow it.
 */
class SigningRefused extends Error {
    constructor(
        public readonly reason: 'mismatch' | 'chain' | 'undeclared' | 'locked' | 'custody' | 'seller' | 'unread' | 'stale',
        public readonly values: Record<string, string> = {},
    ) {
        super(reason);
        this.name = 'SigningRefused';
    }
}

/**
 * **What must be true before this device puts a signature on anything.**
 *
 * Two conditions, and both are about custody rather than about the
 * transaction. The vault must be unlocked, or the secrets are not this session's
 * to use. And a custody DOWNGRADE must have been acknowledged: the device key
 * falls back to browser storage when the OS keychain or keystore cannot be
 * reached, which leaves the key beside the ciphertext — a member who believes
 * their secrets are in the OS keychain is acting on a promise the app is no
 * longer keeping, and it is a promise about the one secret they cannot replace.
 *
 * Checked here rather than at each call site, so a new signing path cannot be
 * added without it.
 */
function requireCustody(): void {
    if (get(lockState) === 'locked') {
        throw new SigningRefused('locked');
    }
    if (get(custodyDowngrade) !== null && !get(custodyDowngradeAcknowledged)) {
        throw new SigningRefused('custody');
    }
}

/**
 * **A purchase is signed only for a seller the validators named.** A plan
 * whose seller came from a lookup nothing vouched for (`resolve.ts::Lookup`,
 * `confirmed`) is refused here, as `requireCustody` refuses a locked vault: at
 * the signature, so a screen that forgot to disable its button cannot sign it.
 *
 * **It fails closed**: for a purchase, an answer that was never asked for reads
 * as no, so a builder that omits the field signs nothing. A plan that is not a
 * purchase has no seller to look up, and only a plain `false` is refused.
 */
function requireConfirmedSeller(purchase: boolean, sellerConfirmed: boolean | undefined): void {
    if (purchase ? sellerConfirmed !== true : sellerConfirmed === false) throw new SigningRefused('seller');
}

/**
 * Report a refusal to the member, in words that name what happened. A digest
 * that does not cover the request on screen is either a node serving one thing
 * and asking for a signature over another, or a client whose encoder has
 * drifted from the ledger's; neither is something to sign through.
 */
function signingRefused(e: SigningRefused): void {
    const t = get(_);
    const message = {
        chain: t('errors.signingChain', {
            default: 'This node claims to be a different network than the one you chose. Nothing was signed.',
        }),
        undeclared: t('errors.signingUndeclared', {
            default:
                'This network has no declared chain id, so this device will not sign for it. Enter it beside the node address in the network settings.',
        }),
        mismatch: t('errors.signingMismatch', {
            default: 'This request does not match what the node asked you to sign. Nothing was signed.',
        }),
        locked: t('errors.signingLocked', {
            default: 'Your vault is locked. Enter your passphrase to sign.',
        }),
        custody: t('errors.signingCustody', {
            default:
                'This device could not reach its secure key store, so your keys are protected only by this app’s own storage. Review that in Backup & security before signing.',
        }),
        seller: t('errors.signingSeller', {
            default:
                'The validators have not named this seller: only the node you read from has. Nothing was signed. Try again in a moment, or scan their code again.',
        }),
        unread: t('errors.signingUnread', {
            default: 'This device has not read this network yet, so it cannot sign while no node answers. Nothing was signed. Connect to a node once, then try again.',
        }),
        stale: t('errors.signingStale', {
            values: e.values,
            default: `This device last read the ledger on ${e.values.date ?? '—'}, so a purchase signed now would have too little time left to reach it. Nothing was signed. Connect to a node once, then try again.`,
        }),
    }[e.reason];
    errorStore.pushError(message);
}

/**
 * The chain id this device signs for, or `null` silently — for a signature
 * that is a convenience rather than a consent (a seller's invitation, minted
 * on every wallet render), where a toast per render would be noise and the
 * fallback is a plain address.
 */
export function chainIdIfDeclared(): string | null {
    try {
        return signingChainId();
    } catch {
        return null;
    }
}

/**
 * The chain id this device signs for, or `null` after telling the member why
 * there is none — for a caller that checks a signature against it (a buyer's
 * code) rather than making one.
 */
export function chainIdOrReport(): string | null {
    try {
        return signingChainId();
    } catch (e) {
        if (e instanceof SigningRefused) signingRefused(e);
        else transportError(e);
        return null;
    }
}

/**
 * **Whether this device may put a signature on anything now**, after telling
 * the member why not (`requireCustody`) — for a signature made outside an
 * envelope (a seed member's recovery assent, `lib/recovery.ts`), which must
 * pass the same custody check as every transaction.
 */
export function custodyOrReport(): boolean {
    try {
        requireCustody();
        return true;
    } catch (e) {
        if (e instanceof SigningRefused) signingRefused(e);
        else transportError(e);
        return false;
    }
}

/** Refusals about the ENVELOPE, which nothing that happens later can change. */
const ENVELOPE_CODES = new Set(['ET-TX-001', 'ET-TX-002', 'ET-TX-003', 'ET-TX-004']);

/**
 * Why a waiting request can never be signed into effect, or null.
 *
 * Its window has closed, or reaches further than the ledger admits (`ET-TX-003`:
 * an entry no honest device opened, whoever served it), each read off the
 * served epoch, so it needs no round trip and is right the moment the day
 * turns; or the ledger said the
 * envelope itself is spent, too long or unreadable. A refusal that depends on
 * STATE is not here: balances move and a member may still choose to sign.
 */
export function envelopeRefusal(
    entry: Pick<api.PendingEntryView, 'not_after_epoch'>,
    epoch: number | undefined,
    code?: string,
): string | null {
    if (epoch !== undefined && entry.not_after_epoch < epoch) return 'ET-TX-002';
    if (windowTooLong(entry.not_after_epoch, epoch)) return 'ET-TX-003';
    return code !== undefined && ENVELOPE_CODES.has(code) ? code : null;
}

/**
 * **The code a node names an envelope it holds already with**
 * (`crates/node/src/serve/refusal.rs`): queued before, or committed a moment
 * ago, so it is on its way and its outcome says where it landed.
 */
export const INGRESS_DUPLICATE = 'ET-ING-003';

/**
 * **The ledger's refusal of an envelope whose id it applied before**
 * (`errors.rs::ET_TX_REPLAY`): the same purchase reached it once already, sent
 * from the other party's device, and that first arrival is the one that
 * counted — booked, or refused for its own reason.
 */
export const ENVELOPE_REPLAY = 'ET-TX-001';

/** The ledger's refusal of an envelope past its window (`errors.rs::ET_TX_EXPIRED`). */
export const ENVELOPE_EXPIRED = 'ET-TX-002';

/**
 * **The ingress refusals that lift by themselves** (`serve/refusal.rs`): the
 * signer's rate, its share of the mempool, a full mempool. The same envelope
 * is taken later, so a purchase waiting on this device is sent again.
 */
export const INGRESS_LATER: readonly string[] = ['ET-ING-002', 'ET-ING-004', 'ET-ING-005'];

/**
 * **Why the node did not queue an envelope, in words**: the code of the
 * screen that refused it (`/tx`'s `refused`), said as the ledger's own
 * refusal where the code is one. A node that names no screen is not read as
 * a bad signature, which every refusal was read as when the answer was a bare
 * `queued: false`.
 */
export function notQueuedMessage(refused: string | null | undefined): string {
    if (refused) return rejectionMessage(refused);
    const t = get(_);
    return t('errors.notQueued', { default: 'The node did not take this transaction, so nothing was recorded.' });
}

/** Localized message for a protocol rejection code. */
export function rejectionMessage(code: string): string {
    const t = get(_);
    const generic = t('errors.rejected', {
        values: { code },
        default: `Rejected by the ledger (${code})`,
    });
    // The rate refusal states what one more amendment may still admit this
    // epoch (`seed_headroom`), read only for that code.
    if (code === 'ET-SED-001') {
        const headroom = get(networkView)?.seed_headroom;
        return t(`errors.${code}`, {
            values: { headroom: headroom === undefined ? '—' : formatNumber(headroom) },
            default: generic,
        });
    }
    // The ledger refuses a finalize with one code whatever is missing; which
    // it is, this device reads off the member's own view. The wallet
    // finalizes only the member's own rotation.
    if (code === 'ET-ROT-004') {
        const me = get(myMember);
        const why = me && rotationNotDue(me, get(networkView)?.epoch ?? 0);
        if (why) return rotationNotDueMessage(why);
    }
    return t(`errors.${code}`, { default: generic });
}

/** Why no rotation is due to finalize: none pending, or one inside its window. */
export type RotationNotDue = { pending: false } | { pending: true; until: number };

/**
 * **Why no rotation of this member is due to finalize, read off its own
 * view**, or `null` when one is: `guardian` and `pending_rotation` are the
 * member's, its guardians' and the validators' to read. The ledger answers a
 * finalize with one code for every reason (`ET-ROT-004`), because the crank is
 * anybody's and a second code would tell a stranger which; the member reads
 * the reason here instead.
 */
export function rotationNotDue(me: api.MemberDetail | null, epoch: number): RotationNotDue | null {
    const p = me?.pending_rotation;
    const g = me?.guardian;
    if (!p || !g) return { pending: false };
    const until = p.opened_epoch + g.veto_window_epochs;
    return epoch < until ? { pending: true, until } : null;
}

/** `rotationNotDue` in words. */
export function rotationNotDueMessage(why: RotationNotDue): string {
    const t = get(_);
    if (!why.pending) return t('errors.ET-ROT-003', { default: 'There is no pending rotation.' });
    const date = get(epochDate)(why.until);
    return t('settings.recovery.windowOpen', {
        values: { date },
        default: `The veto window is still open, until ${date}; the rotation can be finalized after it.`,
    });
}

/**
 * The distinct parties a plan needs, deduplicated by value.
 *
 * By value rather than by id because a party may be a KEY, and
 * two encodings of the same person — the id and one of their keys — are not
 * equal here. That is deliberate rather than a gap: the node resolves a key
 * to its holder, so naming both is redundant but never wrong, and collapsing
 * them client-side would require knowing a mapping the newcomer's device does
 * not have.
 */
function distinctParties(parties: api.Party[]): api.Party[] {
    const seen = new Set<string>();
    return parties.filter((p) => {
        const tag = JSON.stringify(p);
        if (seen.has(tag)) return false;
        seen.add(tag);
        return true;
    });
}

/** Route for a plan given which required secrets this device holds. */
export function decideRoute(
    requiredCount: number,
    minSigs: number,
    heldCount: number,
): 'direct' | 'pending' | 'unsignable' {
    if (heldCount >= minSigs) return 'direct';
    return heldCount > 0 ? 'pending' : 'unsignable';
}

/**
 * **Where a submission went, when it was not the node this device reads
 * from**: that node has shown no validator's signature, so the body went
 * sealed to another of the network's nodes that has (`api/transport.ts::postSealed`),
 * and the member is told which.
 */
api.onSubmittedElsewhere((_asked, used) => {
    const t = get(_);
    errorStore.pushError(
        t('errors.sentElsewhere', {
            values: { node: used },
            default: `Sent through ${used}: the node you read from has not shown a validator’s signature to this device, so it went sealed to one that has.`,
        }),
        'warning',
    );
});

function transportError(e: unknown): void {
    // A refusal is not a transport failure, and telling a member their node is
    // unreachable when their node is lying is the wrong instruction.
    if (e instanceof SigningRefused) {
        signingRefused(e);
        return;
    }
    const t = get(_);
    // Held, not sent: the node is one of the network's, the network has a
    // validator set, and no key of it attested from that node, so the body
    // would have gone in the clear (`api/transport.ts::NotAttestedError`).
    if (e instanceof api.NotAttestedError) {
        errorStore.pushError(
            t('errors.notAttested', {
                default:
                    'No node of this network has shown a validator’s signature to this device yet, so nothing was sent: it would have gone unsealed. Try again in a moment.',
            }),
        );
        return;
    }
    errorStore.pushError(
        t('errors.transport', {
            values: { message: e instanceof Error ? e.message : String(e) },
            default: `Could not reach the node: ${e instanceof Error ? e.message : String(e)}`,
        }),
    );
}

/**
 * **What a dry run can see**, and the refusals that are not one.
 *
 * `/tx/check` executes as the signers who SIGNED (`views::counted_signers`):
 * the caller's own keys, and any other claimed key only with a signature over
 * the envelope's digest — in the request, or already in the pending pool. A
 * draft whose co-signers have not signed yet therefore dry-runs as far as this
 * device's half and then answers `ET-MEM-003` where the transition asks for a
 * signature it does not have. On a draft that still needs a party this device
 * cannot sign for, that is "waiting for their signature", not a verdict
 * against it: exactly the state the pending pool exists to hold.
 */
export const AWAITING_COSIGN_CODE = 'ET-MEM-003';

/**
 * **The billing gate's refusals, which a co-signer's signature can lift.**
 * The ledger bills the FIRST signer in canonical order who can pay, allowance
 * before bond (`bond::bonded_party`), and the dry run counts only the signers
 * who signed, so on a draft a co-signer has not signed yet "nobody counted can
 * carry it" (no headroom for the bond, nobody to bill, an account that is not
 * active, no seat on the reach) says nothing about the co-signer, who is billed
 * where it can carry it: a member nobody backs buying from an established
 * seller is a trade the ledger makes. The co-signer's own dry run counts this
 * device's signature from the pool and gives the verdict (`checkPending`).
 */
export const BILLED_TO_COSIGNER_CODES: readonly string[] = ['ET-BND-001', 'ET-BND-004', 'ET-BND-005', 'ET-BND-006'];

/**
 * The refusals that are a signature still to come: the signer a transition
 * asks for, and the new device a rotation parks its key for (`ET-ROT-008`),
 * which co-signs through the pending pool like any other party.
 */
export const AWAITING_COSIGN_CODES: readonly string[] = [AWAITING_COSIGN_CODE, 'ET-ROT-008'];

export interface CheckVerdict {
    ok: boolean;
    code?: string;
    /** The node could say nothing past this device's half: a co-signer
     *  this device cannot sign for has not signed yet. `ok` is true. */
    awaitingCosign?: boolean;
    /** What a sale books as the ledger would book it now, where the node
     *  served it to this caller (`CheckResult.booked`): the payment line's
     *  exact cover and IOU (`trade.ts::paymentLine`). */
    booked?: api.BookedView;
}

/** Read a dry run's answer for a draft `allSigned` says is (or is not)
 *  signed by every party it needs: a signature still to come, or a billing
 *  refusal the co-signer may lift, reads as waiting where somebody is. */
export function readVerdict(res: { ok?: boolean; code?: string; booked?: api.BookedView }, allSigned: boolean): CheckVerdict {
    const waits = (code: string) => AWAITING_COSIGN_CODES.includes(code) || BILLED_TO_COSIGNER_CODES.includes(code);
    if (res.ok === false && res.code !== undefined && waits(res.code) && !allSigned) {
        return { ok: true, awaitingCosign: true };
    }
    return res.booked ? { ok: res.ok !== false, code: res.code, booked: res.booked } : { ok: res.ok !== false, code: res.code };
}

/**
 * The envelope a dry run is sent as: one claimed key per required party, in
 * the plan's order, and NO signatures.
 *
 * **A signature sent to a dry run is a signature the node holds**, and it is
 * as good as the one `/tx` takes: a draft the dry run refused would sit, signed,
 * with a node that could submit it the day it would pass — after the member
 * was told it had failed — and a signed throwaway nonce is a second valid copy
 * of the same trade. So the node counts only the caller's own keys here (and,
 * for a pending entry, the signatures its pool already holds), and
 * `allSigned` says whether the caller alone covers every party the draft
 * names; where it does not, `ET-MEM-003` is somebody else's signature still to
 * come (`readVerdict`).
 *
 * `null` when some party's key is not known here.
 */
function dryRunEnvelope(
    tx: api.Tx | Record<string, unknown>,
    required: api.Party[],
    nonce: number[],
    notAfterEpoch: number,
): { envelope: api.SignedTx; allSigned: boolean } | null {
    const keyOf = get(memberKeyOf);
    const me = get(currentActorId);
    const signers: number[][] = [];
    let allSigned = true;
    for (const party of required) {
        const secret = heldSecretOfParty(party);
        if (!('Member' in party && party.Member === me)) allSigned = false;
        if (secret) {
            signers.push(derivePublicKey(secret));
        } else if ('Key' in party) {
            // A party named by KEY already IS its own claimed key — that is
            // the whole of what naming a key says, and it is the case a
            // newcomer's first trade is in.
            signers.push(party.Key);
        } else {
            const hex = keyOf(party.Member);
            if (!hex) return null;
            signers.push(Array.from(hexToBytes(hex)));
        }
    }
    return {
        envelope: { tx: tx as Record<string, unknown>, nonce, not_after_epoch: notAfterEpoch, signers, signatures: [] },
        allSigned,
    };
}

/**
 * Dry-run a plan against current state, as the caller, before dispatching it.
 *
 * A draft that still needs somebody else's signature answers
 * `awaitingCosign` (see `readVerdict`): the node says nothing about it past
 * this device's half, so the co-signer's own device runs the rest.
 */
export async function precheck(plan: api.TxPlan): Promise<CheckVerdict> {
    const base = get(activeBase);
    try {
        // A throwaway, unsigned envelope: the verdict does not depend on
        // WHICH valid nonce is used, only on the window being legal.
        const nonce = randomNonce();
        const notAfterEpoch = defaultNotAfterEpoch();
        const draft = dryRunEnvelope(plan.tx, distinctParties(plan.signers), nonce, notAfterEpoch);
        if (!draft) return { ok: true }; // a key unknown here: defer to send()'s own check
        return readVerdict(await api.checkTx(base, draft.envelope), draft.allSigned);
    } catch {
        return { ok: true };
    }
}

/**
 * The bond a plan's transition would reserve, asked of the node rather than
 * computed here — the schedule lives in `edet_state::bond::bond_multiple`
 * and a second copy in TypeScript would drift the first time it moved.
 *
 * Cached by transition CLASS, not by plan: `bond_multiple` switches on the
 * transaction variant, so every `Extend` quotes the same amount whatever the
 * form currently holds. That makes this one request per action page instead
 * of one per keystroke, and it stays correct because the cache key is exactly
 * what the schedule itself keys on.
 *
 * **Except a `Sale`, which is priced by the BOOK.** A sale that only nets what
 * its seller owes its buyer by IOU is a free repayment, one paid from the
 * buyer's balance that only pays the seller's debts down is free too, and any
 * other is bonded (`sale::repays`, `sale::pays_down`); nothing on the wire
 * says which: the node reads the rows and the balance. So a sale is quoted on the plan as it stands, under
 * the class this device reads it as (`bondClass`), and never cached — a cached
 * figure would be the book's at another moment, or another pair's.
 *
 * `bond_unit` joins the key because the quoted amount is `multiple *
 * bond_unit`, and the unit does move — on a redenomination, or on a
 * governed amendment to `BondFraction`. Folding it into the key re-quotes
 * automatically instead of leaving a stale figure on screen.
 *
 * Returns null when the node does not report a bond (one predating the
 * disclosure) or the dry-run cannot be reached — callers show nothing
 * rather than guessing.
 */
const bondQuotes = new Map<string, api.TxBondView>();

/**
 * The keys a trade names as parties, in hex: the parties that may have no
 * row, so that signing it seats one. Empty for anything but a trade.
 */
export function namedKeys(tx: api.Tx | Record<string, any>): string[] {
    const kind = Object.keys(tx ?? {})[0];
    const b = kind ? (tx as Record<string, any>)[kind] ?? {} : {};
    const parties = kind === 'Sale' ? [b.seller, b.buyer] : [];
    return parties
        .filter((p): p is api.Party => !!p && typeof p === 'object' && 'Key' in p && Array.isArray(p.Key))
        .map((p) => api.partyKeyHex(p) as string);
}

/**
 * The class a page's notice re-quotes on: the variant, for a `Sale` whether
 * the page reads it as a repayment (`lib/repay.ts`), which the page passes
 * because only it holds the rows, and the keys a trade names. **Whether the
 * allowance can apply is a fact about WHICH key**: it cannot where the key
 * has no row, since the trade seats one (`bond::allowance_applies`), so a
 * quote taken for one counterparty is not the quote for the next. A notice
 * asks again when this moves.
 */
export function bondClass(tx: api.Tx, repayment = false): string | null {
    const kind = Object.keys(tx)[0];
    if (!kind) return null;
    const base = kind === 'Sale' && repayment ? 'Sale:repay' : kind;
    const keys = namedKeys(tx);
    return keys.length === 0 ? base : `${base}+${keys.join('+')}`;
}

/**
 * What a notice re-quotes on: the class, and for a sale priced on the book
 * (`buyform.ts::pricedOnBook`) its amount too, since whether `pays_down`
 * waives the bond turns on how much the seller still owes against it.
 */
export function quoteKey(tx: api.Tx, repayment = false, onBook = false): string | null {
    const cls = bondClass(tx, repayment);
    if (cls === null || !onBook || !('Sale' in tx)) return cls;
    return `${cls}#${(tx as Record<string, any>).Sale?.amount}`;
}

export async function quoteBond(plan: api.TxPlan, repayment = false): Promise<api.TxBondView | null> {
    const cls = bondClass(plan.tx, repayment);
    if (!cls) return null;
    const unit = get(paramsView)?.bond_unit;
    const key = `${cls}@${unit ?? '?'}`;
    // A sale's price reads the book, and a draft naming a key reads whether
    // that key has a row, so neither is served from the cache.
    const cacheable = !cls.startsWith('Sale') && namedKeys(plan.tx).length === 0;
    const hit = cacheable ? bondQuotes.get(key) : undefined;
    if (hit) return hit;
    const base = get(activeBase);
    try {
        // The dry-run's VERDICT is irrelevant here — a half-filled form will
        // rightly be rejected, and the bond is quoted on the rejection paths
        // too precisely so the cost can be shown while the form is still
        // being filled. Only `bond` is read.
        //
        // **Named as this member, unsigned.** The node serves whether the
        // allowance can apply at all only to a PARTY to the draft — a caller
        // one of whose keys the envelope claims (`views::check_tx`). A quote
        // naming nobody is answered without it, and a trade opening an
        // account then reads as "free" from a full allowance the gate never
        // consults for it. The caller's own key is counted as a signer
        // without a signature, and nobody else's is claimed.
        const me = get(currentActorId);
        const secret = me === null ? null : heldSecret(me);
        const res = await api.checkTx(base, {
            tx: plan.tx,
            nonce: randomNonce(),
            not_after_epoch: defaultNotAfterEpoch(),
            signers: secret ? [derivePublicKey(secret)] : [],
            signatures: [],
        });
        if (!res.bond) return null;
        if (cacheable) bondQuotes.set(key, res.bond);
        return res.bond;
    } catch {
        return null;
    }
}

/**
 * Check and dispatch a transaction plan. Returns true when the action is
 * on its way — committed directly, or parked awaiting counterparties (a
 * toast says which). Returns false on rejection or transport failure.
 */
export async function send(plan: api.TxPlan): Promise<boolean> {
    try {
        requireConfirmedSeller('Sale' in plan.tx, plan.sellerConfirmed);
    } catch (e) {
        transportError(e);
        return false;
    }
    const base = get(activeBase);

    const t = get(_);
    const required = distinctParties(plan.signers);
    const minSigs = Math.max(0, Math.min(plan.minSigs ?? required.length, required.length));
    const held = required.filter(holdsParty);
    const route = decideRoute(required.length, minSigs, held.length);
    if (route === 'unsignable') {
        errorStore.pushError(
            t('requests.cannotSign', {
                default: 'None of the required signatures can be produced on this device.',
            }),
        );
        return false;
    }
    try {
        // The nonce and validity window are fixed exactly ONCE, right
        // here, for this whole signing intent — direct or pending. Every
        // signature below (this device's own, and any co-signer's added
        // later through the pending pool) MUST cover this SAME envelope:
        // the node recomputes the digest from `(tx, nonce, not_after_epoch)`
        // to verify each signature, so two signers who signed different
        // envelopes never converge on one digest and the transaction can
        // never complete. A co-signer's device never generates its own —
        // it reads these back off the pending entry (`signPending`, below).
        const nonce = randomNonce();
        const notAfterEpoch = defaultNotAfterEpoch();
        const digest = digestFor(plan.tx, nonce, notAfterEpoch);

        // Dry-run this envelope, unsigned (`dryRunEnvelope` says why), so
        // state-machine rejections surface before anything is parked. The
        // node executes as the caller: a co-signer who has not signed is
        // `ET-MEM-003`, which is the reason an entry is parked or the
        // signatures this device adds below, not a refusal (`readVerdict`).
        // **A crank requires nobody's signature**, so the node tells nobody
        // but a validator its dry run's outcome: it is sent, and its commit
        // is watched, which `/tx/outcome` answers anybody.
        const draft = required.length === 0 ? null : dryRunEnvelope(plan.tx, required, nonce, notAfterEpoch);
        if (draft) {
            const chk = await api.checkTx(base, draft.envelope);
            // `ok` ABSENT is not a rejection: the node answered with the
            // public bond quote only because it did not recognize this
            // caller as a party to its own draft — the viewer proof was
            // missing or resolved to nobody (locked or stale vault, actor
            // whose secret this device no longer decrypts). Every action fails
            // that way at once, so name the actual problem instead of
            // reporting a state-machine verdict that never happened.
            if (chk.ok === undefined) {
                errorStore.pushError(
                    t('requests.noViewerProof', {
                        default:
                            'The ledger could not verify who you are: this device is not holding your identity key right now. Restore your identity from its recovery phrase and retry.',
                    }),
                );
                return false;
            }
            const verdict = readVerdict(chk, draft.allSigned);
            if (!verdict.ok) throw new api.TxRejectedError(verdict.code ?? 'ET-UNKNOWN');
        }

        if (route === 'direct') {
            const signed = api.signPlanWithDigest({ tx: plan.tx, signers: held }, digest, nonce, notAfterEpoch, secretOfParty);
            const res = await api.submitTx(base, signed);
            // Refused at the ingress, said as the screen that refused it; an
            // envelope the node holds already is on its way all the same.
            if (!res.queued && res.refused !== INGRESS_DUPLICATE) {
                errorStore.pushError(notQueuedMessage(res.refused));
                return false;
            }
            // Queued is not committed. The node keys the commit outcome on a
            // hash the client cannot reproduce, so it hands it back, and this
            // is where a refusal at commit — a replay, a window that closed, a
            // counterparty whose status moved — reaches the member instead of
            // leaving them with "sent".
            if (res.hash) void watchOutcome(res.hash);
            refreshSoon();
            return true;
        }

        // Pending route: contribute the signatures this device can make.
        let completed = false;
        for (const party of held) {
            const secret = heldSecretOfParty(party)!;
            const r = await api.pendingSign(base, {
                tx: plan.tx,
                nonce,
                not_after_epoch: notAfterEpoch,
                required,
                min_sigs: minSigs,
                signer: derivePublicKey(secret),
                signature: signDigest(digest, secret),
            });
            if (!r.ok) throw new Error(r.error ?? 'pending sign refused');
            if (r.completed) {
                completed = true;
                // The dry run above already spoke for this envelope, so a
                // drop at the ingress is reported without a second one.
                if (!(await completionOnItsWay(base, r, null))) {
                    refreshSoon();
                    return false;
                }
            }
        }
        refreshSoon();
        if (!completed) {
            errorStore.pushError(
                t('requests.sentForSignature', {
                    default: 'Signature request sent — track or withdraw it under Requests.',
                }),
                'warning',
            );
        }
        return true;
    } catch (e) {
        if (e instanceof api.TxRejectedError) {
            errorStore.pushError(rejectionMessage(e.code));
        } else {
            transportError(e);
        }
        return false;
    }
}

// ------------------------------------------- the first trade, as a key ----

/**
 * Co-sign the trade that will seat this device's account.
 *
 * `signPending` cannot serve it: that path resolves the actor through
 * `currentActorId`, and the whole point of this moment is that there is no
 * actor id to resolve. The envelope rule holds identically — the nonce and window come off
 * the entry, never from here, or this signature would cover a different
 * envelope than the initiator's and the two would never converge on one
 * digest. `sellerConfirmed` is read as `signPending` reads it.
 */
export async function signPendingAsKey(entry: api.PendingEntryView, secret: Uint8Array, sellerConfirmed?: boolean): Promise<boolean> {
    const base = pendingHome(entry.digest);
    try {
        requireConfirmedSeller(oppositeOf(entry.tx, api.asKey(derivePublicKey(secret)))?.seller === true, sellerConfirmed);
        const r = await api.pendingSign(base, {
            tx: entry.tx,
            nonce: entry.nonce,
            not_after_epoch: entry.not_after_epoch,
            required: entry.required,
            min_sigs: entry.min_sigs,
            signer: derivePublicKey(secret),
            signature: signDigest(digestOfPending(entry), secret),
        });
        if (!r.ok) {
            errorStore.pushError(r.error ?? 'refused');
            return false;
        }
        // The signature that completes the request is the one that puts the
        // envelope on its way, so this device is the one that learns whether
        // it then committed — or was never queued. A key has no member to
        // dry-run as, so a drop is reported without a code.
        const onItsWay = await completionOnItsWay(base, r, null);
        refreshSoon();
        return onItsWay;
    } catch (e) {
        transportError(e);
        return false;
    }
}

/**
 * Decline it instead. A newcomer named by key is a required party like any
 * other, and refusing a trade offered to you is the same right every other
 * party has — which is also why the node's decline path resolves parties
 * rather than members.
 */
export async function declinePendingAsKey(entry: api.PendingEntryView, secret: Uint8Array): Promise<boolean> {
    const base = pendingHome(entry.digest);
    try {
        // Over the digest this device computed, as a signature is
        // (`declinePending` says why).
        const digest = toHex(digestOfPending(entry));
        const r = await api.pendingDecline(base, {
            digest,
            signer: derivePublicKey(secret),
            signature: signDigest(declineMessage(digest), secret),
        });
        if (!r.ok) {
            errorStore.pushError('refused');
            return false;
        }
        refreshSoon();
        return true;
    } catch (e) {
        transportError(e);
        return false;
    }
}

// ------------------------------------------------- pending-pool actions ----

/**
 * **A signature that completes a request is not a transaction on its way.**
 *
 * The node assembles the envelope and pushes it through the same ingress `/tx`
 * does (`driver::pending_sign`), which may drop it — the bond screen, the
 * authorisation screen, a rate limit — and answers `queued: false`. The entry
 * has left the pool by then, so a completing signer told "done" has signed a
 * trade nothing will record, and `watchOutcome` never hears of it: an
 * envelope that was never queued has no outcome. The acceptance rule signs
 * through this path while nobody watches.
 *
 * So a completion the node did not queue is said as the screen that refused
 * it, where the node names one (`refused`). Otherwise it is asked twice before
 * it is called a failure: its outcome, since a duplicate of an envelope
 * already queued is on its way after all; then `recheck`, whose code names
 * the refusal where this device's half is what the ledger refuses. Anything
 * else is said plainly. `queued` absent (a node that does not report it) is
 * taken at its word.
 */
export async function completionOnItsWay(
    base: string,
    r: { completed?: boolean; queued?: boolean; refused?: string; hash?: string | null },
    recheck: (() => Promise<CheckVerdict>) | null,
): Promise<boolean> {
    if (!r.completed) return true;
    if (r.queued !== false) {
        if (r.hash) void watchOutcome(r.hash);
        return true;
    }
    if (r.refused && r.refused !== INGRESS_DUPLICATE) {
        errorStore.pushError(rejectionMessage(r.refused));
        return false;
    }
    if (r.hash) {
        try {
            const out = await api.txOutcome(base, r.hash);
            if (out.status === 'pending' || out.status === 'ok') {
                if (out.status === 'pending') void watchOutcome(r.hash);
                return true;
            }
            if (out.status === 'rejected') {
                errorStore.pushError(rejectionMessage(out.code ?? 'ET-UNKNOWN'));
                return false;
            }
        } catch {
            // Unreachable is not an answer: the check below still is one.
        }
    }
    let verdict: CheckVerdict | null = null;
    try {
        verdict = recheck ? await recheck() : null;
    } catch {
        verdict = null;
    }
    // `ET-MEM-003` names nothing here: the completed entry left the pool with
    // the co-signatures in it, so a dry run now counts only this device's.
    const t = get(_);
    errorStore.pushError(
        verdict && !verdict.ok && verdict.code && !AWAITING_COSIGN_CODES.includes(verdict.code)
            ? rejectionMessage(verdict.code)
            : t('requests.notQueued', {
                  default:
                      'Your signature completed this request, but the node did not take the transaction for the ledger, so nothing was recorded. It has left the queue and has to be sent again.',
              }),
    );
    return false;
}

/**
 * Co-sign a request that awaits the current actor. `nonce`/
 * `not_after_epoch` come from the entry itself — fixed by whoever opened
 * it — NEVER regenerated here. The node recomputes the digest it checks
 * this signature against from these exact fields; a co-signer that
 * invented its own would sign a different envelope than the initiator did,
 * and the pool entry would never reach its signature threshold.
 *
 * `sellerConfirmed` is whether the validators named the seller, for a request
 * that has this member PAY one (`counterparty.ts::oppositeOf`); it is asked of
 * no other.
 */
export async function signPending(entry: api.PendingEntryView, sellerConfirmed?: boolean): Promise<boolean> {
    const me = get(currentActorId);
    if (me === null || !holdsSecret(me)) return false;
    // Where the other party's signature already is (`node.ts::pendingHome`).
    const base = pendingHome(entry.digest);
    const secret = heldSecret(me)!;
    try {
        // **A request that has this member pay a seller names that seller by
        // id**, and the id's address on screen is the node's word until the
        // validators signed it: signed only for a seller they named
        // (`requireConfirmedSeller`), as a purchase the member opened is.
        requireConfirmedSeller(oppositeOf(entry.tx, api.asMember(me))?.seller === true, sellerConfirmed);
        // **A signature on an entry that can never pass is a signature lost.**
        // The pool takes it, completes the envelope and queues it, and the
        // node drops it at proposal with no refusal to report: so the entry's
        // own window is read against the served epoch first (no round trip),
        // and a request nothing later can mend is refused here, out loud.
        const refusal = envelopeRefusal(entry, get(networkView)?.epoch);
        if (refusal !== null) {
            errorStore.pushError(rejectionMessage(refusal));
            return false;
        }
        const r = await api.pendingSign(base, {
            tx: entry.tx,
            nonce: entry.nonce,
            not_after_epoch: entry.not_after_epoch,
            required: entry.required,
            min_sigs: entry.min_sigs,
            signer: derivePublicKey(secret),
            signature: signDigest(digestOfPending(entry), secret),
        });
        if (!r.ok) {
            errorStore.pushError(r.error ?? 'refused');
            return false;
        }
        // The signature that completes the request is the one that puts the
        // envelope on its way, so this device is the one that learns whether
        // it then committed — or was never queued at all.
        const onItsWay = await completionOnItsWay(base, r, () => checkPending(entry));
        refreshSoon();
        return onItsWay;
    } catch (e) {
        transportError(e);
        return false;
    }
}

/**
 * Poll `/tx/outcome/:hash` until it leaves "pending" (or the tries run out),
 * and toast a rejection through the shared errorStore — surfacing a
 * commit-time apply failure (H4) that a queued response alone can't show.
 * Silent on transport errors and on "unknown" (a stale/unreachable hash
 * should not false-alarm).
 *
 * The node keys outcomes by `SignedTx::hash()` — sha256 of the consensus
 * encoding of the signed envelope, which this client does not reproduce — and
 * hands the hash back from `/tx` and from a completing `/pending/sign`, so
 * every path that puts an envelope on its way calls this with it.
 *
 * **A watcher is stopped by `signal` or by `stopWatchingOutcomes`, and never
 * rejects**: every caller starts it without waiting (`void watchOutcome(…)`),
 * so a throw has nobody to reach and is an unhandled rejection. Stopped, it
 * asks nothing more, its pause ends at once, and an answer still in flight —
 * whatever it is, a failure included — is read by nobody.
 */
export async function watchOutcome(
    hashHex: string,
    tries = 10,
    intervalMs = 500,
    signal?: AbortSignal,
): Promise<void> {
    const own = new AbortController();
    const stop = () => own.abort();
    if (signal?.aborted) own.abort();
    signal?.addEventListener('abort', stop, { once: true });
    watchers.add(own);
    try {
        const base = get(activeBase);
        for (let i = 0; i < tries && !own.signal.aborted; i++) {
            let out: api.TxOutcomeView | undefined;
            try {
                out = await api.txOutcome(base, hashHex);
            } catch {
                return;
            }
            if (own.signal.aborted || !out) return;
            if (out.status === 'rejected') {
                errorStore.pushError(rejectionMessage(out.code ?? 'ET-UNKNOWN'));
                return;
            }
            if (out.status === 'ok' || out.status === 'unknown') return;
            await pause(intervalMs, own.signal);
        }
    } catch {
        // Nobody waits on a watcher: see above.
    } finally {
        watchers.delete(own);
        signal?.removeEventListener('abort', stop);
    }
}

/** Every `watchOutcome` still polling. */
const watchers = new Set<AbortController>();

/**
 * Stop every `watchOutcome` still polling, including those started inside
 * another call (a completed request, a submission) that hold no signal of
 * their own.
 */
export function stopWatchingOutcomes(): void {
    for (const watcher of watchers) watcher.abort();
    watchers.clear();
}

/** `ms` of waiting that ends early, and never in a rejection, once `signal` aborts. */
function pause(ms: number, signal: AbortSignal): Promise<void> {
    return new Promise((resolve) => {
        if (signal.aborted) return resolve();
        const done = () => {
            clearTimeout(timer);
            signal.removeEventListener('abort', done);
            resolve();
        };
        const timer = setTimeout(done, ms);
        signal.addEventListener('abort', done, { once: true });
    });
}

/**
 * **What the reading node knows of an envelope, asked by the digest its
 * signers signed** (`SignedTx::id`, which the node keys outcomes on beside the
 * hash): `null` when it does not answer. A co-signer that did not submit has
 * no hash, and the digest is the one name for the envelope it computed itself.
 * Asked of the node the stores are read from, since what the answer is used
 * for is whether those stores already show the trade (`autosign.ts::settleGrants`).
 */
export async function outcomeOf(digestHex: string): Promise<api.TxOutcomeStatus | null> {
    const base = get(activeBase);
    if (!base) return null;
    try {
        return (await api.txOutcome(base, digestHex)).status;
    } catch {
        return null;
    }
}

/**
 * Message a decline signs — must mirror the node byte-for-byte:
 * `crates/node/src/serve/pending.rs::decline_message` = sha256(digest ++
 * b"edet-decline"). Both sides pin the same fixed vector (see
 * `__tests__/decline-message.test.ts` and pending.rs's test module), so the
 * two cannot silently drift.
 */
export function declineMessage(digestHex: string): Uint8Array {
    const digest = hexToBytes(digestHex);
    const marker = new TextEncoder().encode('edet-decline');
    const bytes = new Uint8Array(digest.length + marker.length);
    bytes.set(digest);
    bytes.set(marker, digest.length);
    return sha256(bytes);
}

/**
 * Decline (counterparty) or withdraw (initiator) a pending request.
 *
 * **A decline is a signature too, and over the digest this device computed**
 * (`digestOfPending`), never the one the node served. The node removes the
 * entry it keys on the digest named, wherever the signer is a party or the
 * initiator, and gossips the removal: a decline over a served digest is a
 * blind signature that lets whoever served `{digest: D, tx: junk}` have the
 * member remove their own request D — their purchase awaiting a seller, a
 * creditor's repayment, a rotation they must co-sign — on every honest node.
 * A digest that does not cover the transaction shown is refused here, as a
 * signature is.
 */
export async function declinePending(entry: api.PendingEntryView): Promise<boolean> {
    const me = get(currentActorId);
    if (me === null || !holdsSecret(me)) return false;
    const base = pendingHome(entry.digest);
    const secret = heldSecret(me)!;
    try {
        const digest = toHex(digestOfPending(entry));
        const r = await api.pendingDecline(base, {
            digest,
            signer: derivePublicKey(secret),
            signature: signDigest(declineMessage(digest), secret),
        });
        refreshSoon();
        return r.ok;
    } catch (e) {
        transportError(e);
        return false;
    }
}

/**
 * Dry-run a pending entry as it would apply now (review aid).
 *
 * The node counts the signatures its pending pool already holds for this
 * entry's digest, and the caller's own keys. A required party still unsigned
 * after that is a co-signer the entry is waiting for — `ET-MEM-003` then
 * reads as that (`readVerdict`), not as a refusal.
 */
export async function checkPending(entry: api.PendingEntryView): Promise<CheckVerdict> {
    const base = get(activeBase);
    // Unsigned by this device: a review aid must not hand the node a
    // signature the member has not decided to give (`dryRunEnvelope`). The
    // entry's OWN window — not a fresh default — so an expired proposal
    // correctly previews as expired rather than as healthy.
    const draft = dryRunEnvelope(entry.tx, entry.required, entry.nonce, entry.not_after_epoch);
    // A member whose key this device has not seen defers to `send`'s check.
    if (!draft) return { ok: true };
    // Every party is counted if it signed in the pool (the node reads the
    // pool) or is the caller; anybody else is who the entry still waits for.
    const me = get(currentActorId);
    const counted = (p: api.Party) =>
        entry.signed_by.some((s) => samePartyAsLocal(s, p)) || ('Member' in p && p.Member === me);
    return readVerdict(await api.checkTx(base, draft.envelope), entry.required.every(counted));
}

function samePartyAsLocal(a: api.Party, b: api.Party): boolean {
    return JSON.stringify(a) === JSON.stringify(b);
}

// ------------------------------------------------- a purchase by hand ------

/**
 * Sign a purchase on this device: the newcomer's half of a first trade,
 * which the pool holds only on the seller's invitation (`openInvited`) and
 * which otherwise travels as a code (`lib/offer.ts`). Both carry the SAME
 * envelope, fixed here exactly as `send` fixes one and for the same reason
 * — the seller's signature must cover the same bytes whichever way it
 * arrives — and the digest is this device's own computation. Nothing is
 * remembered here; the caller records the code with the outcome it got.
 */
export async function composeOffer(
    fields: {
        seller: api.Party;
        amount: number;
        maturityEpochs: number;
        arb: api.ArbTermsView | null;
        sellerConfirmed: boolean;
        /** A member's purchase made with no node answering: the terms it
         *  signs, the pass shown beside it, and how it is expected to be paid. */
        offline?: { terms: OfflineTerms; pass: ShownPass | null; expected: ExpectedSplit; window: number | null } | null;
    },
    secret: Uint8Array,
): Promise<{ open: OpenOffer; offer: Offer } | null> {
    try {
        requireConfirmedSeller(true, fields.sellerConfirmed);
        const nonce = randomNonce();
        const terms = fields.offline?.terms ?? null;
        // A purchase made offline applies no later than its pass's epoch and
        // the ledger's longest window (`count::OFFLINE_WINDOW_EPOCHS`).
        const notAfterEpoch = terms ? Math.min(defaultNotAfterEpoch(), terms.passEpoch + OFFLINE_WINDOW_EPOCHS) : defaultNotAfterEpoch();
        const chainId = signingChainId();
        const unsigned: Offer = {
            chainId,
            seller: fields.seller,
            buyerKeyHex: bytesToHex(Uint8Array.from(derivePublicKey(secret))),
            amount: fields.amount,
            maturityEpochs: fields.maturityEpochs,
            arb: fields.arb,
            nonce,
            notAfterEpoch,
            signature: [],
            ...(terms ? { offline: terms } : {}),
        };
        const digest = digestFor(offerTx(unsigned), nonce, notAfterEpoch);
        const offer: Offer = { ...unsigned, signature: signDigest(digest, secret), ...(fields.offline?.pass ? { pass: fields.offline.pass } : {}) };
        const open: OpenOffer = {
            payload: encodeOffer(offer),
            seller: fields.seller,
            amount: fields.amount,
            maturityEpochs: fields.maturityEpochs,
            notAfterEpoch,
            createdSecs: Math.floor(Date.now() / 1000),
            ...(fields.offline ? { expected: fields.offline.expected } : {}),
        };
        // **The stretch is promised once it is signed**, shown or not: the
        // next purchase starts past it (`pass.ts::countPosition`), across
        // restarts, while its pass's cover window lasts.
        const filing = filingNow();
        if (terms && terms.hi > terms.lo && filing !== null) {
            const view = get(networkView);
            keepPromise(
                filing,
                { digestHex: toHex(digest), passEpoch: terms.passEpoch, lo: terms.lo, hi: terms.hi },
                view ? estimatedEpoch(view) : terms.passEpoch,
                fields.offline?.window ?? null,
            );
        }
        return { open, offer };
    } catch (e) {
        transportError(e);
        return null;
    }
}

/**
 * Park a signed purchase in the pool on the seller's invitation, so their
 * app shows it under Requests with nothing scanned.
 *
 * The node charges the entry to the inviting member and refuses anything
 * the invitation does not cover: another seller, an expired one, too many
 * open at once. A refusal is not an error to the buyer — the same envelope
 * still travels as a code — so it comes back as a word, not a toast.
 */
export async function openInvited(offer: Offer, invite: Invite): Promise<'sent' | 'refused'> {
    const buyerKey = Array.from(hexToBytes(offer.buyerKeyHex));
    const buyer = api.asKey(buyerKey);
    try {
        const r = await api.pendingSign(get(activeBase), {
            tx: offerTx(offer),
            nonce: offer.nonce,
            not_after_epoch: offer.notAfterEpoch,
            // The order a `tx.sale` plan signs in.
            required: [offer.seller, buyer],
            min_sigs: 2,
            signer: buyerKey,
            signature: offer.signature,
            invite: inviteWire(invite),
        });
        if (!r.ok) return 'refused';
        if (r.completed && r.hash) void watchOutcome(r.hash);
        refreshSoon();
        return 'sent';
    } catch {
        return 'refused';
    }
}

/**
 * Dry-run a scanned code as it would apply now. This device is a party to
 * it, so the node answers with a verdict rather than the public bond quote.
 *
 * **As the buyer who signed it.** The node executes a dry run as the signers
 * who signed (`views::counted_signers`), and the buyer's key is nobody's the
 * caller holds — so their signature from the code rides in `signatures` at
 * their index (`offerEnvelope`), where the node verifies it over this very
 * envelope. This device's own slot is left empty: its key is the caller's,
 * and counts as such.
 */
export async function checkOffer(v: VerifiedOffer): Promise<{ ok: boolean; code?: string; booked?: api.BookedView }> {
    const secret = heldSecretOfParty(v.me);
    if (!secret) return { ok: true };
    try {
        return await api.checkTx(get(activeBase), offerEnvelope(v, derivePublicKey(secret), []));
    } catch {
        return { ok: true };
    }
}

/**
 * Co-sign a scanned code and submit both signatures in one envelope.
 *
 * The digest is computed again here rather than read off the verified code:
 * `verifyOffer` ran on this device, but signing reads the envelope one more
 * time so nothing between the two steps can substitute what is signed.
 */
export async function acceptOffer(v: VerifiedOffer): Promise<boolean> {
    const t = get(_);
    const secret = heldSecretOfParty(v.me);
    if (!secret) {
        errorStore.pushError(
            t('requests.cannotSign', {
                default: 'None of the required signatures can be produced on this device.',
            }),
        );
        return false;
    }
    const base = get(activeBase);
    try {
        const chk = await checkOffer(v);
        if (chk.ok === false) throw new api.TxRejectedError(chk.code ?? 'ET-UNKNOWN');
        const digest = digestFor(v.tx, v.offer.nonce, v.offer.notAfterEpoch);
        if (toHex(digest) !== v.digestHex) throw new SigningRefused('mismatch');
        const res = await api.submitTx(base, offerEnvelope(v, derivePublicKey(secret), signDigest(digest, secret)));
        if (!res.queued && res.refused !== INGRESS_DUPLICATE) {
            errorStore.pushError(notQueuedMessage(res.refused));
            return false;
        }
        if (res.hash) void watchOutcome(res.hash);
        dropScannedOffer(v.digestHex);
        refreshSoon();
        return true;
    } catch (e) {
        if (e instanceof api.TxRejectedError) {
            errorStore.pushError(rejectionMessage(e.code));
        } else {
            transportError(e);
        }
        return false;
    }
}

// ------------------------------------------------ codes the ledger decided --

/** The last sweep, so a poll every second asks the nodes every ten. */
let lastSettle = 0;
let settling = false;

/**
 * **Retire the codes this device showed once their trade is decided.** A
 * code is a purchase the buyer signed and the seller completes on their own
 * device, so the node never told this one anything: the code stayed under
 * "Codes you have shown" after the trade sat in the history. Each open code's
 * digest — the one its buyer signed, which the node keys the outcome on —
 * is asked of every node this device reads from, and a decided answer
 * retires the code and says so: signed and in the history, or refused by
 * the ledger with its reason. "unknown" from a node that forgot (its window
 * is bounded and in memory) is not a decision, so the next node is asked.
 */
export async function settleOpenOffers(nameOf: (seller: api.Party) => string, now = Date.now()): Promise<void> {
    if (settling || now - lastSettle < 10_000 || get(myOffers).length === 0) return;
    settling = true;
    lastSettle = now;
    try {
        const out = get(distrustedNodes).map((d) => d.url);
        const bases = [get(activeBase), ...get(networkNodes)].filter((b, i, all) => !!b && !out.includes(b) && all.indexOf(b) === i);
        const answers = new Map<string, OfferOutcome>();
        const ask = async (digestHex: string): Promise<OfferOutcome | undefined> => {
            for (const base of bases) {
                try {
                    const o = (await api.txOutcome(base, digestHex)) as OfferOutcome;
                    if (o.status === 'ok' || o.status === 'rejected') return o;
                } catch {
                    // A node that does not answer is not a decision either.
                }
            }
            return undefined;
        };
        for (const o of get(myOffers)) {
            const digest = offerDigestHex(o);
            if (digest && !answers.has(digest)) {
                const a = await ask(digest);
                if (a) answers.set(digest, a);
            }
        }
        for (const { offer, outcome } of settledOffers(get(myOffers), (d) => answers.get(d))) {
            forgetOffer(offer.payload);
            const seller = nameOf(offer.seller);
            const amount = formatNumber(offer.amount);
            if (outcome.status === 'ok') {
                errorStore.pushError(
                    get(_)('offers.signed', {
                        values: { seller, amount },
                        default: `${seller} signed your purchase of ${amount}: it is in your history now.`,
                    }),
                    'warning',
                );
            } else {
                const reason = rejectionMessage((outcome.status === 'rejected' && outcome.code) || 'ET-UNKNOWN');
                errorStore.pushError(
                    get(_)('offers.refused', {
                        values: { seller, amount, reason },
                        default: `${seller} signed your purchase of ${amount}, but the ledger refused it: ${reason}`,
                    }),
                );
            }
        }
        if (answers.size > 0) refreshSoon();
    } finally {
        settling = false;
    }
}

// ------------------------------------------ a purchase signed offline ------

/**
 * **What a seller's device decides before signing a code with no node to
 * send it to** (`cosigned.ts::holdRefusal`), read off what it holds: the
 * account the buyer's key maps to in the record of accounts the validators
 * named (`named.ts`), the clock against the window, the terms and the
 * statuses as last read, and the ceiling on one buyer the member wrote
 * themselves, if they did (`policy.ts::AcceptancePolicy.offlineMax`).
 * Exported for the card, which says why before the member taps.
 */
export function offlineHoldRefusal(v: VerifiedOffer, now = Date.now()): HoldRefusal | null {
    return offlineReading(v, now).refusal;
}

/**
 * **What a seller's device reads off a buyer's code with no node answering**
 * (`ScannedOfferCard`): the account the buyer is — the one its pass names,
 * where validators holding more than a third of the power signed it
 * (`pass.ts::standOnPass`), or else the one the validators named to this
 * device (`named.ts`); whether this device stands on the pass, and why not;
 * how much of the purchase it expects covered, minor units — the stretch the
 * buyer signed from the pass's top and past what this device already signed
 * under that pass for other purchases, to its ceiling (`pass.ts::claimable`),
 * nothing without a pass it stands on; the last epoch that holds in; and
 * whether it signs — never a purchase it signed already (`held`).
 */
export interface OfflineReading {
    buyer: number | null;
    pass: Pass | null;
    doubt: PassDoubt | null;
    room: number;
    coverUntil: number | null;
    refusal: HoldRefusal | null;
    /** The seller holds no pass of its own still good, so nothing on this
     *  device says its account is not waiting to be retired: it signs all
     *  the same, and the card says so. */
    sellerUnchecked: boolean;
}

export function offlineReading(v: VerifiedOffer, now = Date.now()): OfflineReading {
    const view = get(networkView);
    const epochNow = view ? estimatedEpoch(view, now) : null;
    const chain = signingChainIdOrNull();
    const terms = v.offer.offline ?? null;
    const stand = standOnPass(v.offer.pass, {
        chainId: chain ?? '',
        buyerKeyHex: v.offer.buyerKeyHex,
        passEpoch: terms?.passEpoch ?? null,
        epochNow,
        set: chain ? (usableSet(chain)?.set ?? null) : null,
    });
    // A stranger is placed by a pass this device stands on, and by nothing
    // less: otherwise only by the record of accounts the validators named.
    const named = namedByKey(v.offer.buyerKeyHex);
    const buyer = (stand.ok ? stand.pass.member : null) ?? named?.member ?? null;
    const me = api.partyMember(v.me) ?? get(currentActorId);
    const mine = get(myMember);
    const buyerRow = buyer !== null ? get(membersList).find((m) => m.id === buyer) : undefined;
    const waiting = get(waitingPurchases);
    // What this device signed under the pass already, this very purchase
    // left out: a code read again is not counted against itself.
    const room =
        stand.ok && terms && buyer !== null ? claimable(stand.pass, terms, signedUnderPass(waiting, buyer, terms.passEpoch, v.digestHex)) : 0;
    const refusal = holdRefusal({
        digestHex: v.digestHex,
        buyer,
        seller: me,
        amount: v.offer.amount,
        maturityEpochs: v.offer.maturityEpochs,
        arb: v.offer.arb,
        notAfterEpoch: v.offer.notAfterEpoch,
        epochNow: view ? estimatedEpoch(view, now) : null,
        terms: { dust: view?.dust ?? 0.01, minMaturity: view?.min_maturity_epochs ?? 1 },
        sellerStatus: mine && mine.id === me ? mine.status : undefined,
        buyerStatus: buyerRow?.status,
        waiting,
        ceiling: get(acceptancePolicy).offlineMax,
        offline: terms,
        sellerRetiring: get(keptPass)?.refusal === 'empty',
    });
    return {
        buyer,
        pass: stand.ok ? stand.pass : null,
        doubt: stand.ok ? null : stand.doubt,
        room,
        coverUntil: stand.ok ? coverUntilOf(stand.pass, coverWindowOf(chain)) : null,
        refusal,
        sellerUnchecked: terms !== null && usablePass(get(keptPass), epochNow) === null,
    };
}

/** The chain this device signs for, or null where it declares none. */
function signingChainIdOrNull(): string | null {
    try {
        return signingChainId();
    } catch {
        return null;
    }
}

/**
 * **How a seller's device expects a code it signs offline to be paid**, major
 * units: what the seller owes the buyer by IOU nets first, then the buyer's
 * negative debt, which this device does not see, so the cover is "up to" what
 * it reads off the pass (`OfflineReading.room`) and the IOU "at most" the
 * rest.
 */
export function sellerExpected(v: VerifiedOffer, reading: OfflineReading): ExpectedSplit {
    const me = api.partyMember(v.me) ?? get(currentActorId);
    const view = get(networkView);
    const owed = me !== null && reading.buyer !== null ? totalOwed(owedTo(get(contractsList), me, reading.buyer)) : 0;
    const line = paymentLine({
        amount: v.offer.amount,
        owedByIou: owed,
        balance: null,
        capacity: reading.room / MINOR,
        rounded: false,
        maturityEpochs: v.offer.maturityEpochs,
        coverHorizon: view?.cover_horizon_epochs,
        dust: view?.dust ?? 0,
    });
    return {
        covered: line.covered ?? 0,
        iou: line.iou ?? 0,
        passEpoch: reading.pass?.readEpoch ?? null,
        coverUntil: reading.coverUntil,
    };
}

/** A refusal to sign offline, in words. */
export function holdRefusalMessage(r: HoldRefusal): string {
    const t = get(_);
    switch (r.kind) {
        case 'held':
            return t('offers.offlineHeld', {
                default: 'You signed this purchase already: it waits on this device, under Transactions, until the ledger books it or you dismiss it.',
            });
        case 'unnamed':
            return t('offers.offlineUnnamed', {
                default:
                    'No node is answering, and this buyer shows no pass this device can count on and is not an account the validators named to it, so it cannot be signed offline. Sign it once a node answers.',
            });
        case 'expired':
            return t('offers.expired', { default: 'This code has expired. Ask the buyer for a new one.' });
        case 'ledger':
            return rejectionMessage(r.code);
        case 'retiring':
            return t('offers.offlineRetiring', {
                default:
                    'The validators found your account holding nothing, and it waits to be retired: if it is retired before this purchase reaches the ledger, the ledger refuses it. Sign it once a node answers.',
            });
        case 'ceiling': {
            const ceiling = formatNumber(r.ceiling);
            const total = formatNumber(r.total);
            return t('offers.offlineCeiling', {
                values: { ceiling, total },
                default: `While no node answers you accept at most ${ceiling} from one buyer, the figure you set under Limits in your acceptance rule, from My Wallet, and with this one their purchases waiting on this device come to ${total}. Nothing was signed.`,
            });
        }
    }
}

/**
 * **Co-sign a scanned code with no node to send it to**, and keep it. The
 * same intake and the same card as online; what differs is where the
 * envelope goes: nowhere yet. It is kept whole on this device
 * (`cosigned.ts::waitingPurchases`), shown under Transactions until the
 * ledger books it, and sent by `sendWaiting` once a node answers. The
 * signed code it returns is for the buyer, who may send it too.
 *
 * Refused, said, and nothing signed, on any `offlineHoldRefusal`. The digest
 * is computed again before the signature, as online.
 */
export function holdOffer(v: VerifiedOffer): WaitingPurchase | null {
    const t = get(_);
    const secret = heldSecretOfParty(v.me);
    if (!secret) {
        errorStore.pushError(t('requests.cannotSign', { default: 'None of the required signatures can be produced on this device.' }));
        return null;
    }
    try {
        const reading = offlineReading(v);
        if (reading.refusal) {
            errorStore.pushError(holdRefusalMessage(reading.refusal));
            return null;
        }
        const buyer = reading.buyer!;
        const digest = digestFor(v.tx, v.offer.nonce, v.offer.notAfterEpoch);
        if (toHex(digest) !== v.digestHex) throw new SigningRefused('mismatch');
        const myKey = derivePublicKey(secret);
        const signature = signDigest(digest, secret);
        const w: WaitingPurchase = {
            digestHex: v.digestHex,
            role: 'seller',
            counterparty: api.asMember(buyer),
            amount: v.offer.amount,
            maturityEpochs: v.offer.maturityEpochs,
            notAfterEpoch: v.offer.notAfterEpoch,
            createdSecs: Math.floor(Date.now() / 1000),
            envelope: offerEnvelope(v, myKey, signature),
            code: encodeSigned({ offer: v.offer, sellerKeyHex: bytesToHex(Uint8Array.from(myKey)), sellerSignature: signature }),
            ...(v.offer.offline ? { offline: v.offer.offline } : {}),
            ...(v.offer.offline ? { expected: sellerExpected(v, reading) } : {}),
        };
        keepWaiting(w);
        return w;
    } catch (e) {
        transportError(e);
        return null;
    }
}

/**
 * **The buyer takes the seller's signed code back** (`cosigned.ts::takeSignedCode`):
 * the code this device showed, now with the seller's signature, which this
 * device can send as well as the seller can. It moves from the codes shown
 * to the purchases waiting for the ledger, and goes at once if a node
 * answers. False, after saying why, when it is not that.
 */
export function takeSignedOffer(raw: string, nameOf: (p: api.Party) => string): boolean {
    const t = get(_);
    const chainId = chainIdOrReport();
    const filing = keyFilingNow();
    if (chainId === null || filing === null) return false;
    const r = takeSignedCode(raw, { chainId, myKeyHex: filing.key, shown: get(myOffers) });
    if (!r.ok) {
        errorStore.pushError(
            {
                unreadable: t('offers.signedUnreadable', { default: 'That is not a signed code.' }),
                chain: t('offers.chain', { default: 'This code was signed for a different network.' }),
                'not-mine': t('offers.signedNotMine', { default: 'This signed code is not for a purchase you made.' }),
                'unknown-code': t('offers.signedUnknown', {
                    default: 'This signed code completes none of the codes this device showed, so it is not kept.',
                }),
                signature: t('offers.signature', {
                    default: 'The signature on this code does not match what it says. Nothing was signed.',
                }),
            }[r.problem],
        );
        return false;
    }
    keepWaiting(buyerWaiting(r.signed, r.digestHex, raw, undefined, r.shown.expected));
    forgetOffer(r.shown.payload);
    errorStore.pushError(
        t('offers.signedTaken', {
            values: { seller: nameOf(r.signed.offer.seller) },
            default: `${nameOf(r.signed.offer.seller)} signed it. Whichever of you reaches a node first sends it; until the ledger books it, it waits under Transactions with how it is expected to be paid.`,
        }),
        'warning',
    );
    if (!get(offline)) void sendWaiting(nameOf, Date.now(), true);
    return true;
}

/** A window reaching past the node's own epoch and the longest window: a node
 *  behind the epoch of the buyer's pass, which catches up. */
const WINDOW_PAST_NODE = 'ET-TX-003';

/**
 * **Ask the ledger how it books `w` now, and say it**: a dry run of the very
 * envelope (`CheckResult.booked`), kept on the entry, and told once, with why
 * less is covered than expected where it is (`sendWaiting`). Nothing where
 * the node serves no figure; a dry run that does not answer is asked again
 * at the next send.
 */
async function sayHowBooked(w: WaitingPurchase, name: string, epoch: number | undefined): Promise<void> {
    const base = get(activeBase);
    let booked: api.BookedView | undefined;
    try {
        booked = (await api.checkTx(base, w.envelope)).booked;
    } catch {
        return;
    }
    if (!booked || ![booked.covered, booked.uncovered].every((x) => typeof x === 'number' && Number.isFinite(x) && x >= 0)) return;
    markWaiting(w.digestHex, { sentSplit: { covered: booked.covered, iou: booked.uncovered } });
    const t = get(_);
    const amount = formatNumber(w.amount);
    const covered = formatNumber(booked.covered);
    const iou = formatNumber(booked.uncovered);
    const lines = [
        w.role === 'buyer'
            ? t('cosigned.sentBuy', {
                  values: { name, amount, covered, iou },
                  default: `Your purchase of ${amount} from ${name} is on its way to the ledger, which books ${covered} of it covered by the community and ${iou} as an IOU you owe ${name}, as it reads it now.`,
              })
            : t('cosigned.sentSell', {
                  values: { name, amount, covered, iou },
                  default: `${name}'s purchase of ${amount} is on its way to the ledger, which books ${covered} of it covered by the community and ${iou} as an IOU you hold, as it reads it now.`,
              }),
    ];
    const paid = paidAtOncePhrase(w.role, paidAtOnce(w.amount, booked.covered, booked.uncovered), name, t);
    if (paid !== null) lines.push(paid);
    const expected = w.expected;
    // A difference under a minor unit is the rounding of the figures, not a different booking.
    if (expected && toMinorOf(booked.covered) < toMinorOf(expected.covered)) {
        const was = formatNumber(expected.covered);
        const late = expected.coverUntil !== null && epoch !== undefined && epoch > expected.coverUntil;
        lines.push(
            late
                ? t('cosigned.lessCoveredWindow', {
                      values: { expected: was, date: get(epochDate)(expected.coverUntil!) },
                      default: `When it was signed, ${was} was expected to be covered. It reaches the ledger after ${get(epochDate)(expected.coverUntil!)}, when the cover window of the pass it was signed under ended, and past it a purchase made with no node answering is an IOU.`,
                  })
                : t('cosigned.lessCoveredFirst', {
                      values: { expected: was },
                      default: `When it was signed, ${was} was expected to be covered. Purchases that reached the ledger before it drew on the same cover first, and what they left is the IOU.`,
                  }),
        );
    }
    errorStore.pushError(lines.join(' '), 'warning');
}

/**
 * **The part of a booked purchase paid at once**, said to the side `role`
 * signed: what the seller owed the buyer, then the buyer's negative debt, in
 * the order the ledger takes them (`edet_state::sale`). Null where the cover
 * and the IOU carry all of it.
 */
export function paidAtOncePhrase(
    role: 'buyer' | 'seller',
    paid: number,
    name: string,
    t: (key: string, opts?: { values?: Record<string, any>; default?: string }) => string,
): string | null {
    if (paid <= 0) return null;
    const figure = formatNumber(paid);
    return role === 'buyer'
        ? t('cosigned.sentPaidBuy', {
              values: { paid: figure, name },
              default: `The other ${figure} is paid at once, by what ${name} owes you first and then by your negative debt.`,
          })
        : t('cosigned.sentPaidSell', {
              values: { paid: figure, name },
              default: `The other ${figure} is paid at once, by what you owe ${name} first and then by ${name}'s negative debt.`,
          });
}

/** A figure in minor units, for a comparison that ignores rounding below one. */
function toMinorOf(x: number): number {
    return Math.round(x * MINOR);
}

let lastSend = 0;
let sendingWaiting = false;
/** When each kept purchase may be sent again, by digest. */
const sendAgainAt = new Map<string, number>();

/** What the nodes this device reads from say of a digest, asked of each until one decides. */
async function decidedOutcome(digestHex: string): Promise<OfferOutcome | undefined> {
    const out = get(distrustedNodes).map((d) => d.url);
    const bases = [get(activeBase), ...get(networkNodes)].filter((b, i, all) => !!b && !out.includes(b) && all.indexOf(b) === i);
    for (const base of bases) {
        try {
            const o = (await api.txOutcome(base, digestHex)) as OfferOutcome;
            if (o.status === 'ok' || o.status === 'rejected') return o;
        } catch {
            // A node that does not answer is not a decision.
        }
    }
    return undefined;
}

/**
 * **Send what was signed while no node answered, once one does**, and
 * retire it when the ledger has decided. Asked after every poll, every ten
 * seconds at most (`force` for a purchase just taken). For each purchase on
 * the list, the nodes are asked first what became of its digest: the other
 * party may have sent it already. Booked: it leaves the list and the member
 * is told, as a code's trade is (`settleOpenOffers`). Refused: it stays,
 * marked with the reason, until dismissed. Unknown: it is sent. A node that
 * holds it already (`INGRESS_DUPLICATE`) is on its way, and the next round
 * reads its outcome; a refusal that lifts by itself is sent again later; a
 * window the ledger has closed marks it expired, never dropped.
 *
 * **Before it is sent the first time, the ledger is asked how it books it**
 * (a dry run of the very envelope, `CheckResult.booked`), and the member is
 * told: the covered part and the IOU as it reads them then, and where less is
 * covered than this device expected when it signed (`ExpectedSplit`), why,
 * blaming nobody: the cover window of the pass had passed, or purchases that
 * reached the ledger first drew on the same cover. A refusal the ledger
 * lifts by itself for the seller — its bond budget, `BILLED_TO_COSIGNER_CODES`
 * — is said once and sent again; a node behind the pass's epoch, which reads
 * the window as reaching too far (`ET-TX-003`), is asked again later.
 *
 * It rides the poll and nothing else: a device whose page is asleep — a tab
 * closed, a handset in Doze between wake-ups (`background.ts`) — sends when
 * the poll runs again, and the other party's device, awake sooner, may send
 * first. Nothing here keeps a device awake to send.
 */
export async function sendWaiting(nameOf: (p: api.Party) => string, now = Date.now(), force = false): Promise<void> {
    if (sendingWaiting || (!force && now - lastSend < 10_000) || get(offline)) return;
    const list = get(waitingPurchases).filter((w) => w.refused === undefined && w.expired !== true);
    const base = get(activeBase);
    if (list.length === 0 || !base) return;
    sendingWaiting = true;
    lastSend = now;
    const t = get(_);
    try {
        const epoch = get(networkView)?.epoch;
        for (const w of list) {
            const outcome = await decidedOutcome(w.digestHex);
            const name = nameOf(w.counterparty);
            const amount = formatNumber(w.amount);
            if (outcome?.status === 'ok') {
                dropWaiting(w.digestHex);
                errorStore.pushError(
                    w.role === 'buyer'
                        ? t('offers.signed', { values: { seller: name, amount }, default: `${name} signed your purchase of ${amount}: it is in your history now.` })
                        : t('cosigned.sold', { values: { buyer: name, amount }, default: `${name}'s purchase of ${amount} is on the ledger: it is in your history now.` }),
                    'warning',
                );
                continue;
            }
            if (outcome?.status === 'rejected') {
                const code = outcome.code ?? 'ET-UNKNOWN';
                markWaiting(w.digestHex, { refused: code });
                if (code !== ENVELOPE_REPLAY) {
                    const reason = rejectionMessage(code);
                    errorStore.pushError(
                        w.role === 'buyer'
                            ? t('offers.refused', {
                                  values: { seller: name, amount, reason },
                                  default: `${name} signed your purchase of ${amount}, but the ledger refused it: ${reason}`,
                              })
                            : t('cosigned.soldRefused', {
                                  values: { buyer: name, amount, reason },
                                  default: `The ledger refused ${name}'s purchase of ${amount}: ${reason}`,
                              }),
                    );
                }
                continue;
            }
            if (epoch !== undefined && w.notAfterEpoch < epoch) {
                markWaiting(w.digestHex, { expired: true });
                continue;
            }
            if (!force && (sendAgainAt.get(w.digestHex) ?? 0) > now) continue;
            if (w.sentSplit === undefined) await sayHowBooked(w, name, epoch);
            try {
                const r = await api.submitTx(base, w.envelope);
                if (r.queued || r.refused === INGRESS_DUPLICATE) {
                    sendAgainAt.set(w.digestHex, now + 30_000);
                } else if (r.refused === ENVELOPE_EXPIRED) {
                    markWaiting(w.digestHex, { expired: true });
                } else if (r.refused && BILLED_TO_COSIGNER_CODES.includes(r.refused)) {
                    sendAgainAt.set(w.digestHex, now + 60_000);
                    if (w.later !== r.refused) {
                        markWaiting(w.digestHex, { later: r.refused });
                        const reason = rejectionMessage(r.refused);
                        errorStore.pushError(
                            t('cosigned.later', {
                                values: { name, amount, reason },
                                default: `The ledger cannot take the purchase of ${amount} with ${name} yet: ${reason} This device sends it again by itself.`,
                            }),
                            'warning',
                        );
                    }
                } else if (r.refused && (INGRESS_LATER.includes(r.refused) || r.refused === WINDOW_PAST_NODE)) {
                    sendAgainAt.set(w.digestHex, now + 60_000);
                } else {
                    markWaiting(w.digestHex, { refused: r.refused ?? 'ET-UNKNOWN' });
                }
            } catch {
                // No answer: the next round sends it again.
            }
        }
        refreshSoon();
    } finally {
        sendingWaiting = false;
    }
}
