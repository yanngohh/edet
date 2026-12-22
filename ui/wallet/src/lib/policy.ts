/**
 * The wallet's acceptance rule — the client policy the paper leaves to the
 * client (§ Implementation): a purchase the community covers whole is signed
 * automatically up to `maxAmount` where the buyer scores at or below
 * `accept`, held for the member above it, and never declined on the score,
 * since it leaves the seller nothing to lose; one that would leave the seller
 * an IOU is held for the member in the Requests inbox, and declined
 * automatically where the buyer scores at or above `reject`. **A buyer in
 * default is signed nothing**: a covered purchase is held and an IOU declined
 * whatever the score, and a name on the trusted list is held
 * (`autosign.ts::judgeEntry`).
 *
 * The thresholds live on this device only. They are policy, not ledger
 * state: no one else can read or enforce them, and the signature they
 * produce is made here, by the secret in this device's vault. They are not
 * part of the encrypted identity backup (which carries only what cannot be
 * recreated).
 *
 * **A rule is the acting identity's, not the device's**: filed under the
 * member number, the public key this device acts with for it and the chain it
 * declares (`filing.ts`), one rule per identity, so an identity reads the rule
 * it wrote and no other. One with nothing filed under it, and an actor this
 * device cannot attribute (no secret held for it, no chain declared), reads
 * `DEFAULT_POLICY`, the rule off; nothing is written for the latter. A
 * consent written behind a fresh proof (`guarded.ts::savePolicy`) is not
 * another identity's standing consent.
 */

import { get, writable } from 'svelte/store';

import { actingFiling, filedUnder, filingNow, fileUnder, type Filing } from './filing';

const KEY = 'edet-acceptance-policy';

export interface AcceptancePolicy {
    /** Master switch: with it off, every request waits for a human. */
    auto: boolean;
    /** R ≤ accept → a purchase the community covers whole is signed
     *  automatically; above it, it waits for the member. */
    accept: number;
    /** R ≥ reject → a purchase that would leave an IOU is declined
     *  automatically. A covered one is never declined on the score. */
    reject: number;
    /**
     * Largest amount this device will sign without being asked. A request
     * above it is HELD, whatever it scores.
     *
     * Cover says who bears a default; it says nothing about the size of what
     * is being granted. Without a ceiling the only bound on an automatic
     * signature would be the counterparty's own ledger capacity — so a wallet
     * could extend its whole willingness to one buyer in a single request
     * that the member never saw.
     */
    maxAmount: number;
    /**
     * **The longest term this device signs without asking**, in epochs, or
     * null for the default: three of the chain's terms (`DEFAULT_TERMS`,
     * ninety days at genesis), read off `/params`' `min_maturity_epochs`
     * when a request is judged, so the default follows the chain it is on. A
     * request past it is LEFT for the member, never declined: the term is no
     * evidence against the buyer.
     *
     * Why a seller has a lever on time at all: the BUYER chooses the term, and
     * what the community covers pays the seller at once whatever it is. But a
     * long term locks the community's cover for as long as it runs, and the
     * cover horizon is the community's bound, not this member's. Editable from one term to the cover horizon (`termCeiling`
     * clamps to both).
     */
    maxTermEpochs: number | null;
    /**
     * Keep applying the rule while the app is in the background.
     *
     * The rule signs in the WebView, with the secret this device holds, so it
     * decides for exactly as long as that page is running. On Android the
     * platform pauses a backgrounded WebView, and on the desktop closing the
     * window ends the process; with this on, the client re-resumes the page
     * behind a foreground service (Android) and hides to the tray instead of
     * closing (desktop). It never reaches past the app: a killed process, a
     * locked vault or a device that is off signs nothing, whatever this says.
     *
     * Separate from `auto` because it is a separate decision — one about how
     * much of the device's battery and attention the rule may take — and it
     * has no meaning without `auto`, which is why `armed()` reads both.
     */
    background: boolean;
    /**
     * **Members whose purchases are signed on their name, not their score**,
     * each up to an amount. A regular customer whom the community has not yet
     * backed scores at the ceiling for as long as nobody has carried them —
     * which is exactly the customer a stallholder already trusts. The rule
     * cannot say that; this list can. It reaches no further than the rule's
     * other guards: the ledger's own rejection still wins, the debtor side is
     * never signed, a request carrying a panel still waits, and so does one
     * whose term is past the cover horizon or the longest term the rule
     * signs (`maxTermEpochs`), and one from a name in default: a default
     * suspends the name and does not delete it. It is the one path that signs a
     * claim the buyer's capacity does not cover whole: the ceiling says how
     * much of this person's default the member carries alone, where a score
     * says nothing about who bears it.
     */
    trusted: TrustedMember[];
    /**
     * **The most this device accepts from one buyer while no node answers**,
     * a figure the member wrote themselves, or null for none. There is no
     * default: offline as online, a purchase is paid as the ledger finds the
     * buyer when it orders it — their negative debt first, then the community
     * as far as it covers them — and what that leaves is an IOU the seller
     * holds alone, so the wallet has no figure of its own to stand in for it. Written, it bounds what one buyer's purchases waiting on this
     * device come to, the one being signed included, for every buyer. It is
     * read when the member signs, never by the rule, which signs nothing
     * offline.
     */
    offlineMax: number | null;
}

export interface TrustedMember {
    member: number;
    /**
     * The most they may OWE this member for a request to be signed without
     * asking: what they already owe on the ledger, plus what this device has
     * signed them that the ledger does not show yet, plus the request. A
     * ceiling per request would be no ceiling at all — ten requests under it
     * are ten times it, and ten in one poll are ten times it too
     * (`autosign.ts::granted`).
     */
    maxAmount: number;
}

/**
 * The paper's thresholds: a covered purchase from a buyer scoring R ≤ 0.40
 * is signed, one above it held; an IOU from a buyer scoring R ≥ 0.80 is
 * declined, one under it held.
 *
 * `auto` is OFF. Automation signs financial obligations on the member's
 * behalf, and that is a decision to make rather than one to discover having
 * been made: on-by-default meant a wallet began signing the moment it was
 * created, before its owner had seen a single request. `maxAmount` is 0 until
 * the member sets one, which the acceptance engine reads as "nothing" rather
 * than "no limit" — the safe direction for an unset value. `background` is OFF
 * for the same reason and one of its own: it spends the device's battery and
 * puts a permanent notification in the member's shade, and neither is
 * something to discover having been chosen.
 */
export const DEFAULT_POLICY: AcceptancePolicy = {
    auto: false,
    accept: 0.4,
    reject: 0.8,
    maxAmount: 0,
    maxTermEpochs: null,
    background: false,
    trusted: [],
    offlineMax: null,
};

/** The default longest term, in the chain's terms: three, ninety days at
 *  genesis. */
export const DEFAULT_TERMS = 3;

/**
 * **The longest term the rule signs, in epochs**, under `p`: the member's own
 * where they set one, three of the chain's terms where they did not, and
 * either held inside one term and the cover horizon — below a term no
 * purchase that books anything could be signed, past the horizon the
 * community covers nothing anyway. Null where the chain's term is not known
 * and the member set nothing: a ceiling this device cannot compute is a term
 * it cannot check.
 */
export function termCeiling(
    p: Pick<AcceptancePolicy, 'maxTermEpochs'>,
    chainTerm: number | null | undefined,
    horizon: number | null | undefined,
): number | null {
    const term = typeof chainTerm === 'number' && Number.isFinite(chainTerm) && chainTerm > 0 ? chainTerm : null;
    const own = p.maxTermEpochs;
    let ceiling = own !== null ? own : term === null ? null : DEFAULT_TERMS * term;
    if (ceiling === null) return null;
    if (term !== null) ceiling = Math.max(term, ceiling);
    if (typeof horizon === 'number' && Number.isFinite(horizon)) ceiling = Math.min(horizon, ceiling);
    return ceiling;
}

/** Clamp to a rule that is meaningful: 0 ≤ accept ≤ reject ≤ 1. The two
 *  thresholds read one score for two kinds of request, and the screen draws
 *  them on one bar, so they keep their order; a collapsed pair is allowed
 *  apart by one slider step on the screen. */
export function normalizePolicy(p: Partial<AcceptancePolicy> | null | undefined): AcceptancePolicy {
    const num = (v: unknown, fallback: number): number =>
        typeof v === 'number' && Number.isFinite(v) ? Math.min(1, Math.max(0, v)) : fallback;
    let accept = num(p?.accept, DEFAULT_POLICY.accept);
    let reject = num(p?.reject, DEFAULT_POLICY.reject);
    if (accept > reject) [accept, reject] = [reject, accept];
    // `auto` and `maxAmount` both fall back to their DEFAULT when absent or
    // malformed, rather than to the permissive reading. A stored policy from
    // an older build has neither field, and inheriting "on, unlimited" from
    // silence is exactly the failure this pair exists to prevent.
    const auto = p?.auto === true;
    // Same reading, for the same reason: a stored policy written before this
    // field existed must not inherit "and keep running in the background"
    // from its silence.
    const background = p?.background === true;
    const maxAmount =
        typeof p?.maxAmount === 'number' && Number.isFinite(p.maxAmount) && p.maxAmount >= 0
            ? p.maxAmount
            : DEFAULT_POLICY.maxAmount;
    // A term ceiling read from storage is a whole number of epochs above zero
    // or it is the default: a malformed one never reads as "no ceiling".
    const maxTermEpochs =
        typeof p?.maxTermEpochs === 'number' && Number.isInteger(p.maxTermEpochs) && p.maxTermEpochs > 0
            ? p.maxTermEpochs
            : DEFAULT_POLICY.maxTermEpochs;
    // A list read from storage is checked entry by entry: a malformed one
    // is dropped, never read as "everything" or "unlimited".
    const trusted: TrustedMember[] = Array.isArray(p?.trusted)
        ? p!.trusted!.filter(
              (t): t is TrustedMember =>
                  !!t &&
                  typeof t.member === 'number' &&
                  Number.isInteger(t.member) &&
                  t.member >= 0 &&
                  typeof t.maxAmount === 'number' &&
                  Number.isFinite(t.maxAmount) &&
                  t.maxAmount >= 0,
          )
        : [];
    // An offline ceiling read from storage is an amount, or none, which is
    // the default.
    const offlineMax =
        typeof p?.offlineMax === 'number' && Number.isFinite(p.offlineMax) && p.offlineMax >= 0
            ? p.offlineMax
            : DEFAULT_POLICY.offlineMax;
    return { auto, accept, reject, maxAmount, maxTermEpochs, background, trusted, offlineMax };
}

/**
 * The ceiling a trusted member's request may reach without being asked, or
 * null when they are not on the list. A member listed twice is read at the
 * higher ceiling — the member meant to trust them, and the only question is
 * how far.
 */
export function trustedCeiling(p: AcceptancePolicy, member: number): number | null {
    let best: number | null = null;
    for (const t of p.trusted) {
        if (t.member === member && (best === null || t.maxAmount > best)) best = t.maxAmount;
    }
    return best;
}

function load(filing: Filing | null): AcceptancePolicy {
    const filed = filedUnder(KEY, filing);
    return filed === undefined ? { ...DEFAULT_POLICY } : normalizePolicy(filed as Partial<AcceptancePolicy>);
}

/** The acting identity's rule: it follows the actor, the secrets this device
 *  holds and the chain it declares (`filing.ts::actingFiling`). */
export const acceptancePolicy = writable<AcceptancePolicy>({ ...DEFAULT_POLICY }, (set) =>
    actingFiling().subscribe((filing) => set(load(filing))),
);

/**
 * Persist a new rule (normalized) for the acting identity. The screen writes
 * through `guarded.ts::savePolicy`, which asks a fresh proof first. With no
 * identity to file it under, nothing is written and the rule stays the
 * default.
 */
export function setPolicy(p: Partial<AcceptancePolicy>): AcceptancePolicy {
    const filing = filingNow();
    if (filing === null) return get(acceptancePolicy);
    const next = normalizePolicy(p);
    fileUnder(KEY, filing, next);
    acceptancePolicy.set(next);
    return next;
}

export type Band = 'accept' | 'hold' | 'reject';

/**
 * Which band a score falls in. Both comparisons are inclusive, so a score
 * exactly on a threshold maps to the named decision rather than silently
 * landing in the hold band. What each band does depends on the request
 * (`autosign.ts::judgeEntry`): the accept band signs only a purchase the
 * community covers whole, and the reject band declines only an IOU.
 */
export function classify(r: number, p: AcceptancePolicy): Band {
    if (r <= p.accept) return 'accept';
    if (r >= p.reject) return 'reject';
    return 'hold';
}

type Translate = (key: string, opts?: { values?: Record<string, any>; default?: string }) => string;

/**
 * **The rule in one line, as My Wallet states it.** The cap is half of what
 * the rule signs: the engine holds every purchase above it, and reads 0 as
 * "nothing" rather than "no limit" (`DEFAULT_POLICY`). A line that gave the
 * cover alone would promise that a rule left at 0 signs what is covered, and
 * it signs nothing at all. `capLabel` is the rule page's own name for the
 * cap, so the line points at the field that changes it.
 */
export function ruleLine(p: AcceptancePolicy, t: Translate, fmt: (n: number, decimals?: number) => string, capLabel: string): string {
    const accept = Math.round(p.accept * 100);
    const reject = Math.round(p.reject * 100);
    if (!p.auto) {
        return t('myWallet.ruleOff', { default: 'Acceptance rule off: every incoming request waits for your signature.' });
    }
    if (p.maxAmount > 0) {
        const max = fmt(p.maxAmount, 2);
        return t('myWallet.ruleOn', {
            values: { max, accept, reject },
            default: `Acceptance rule: purchases up to ${max} that the community covers whole are signed for you where the buyer scores at or below ${accept}% risk, and wait for you above it; one that would leave you an IOU waits for you, or is declined if the buyer scores at or above ${reject}%.`,
        });
    }
    return t('myWallet.ruleOnNoCap', {
        values: { cap: capLabel, reject },
        default: `Acceptance rule: “${capLabel}” is 0, so no purchase is signed for you; one that would leave you an IOU is declined if the buyer scores at or above ${reject}% risk, and the rest waits for you.`,
    });
}
