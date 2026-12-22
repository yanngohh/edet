/**
 * The acceptance engine: the wallet applying its own rule to the requests
 * waiting on it, so that trading at volume does not mean moderating every
 * transaction by hand.
 *
 * What it will act on, and nothing else: a purchase in which THIS member is
 * the SELLER. A purchase pays the seller at once — from what nets, from the
 * buyer's balance, and from the community's cover as far as the buyer's
 * capacity reaches — and only what is left past all three is an IOU the
 * seller holds alone, the one part of a purchase that grants credit.
 * Anything that changes who someone is or what the community's rules are — key
 * rotations, guardian changes, governance, arbitration — is never signed by a
 * machine, whatever it scores. Arbitration in both senses: an attestation, and
 * a purchase that CARRIES a panel. **The one sale that only nets which it
 * signs is the DEBTOR's side of a repayment** (`repaysMyDebt`): a creditor
 * buying from this member, term-less, what the ledger will read as a free
 * repayment of the IOUs this member owes them. It grants no credit and can
 * only discharge — a term-less sale that would book anything is refused
 * (`sale::sale`, `ET-CTR-009`) — so this member loses nothing by it: their
 * own debt shrinks. Any other sale that only nets is held: a part payment
 * under the installment floor is an ordinary, bonded sale that could bill this
 * member. The CREDITOR's side of a repayment — this member buying back, or a
 * repayment the debtor opened — is never signed by machine: whether the
 * delivery it records was made is the creditor's to say. Nothing marks a
 * repayment — the ledger reads it off the book (`lib/repay.ts`) — so the rule
 * reads the seller's own book the same way, and a request it cannot read that
 * book for is held. An award is paid by the seller to the buyer, so the panel
 * on a purchase is the buyer's remedy against the seller, and the ledger
 * refuses only a panel that seats a party — a buyer may name their own
 * accomplices with a quorum of one. A bench the member never read is a bench
 * they never chose, so such a request waits for them (`carriesArbitration`).
 * Nor is a request that would make THIS member the buyer: taking on debt is
 * always a decision its owner makes. Nor one whose term is past the cover
 * horizon: the community covers none of it, so whatever the buyer's balance
 * does not pay is this member's IOU alone, and the score says nothing about
 * the term. Nor one whose term is past the member's own longest term
 * (`policy.ts::termCeiling`, three of the chain's terms unless they chose
 * otherwise): the buyer chooses the term, and a long one locks the
 * community's cover for as long as it runs, so it waits for the seller to
 * read — left, never declined. Nor, on the score, one larger than the buyer's capacity covers:
 * the part above it is this member's IOU just the same. A trusted member's
 * purchase is the one exception, because the list names how much of that
 * person's IOUs the member carries alone.
 *
 * **A buyer in default is signed nothing**, whatever it scores and whoever
 * names it: an open default above dust is a debt it left unpaid, the score has
 * no term for one (`crates/kernel/src/risk.rs`), and a buyer with standing
 * elsewhere can score low beside it. A purchase the community covers whole is
 * HELD, never declined, since it still leaves this member nothing to lose; one
 * that would leave an IOU is declined, as one at the decline threshold is; and
 * a name on the trusted list is held, since a default suspends the name and
 * does not delete it. The repayment lane, where this member is the debtor, is
 * read before it and is untouched.
 *
 * **A payment arriving through a corridor is a sale of this member's**, the
 * corridor row the BUYER (`corridor.ts::mirrorSale`): the node opens a mirror of
 * the partner's send for the beneficiary to sign, and it is judged as any
 * request is, on the row's standing (exact, since a corridor row is served
 * unsealed), with the same ceiling, trusted names and term rules. A row nobody
 * has backed is a cold start like any, and is left for the member. The row is
 * the entry's opener, the node's word, so a reading in which that member is
 * not the corridor to the partner named holds the request (`corridor`).
 * **What it pays here is the partner's amount at this ledger's rate**, and the
 * rule signs only where the entry's figure is the one the rate gives
 * (`corridor.ts::mirrorPaid`) and the validators confirmed the corridors that
 * rate is read off (`confirm.ts`, `corridors`): a figure that differs is a
 * contradiction, neither signed nor declined, and an unread or unconfirmed
 * rate is left for the member.
 *
 * Before any automatic signature the entry is dry-run against current state;
 * a request the ledger would reject is left alone for the member to see. So
 * is a stranger's first purchase: a member with no settled history scores at
 * the ceiling because nothing is known about them, and there is no trial tier
 * to route them into — an IOU on a first trade is the ordinary way anybody
 * starts (§Recourse), and it is a decision its seller makes, so it is held
 * rather than auto-declined.
 *
 * This runs on this device, while the app is RUNNING and the vault unlocked —
 * in front of the member or behind, with background mode on
 * (`lib/background.ts`) — and the secret never leaves it, so nothing can sign on
 * the member's behalf once the app is closed.
 */

import { get, writable } from 'svelte/store';

import { poolDeadlinesMissed, type BookedView, type ContractView, type MemberDetail, type NetworkView, type ParamsView, type PendingEntryView, type SeedMemberView } from './api';
import { currentActorId, holdsSecret } from './actors';
import { actingFiling, filingOf, sameFiling, type Filing } from './filing';
import { contractsList, corridorsList, firstLoadDone, membersList, myMember, networkNodes, networkView, nodeUp, paramsView, pendingView, POLL_MS, readingStartedAt, SIDELINE_FIRST_MS } from './node';
import { confirmPublic } from './confirm';
import { corroborate } from './corroborate';
import { acceptancePolicy, classify, termCeiling, trustedCeiling, type AcceptancePolicy, type Band } from './policy';
import { subjectiveRisk, subjectivePricing, type SubjectivePricing } from './pricing';
import { conservativeInputs, memberRisk, riskK, vBase, type RiskInputs } from './risk';
import { riskLabel, type RiskLabel } from './riskLabel';
import { inDefaultOf, storedInDefault, type InDefault } from './inDefault';
import { checkPending, declinePending, outcomeOf, pendingCoverage, signPending } from './submit';
import { notifySigned } from './background';
import { lineLeftUnpaid, type LeftUnpaid } from './due';
import { isRepayment, netsEntirely, owedTo, totalOwed } from './repay';
import { paymentLine } from './trade';
import { entryTrade, isMirror, mirrorPaid, type Mine } from './corridor';
import { NOT_AFTER_WINDOW_EPOCHS, windowTooLong } from './txdigest';
import { lsGet, lsSet } from '../common/safeStorage';

/** One automatic decision, for the inbox's "handled for you" list. */
export interface AutoDecision {
    digest: string;
    band: Exclude<Band, 'hold'>;
    risk: number;
    /** The party whose risk was scored (the one taking on the debt); for a
     *  repayment, the creditor it repays. */
    debtor: number;
    /** Signed as the debtor's side of a repayment, which scores nobody. */
    repayment?: boolean;
    /** Signed because the community covers the whole purchase and the buyer
     *  scored inside the accept band. */
    covered?: boolean;
    /** What the inbox shows in place of `risk` where it is the ceiling for
     *  a reason (`lib/riskLabel.ts`), read off the row decided on. Absent on
     *  a decision recorded without one: its figure is shown. */
    label?: RiskLabel;
    /** What the sale it signed left owed to the community, as the request's
     *  card would have said it (`signedLeftUnpaid`). Absent where it left
     *  nothing, where it could not be known exactly, and on a decision
     *  recorded without it. */
    unpaid?: LeftUnpaid;
    /** What the record line says of the buyer's open default
     *  (`lib/inDefault.ts`), read as it was decided. Absent where the buyer
     *  carried none, and on a decision recorded without it. */
    inDefault?: InDefault;
    tx: Record<string, any>;
    /** When this device decided it, in milliseconds. */
    at: number;
}

/** A decision's `inDefault` as stored, or null where it is absent or not the
 *  shape this device writes. */
export function decisionInDefault(d: Pick<AutoDecision, 'inDefault'>): InDefault | null {
    return storedInDefault(d.inDefault);
}

/** A decision's `unpaid` as stored, or null where it is absent or not the
 *  shape this device writes. */
export function decisionUnpaid(d: Pick<AutoDecision, 'unpaid'>): LeftUnpaid | null {
    const u = d.unpaid;
    if (!u || typeof u !== 'object' || u.exact !== true) return null;
    const amount = typeof u.amount === 'number' && Number.isFinite(u.amount) && u.amount > 0;
    return amount && Number.isInteger(u.due) && u.due >= 0 && Number.isInteger(u.rows) && u.rows >= 1 ? u : null;
}

/** Most recent automatic decisions, newest first. */
export const autoDecisions = writable<AutoDecision[]>([]);
const MAX_DECISIONS = 50;

/**
 * The list survives a restart, and it has to.
 *
 * It is the only account a member gets of what their rule did while they were
 * elsewhere — the whole point of deciding in the background is that they were
 * not there to watch — and a session-only list is empty exactly when they come
 * back to read it. Bounded, and kept on this device like the rule itself: it
 * is a log of what THIS device did, reconstructible from the ledger's own
 * contracts, so it is not in the identity backup.
 *
 * **Filed under the identity it belongs to** (`filing.ts`): a stored list
 * whose number, key or chain is not the current actor's is shown to nobody,
 * and the next decision writes over it whole: a list of another identity's
 * decisions is not this identity's history. Nor is a list this device cannot
 * attribute: with no secret held for the actor, or no chain declared, the list
 * shown is empty.
 */
const DECISIONS_KEY = 'edet-auto-decisions';

function loadDecisions(filing: Filing | null): AutoDecision[] {
    if (filing === null) return [];
    const raw = lsGet(DECISIONS_KEY);
    if (!raw) return [];
    try {
        const parsed = JSON.parse(raw);
        if (!sameFiling(filing, parsed) || !Array.isArray(parsed.list)) return [];
        return parsed.list.slice(0, MAX_DECISIONS);
    } catch {
        return [];
    }
}

/**
 * One decision, onto the list of the identity that made it: the list shown
 * while that identity is still the current actor, else the list stored for it.
 */
function recordDecision(filing: Filing | null, decision: AutoDecision): void {
    if (filing === null) return;
    const shown = sameFiling(filing, filingOf(get(currentActorId)));
    const kept = [decision, ...(shown ? get(autoDecisions) : loadDecisions(filing))].slice(0, MAX_DECISIONS);
    if (shown) autoDecisions.set(kept);
    lsSet(DECISIONS_KEY, JSON.stringify({ ...filing, list: kept }));
}

/**
 * What became of one entry.
 *   signed/declined — acted on; it is leaving the pool.
 *   left            — deliberately not acted on (out of scope, hold band,
 *                     counterparty unknown, would be rejected): re-evaluate
 *                     it on a later poll, since state moves.
 *   failed          — acted on and refused. Not retried: the member decides
 *                     it by hand rather than watch the app retry in a loop.
 */
export type AutoOutcome = 'signed' | 'declined' | 'left' | 'failed';

/** Digests already decided or in flight — the pool is polled every 1.5 s
 *  and no request may be acted on twice. */
const handled = new Set<string>();

/**
 * Digests the rule signed or declined, or is deciding now: none of them is
 * waiting on the member, whatever a node's pool still lists
 * (`lib/waiting.ts`). One it left, or signed and saw refused, is.
 */
const taken = new Set<string>();
export function ruleTook(digest: string): boolean {
    return taken.has(digest);
}

/**
 * Requests the validators did not corroborate, and when each may be
 * asked again. A request left for the member is otherwise re-decided on every
 * poll, and a reading node that misreports can keep every request it serves in
 * exactly that state: four signed reads of every declared node per request
 * per poll, spent from this member's own rate budget on the honest nodes and from
 * the battery in the background. Asked again after a pause instead, since a
 * disagreement between honest nodes a block apart clears on its own.
 */
const uncorroborated = new Map<string, number>();
export const CORROBORATION_RETRY_MS = 30_000;

/**
 * **What this device has signed that no reading it decides on shows yet.**
 *
 * Every figure the rule reads — the buyer's capacity, the IOUs they already
 * owe this member — is the last poll's, and one poll can carry many requests:
 * a buyer covered for 4,950 who posts five purchases of 4,950 is covered for
 * each of them against that one reading, and nothing the sweep signed a
 * second ago is in it. So each signature on a purchase is kept here, per
 * buyer, until the ledger has decided it and a reading that includes it has
 * landed, and both the cover check and a trusted ceiling read it as already
 * drawn (`judgeEntry`'s `drawn`). A request it pushes over is LEFT for the
 * member, never declined: the figure that would have said no is stale.
 *
 * Released three ways, each meaning the stores now say what the grant did:
 * the ledger refused it (nothing happened); the ledger committed it and a poll
 * that began asking after this device learnt so has landed
 * (`node.ts::readingStartedAt`); or the reading's epoch is past the entry's
 * window, after which it cannot commit and anything it did is in that reading.
 * The window is the entry's own, never past the ledger's longest from the
 * epoch read when the grant is kept (`NOT_AFTER_WINDOW_EPOCHS`), so an entry
 * a node made up with a window of its own choosing does not hold a buyer for
 * longer than a real one. A signature the node said it did not take is KEPT: an
 * answer lost on the way back is indistinguishable from a refusal, and the node
 * that dropped it may have queued the envelope all the same, so a node that
 * answers is believed as long as the window lasts. A node that does NOT answer
 * is a different thing: after `GRANT_SILENCE_POLLS` sweeps in a row without a
 * word the grant is let go, since a node that says nothing about a digest for
 * that long is not going to, and what the signature did is for a reading to
 * show. In memory only, so a restart forgets it; the trade has landed or not
 * by the time the app is up again, and the first poll reads what it did.
 */
interface Grant {
    /** The member who signed it, the seller. */
    seller: number;
    /** The buyer, whose cover and ceiling it draws on. */
    debtor: number;
    amount: number;
    /** The entry's own window: past this epoch it can no longer commit. */
    notAfter: number;
    /** When this device learnt the ledger committed it, or null. */
    committedAt: number | null;
    /** Sweeps in a row in which the node gave no answer about it. */
    silent: number;
}

/**
 * How many sweeps in a row a node may leave a grant's outcome unanswered
 * before the grant is let go: as many foreground polls as fit in the time the
 * wallet itself gives a node that answers unreadably before it reads from it
 * again (`SIDELINE_FIRST_MS`, 30 s, so 20 polls at `POLL_MS`). Shorter would
 * release on a dropped packet; longer would let a node that never answers hold
 * a buyer for the rest of the window.
 */
export const GRANT_SILENCE_POLLS = Math.ceil(SIDELINE_FIRST_MS / POLL_MS);

/** How long one poll of a grant's outcome may take before it counts as silence. */
export const GRANT_OUTCOME_DEADLINE_MS = 5_000;

/** `work`'s answer, or null once `ms` have passed: a call that never returns is
 *  no error for a `catch` to see, so the caller bounds it itself. */
async function withinDeadline<T>(work: Promise<T | null>, ms: number): Promise<T | null> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const deadline = new Promise<null>((resolve) => {
        timer = setTimeout(() => resolve(null), ms);
    });
    try {
        return await Promise.race([work, deadline]);
    } finally {
        clearTimeout(timer);
    }
}

const granted = new Map<string, Grant>();

/**
 * What `seller` has signed for `debtor` that no reading reflects yet — less
 * the request `except` itself, which is not drawn twice by being asked about.
 */
export function grantedTo(seller: number, debtor: number, except?: string): number {
    let total = 0;
    for (const [digest, g] of granted) {
        if (digest !== except && g.seller === seller && g.debtor === debtor) total += g.amount;
    }
    return total;
}

function recordGrant(entry: PendingEntryView, seller: number, debtor: number, amount: number): void {
    // Never past the longest window the ledger admits from the epoch read now.
    const epoch = get(networkView)?.epoch;
    const notAfter = typeof epoch === 'number' ? Math.min(entry.not_after_epoch, epoch + NOT_AFTER_WINDOW_EPOCHS) : entry.not_after_epoch;
    granted.set(entry.digest, { seller, debtor, amount, notAfter, committedAt: null, silent: 0 });
}

/**
 * **A purchase the member signs by hand draws on the buyer too**, and the
 * rule may meet the buyer's next request before any reading shows it. Called
 * by the inbox as it signs; a sale that only nets grants nothing and is not
 * kept.
 */
export function noteSigned(entry: PendingEntryView): void {
    const me = get(currentActorId);
    if (me === null) return;
    // A mirror is the sale it is (`corridor.ts::entryTrade`); one that does
    // not hold is signed by nobody here and draws on nobody.
    const trade = entryTrade(entry, ownIdentity(me), get(networkView)?.chain_id, get(corridorsList));
    if (trade === null) return;
    const debtor = scoredDebtor(trade.tx, me);
    const amount = grantedAmount(trade.tx);
    if (debtor === null || amount === null) return;
    const owes = get(myMember)?.owes;
    if (Array.isArray(owes) && netsEntirely(trade.tx, owes, get(networkView)?.dust ?? 0)) return;
    recordGrant(entry, me, debtor, amount);
}

/** Whose signature a mirror asks for, as this device holds it: the member and
 *  its keys as its own detail serves them. */
function ownIdentity(me: number): Mine {
    // A key a rotation retired still names the account: a payment from another
    // community may name it (the pay code's `o=`).
    const own = get(myMember);
    return { member: me, keys: [...(own?.keys ?? []), ...(own?.retired_keys ?? [])] };
}

/**
 * Release every grant the stores now reflect (see `granted`). Asked at the
 * start of each sweep, before anything is judged; the outcome is asked by the
 * entry's digest, of the node the stores are read from, and only for a grant
 * whose commit this device has not seen yet.
 */
export async function settleGrants(now = Date.now()): Promise<void> {
    if (granted.size === 0) return;
    const epoch = get(networkView)?.epoch;
    const readAt = get(readingStartedAt);
    const ask: Array<[string, Grant]> = [];
    for (const [digest, g] of granted) {
        if (g.committedAt !== null) {
            if (readAt > g.committedAt) granted.delete(digest);
        } else if (typeof epoch === 'number' && epoch > g.notAfter) {
            granted.delete(digest);
        } else {
            ask.push([digest, g]);
        }
    }
    // Asked together, each under one deadline: a node that takes the
    // connection and never answers is silence like one that errors, and it
    // must not hold the sweep, nor for a deadline per grant.
    await Promise.all(
        ask.map(async ([digest, g]) => {
            const status = await withinDeadline(outcomeOf(digest), GRANT_OUTCOME_DEADLINE_MS);
            if (status === 'rejected') granted.delete(digest);
            else if (status === 'ok') g.committedAt = now;
            else if (status === null) {
                // No word at all, not even "unknown": counted in a row.
                g.silent += 1;
                if (g.silent >= GRANT_SILENCE_POLLS) granted.delete(digest);
            } else g.silent = 0;
        }),
    );
}

/**
 * The member whose risk decides this request, or null when the request is
 * out of the engine's scope. `me` must be the party granting the credit.
 */
export function scoredDebtor(tx: Record<string, any>, me: number): number | null {
    const kind = Object.keys(tx)[0];
    const b = tx[kind] ?? {};
    // Both sides are parties, and a party named by KEY has no row
    // to score at all: it is the account this very trade would seat, so there
    // is no history, no capacity and no open default to read. `null` sends it
    // to the human, which is the honest answer — the engine's whole job is to
    // act only where the ledger already says something.
    const id = (p: any): number | null =>
        typeof p === 'number' ? p : p && typeof p === 'object' && 'Member' in p ? (p.Member as number) : null;
    if (kind !== 'Sale') return null;
    // The seller consents; the buyer owes what is not paid at once — unless
    // the sale only nets, which `decideEntry` reads off the book.
    const seller = id(b.seller);
    const buyer = id(b.buyer);
    return seller === me && buyer !== null && buyer !== me ? buyer : null;
}

/**
 * Does this request pin arbitration terms? Read as a presence test, so a panel
 * the wallet cannot parse still counts as one — the engine's job is to act
 * only on what it has read.
 */
export function carriesArbitration(tx: Record<string, any>): boolean {
    const kind = Object.keys(tx)[0];
    const arb = (tx[kind] ?? {}).arb;
    return arb !== undefined && arb !== null;
}

/**
 * The amount of the purchase this request is — the most it could grant.
 *
 * `null` when the amount cannot be read — treated as over any ceiling, since a
 * request whose size this device cannot determine is precisely one a human
 * should look at.
 */
export function grantedAmount(tx: Record<string, any>): number | null {
    const kind = Object.keys(tx)[0];
    const amount = (tx[kind] ?? {}).amount;
    return typeof amount === 'number' && Number.isFinite(amount) && amount >= 0 ? amount : null;
}

/**
 * The term a trade request names, in epochs from its acceptance, or null
 * when it cannot be read — which, like an unreadable amount, is exactly a
 * request a human should look at.
 */
export function maturityOf(tx: Record<string, any>): number | null {
    const kind = Object.keys(tx)[0];
    const m = (tx[kind] ?? {}).maturity_epochs;
    return typeof m === 'number' && Number.isInteger(m) && m >= 0 ? m : null;
}

/**
 * What `debtor` already owes this member on the ledger, by IOU: the
 * creditor's part of every live row (open or defaulted) in the member's OWN
 * book where they are the debtor. The covered part of a purchase is owed to
 * the community, not to this member, so it is not here. Read off
 * `MemberDetail.owed`, which the node serves exactly to the member it
 * describes, so no rounding enters it.
 */
export function outstandingOwedBy(owed: ContractView[], debtor: number): number {
    let total = 0;
    for (const c of owed) {
        if (c.debtor !== debtor) continue;
        if (c.status !== 'active' && c.status !== 'expired') continue;
        const part = c.creditor_part;
        if (typeof part === 'number' && Number.isFinite(part) && part > 0) total += part;
    }
    return total;
}

/** How a counterparty's row is read: whether its amounts are pow2-rounded for
 *  this viewer, and the ledger's dust, below which an open default is none. */
export interface RowReading {
    rounded: boolean;
    dust: number;
}

/**
 * The band a counterparty's row falls in under a policy — the whole
 * decision, including the cold-start guard.
 *
 * A newcomer with no settled history scores 1.0 by construction — nobody has
 * backed them yet, so their backing is zero by arithmetic — and not because
 * anything is known against them. There is no trial tier to route them into
 * and there is no need of one: an uncovered first trade is how everybody
 * starts, and whether to take that risk is the creditor's own decision. So a
 * cold-start score is HELD for the member rather than auto-declined. A member
 * who HAS a record — an open default — is declined on the evidence.
 *
 * `read.rounded` scores a row the node rounded for this viewer at the bound
 * that makes it riskier (`risk.ts::conservativeInputs`): a rounded-up backing
 * is a figure the member may not have, and a rule must not sign on it.
 */
export function decideBand(
    row: Partial<RiskInputs & { open_default: number }>,
    policy: AcceptancePolicy,
    k: number,
    v: number,
    subjective?: { member: number; pricing: SubjectivePricing },
    read: RowReading = { rounded: false, dust: 0 },
): { band: Band; risk: number } {
    // Authenticated reads (the paper's §Implementation):
    // the node omits every one of these fields for an unauthenticated
    // read — before the vault opens or the chain is confirmed — rather
    // than sending a zero, and a list view omits `backing` beside every
    // capacity it could not afford to compute. A missing field must never be
    // scored as "safe", and a row without `backing` is never scored off
    // `capacity` instead: hold explicitly.
    if (
        row.d_in === undefined ||
        row.d_out === undefined ||
        row.backing === undefined ||
        row.debt === undefined ||
        row.open_default === undefined
    ) {
        return { band: 'hold', risk: NaN };
    }
    const inputs = conservativeInputs(
        { backing: row.backing, debt: row.debt, d_in: row.d_in, d_out: row.d_out },
        read.rounded,
    );
    // **The member's own price, where they have set one.** With no rule this
    // is `memberRisk` with the governed K, which is the kernel's own score —
    // the same call, not a second implementation. A rule can move the band,
    // and it can never reach past the guards below and around this function:
    // the debtor side is never signed, `maxAmount` still holds, a cold start
    // is still held for a human, and the dry run still has to pass.
    const risk = subjective
        ? subjectiveRisk(subjective.member, inputs, k, v, subjective.pricing)
        : memberRisk(inputs, k, v);
    const band = classify(risk, policy);
    // The cold start, and the reason it needs a rule of its own: an account
    // nobody has backed scores exactly 1.0 — the SAME score a well-backed
    // member at their ceiling gets — because confidence reads backing and a
    // newcomer's is zero. The score cannot tell "nothing is known" from
    // "everything is spoken for", so the client must not pretend to either.
    // Auto-declining would close the uncovered tier the protocol opens for
    // precisely this case (§Recourse); a member who HAS a record is declined
    // on it. A rounded zero is an exact zero (`pow2_bucket` maps nothing
    // else there), and an open default is in major units like `dust`.
    if (band === 'reject' && row.backing === 0 && row.open_default <= read.dust) return { band: 'hold', risk };
    return { band, risk };
}

/**
 * What one node answers about everything a decision reads: the counterparty's
 * row, this member's own book, the network's horizon and dust, and the
 * governed parameters. The rule decides on the reading node's; every declared
 * node's is asked the same question (`lib/corroborate.ts`).
 */
export interface Reading {
    /** The horizon and dust, and the chain's term where `params` does not
     *  carry it (the unit the rule's longest term is counted in). */
    net: (Pick<NetworkView, 'cover_horizon_epochs' | 'dust'> & Partial<Pick<NetworkView, 'min_maturity_epochs'>>) | null;
    params: ParamsView | null;
    /** The counterparty's row, or null when this node has none. `capacity`
     *  is what decides how much of a claim the community covers; `seed` is a
     *  seed member's own declaration, which the label names where the cut
     *  excludes it (`riskLabel`). */
    row: Partial<
        RiskInputs & { open_default: number; capacity: number; seed: number | SeedMemberView; corridor: string | null }
    > | null;
    /** This member's own detail, for the trusted ceiling, whether other
     *  members' figures reach them rounded, and what they owe the buyer of a
     *  sale they are asked to sign (`owes`). */
    book: Pick<MemberDetail, 'owed' | 'owes' | 'is_validator'> | null;
}

/** An automatic decision, before anything is signed. */
export interface Decision {
    band: Exclude<Band, 'hold'>;
    risk: number;
    debtor: number;
    /** The debtor's side of a repayment (`repaysMyDebt`): signed without a
     *  score, since it grants nothing. */
    repayment?: boolean;
    /** A purchase the buyer's capacity covers whole, signed on a score in
     *  the accept band: it leaves this member nothing to lose. */
    covered?: boolean;
    /** An IOU from a buyer in default, declined on the default whatever the
     *  score. */
    defaulted?: boolean;
}

/**
 * **Is this the creditor buying back what `me` owes them?** Every condition
 * the rule signs a repayment on, and each is load-bearing:
 *
 *   - a `Sale` naming `me` as the SELLER — the debtor's side; the creditor's
 *     side, whose purchase says the delivery was made, is never signed here;
 *   - NO term (`maturity_epochs === 0`): a term-less sale can only net, be
 *     paid from the buyer's balance or be refused (`sale::sale` refuses one
 *     that books with a term below the minimum), so whatever the book turns
 *     out to be at commit, it never books credit this member would be
 *     granting. A purchase made with no node answering always names a term
 *     (`buyform.ts::saleTerm`), so it is never signed here as a repayment;
 *   - no panel, which would bind this member to a remedy nobody read;
 *   - and on `me`'s own book, read the ledger's way, a free REPAYMENT: it nets
 *     only the IOUs `me` owes the buyer (`ContractView.creditor_part`),
 *     earliest due first, and the row it stops on takes at least its
 *     installment floor. A part payment under the floor is an ordinary sale
 *     and is bonded — the bond could fall on this member — so it is not
 *     signed by machine.
 *
 * `owes` is this member's own book (`MemberDetail.owes`), served to them
 * exactly; an unreadable one is not passed here at all.
 */
export function repaysMyDebt(tx: Record<string, any>, me: number, owes: ContractView[], dust: number): boolean {
    if (Object.keys(tx)[0] !== 'Sale') return false;
    const seller = (tx.Sale ?? {}).seller;
    const sellerId = typeof seller === 'number' ? seller : seller && typeof seller === 'object' && 'Member' in seller ? seller.Member : null;
    if (sellerId !== me) return false;
    if (maturityOf(tx) !== 0) return false;
    if (carriesArbitration(tx)) return false;
    return isRepayment(tx, owes, dust);
}

/**
 * **The whole decision, as a function of one node's reading.** `null` leaves
 * the request for the member: out of the rule's lane, a term it cannot check,
 * a counterparty with no row, a held band, or an amount over the ceiling.
 *
 * Pure, because the same question is put to every declared node and the rule
 * acts only where validators holding more than a third of the voting power
 * vouched for answers that agree (`lib/corroborate.ts`): a figure a node
 * serves is that node's word, and an unattended signature is exactly where a
 * misreported one would turn into a grant of credit.
 */
export function decideEntry(
    tx: Record<string, any>,
    me: number,
    policy: AcceptancePolicy,
    reading: Reading,
    pricing: SubjectivePricing,
    drawn = 0,
    via: string | null = null,
): Decision | null {
    const j = judgeEntry(tx, me, policy, reading, pricing, drawn, via);
    return j !== null && 'band' in j ? j : null;
}

/** Why a request was left for its owner: the guard that held it. */
export type HoldReason =
    | 'book' // this member's own book cannot be read
    | 'not-a-repayment' // it only nets, and is not the creditor buying back a debt
    | 'arbitration' // it binds the member to a panel
    | 'term' // past the cover horizon, or the horizon or the chain's term is not known
    | 'long-term' // past the longest term the member's rule signs
    | 'corridor' // a mirror whose buyer is not, in this reading, the corridor to its partner
    | 'no-row' // no ledger row for the buyer
    | 'figures' // the buyer's figures are missing, or a cold start
    | 'review-band' // a covered purchase from a buyer scoring above the accept threshold
    | 'ceiling' // more than the member never signs above
    | 'not-covered' // it would leave this member an IOU, from a buyer scoring under the decline threshold
    | 'in-default' // the buyer carries an open default: covered, or on the trusted list, or not known to leave an IOU
    | 'in-flight'; // it would fit, but for what this device signed them that no reading shows yet

/**
 * `decideEntry` and the reason it had none: `null` when the request is not one
 * this rule scores at all, `{ held }` when a guard left it for the member.
 * A hold that nobody can explain is a rule that looks broken.
 *
 * `drawn` is what this device has signed the same buyer that `reading` does
 * not show yet (`grantedTo`): read as already drawn on their cover and as
 * already owed under a trusted ceiling.
 */
export function judgeEntry(
    tx: Record<string, any>,
    me: number,
    policy: AcceptancePolicy,
    reading: Reading,
    pricing: SubjectivePricing,
    drawn = 0,
    via: string | null = null,
): Decision | { held: HoldReason; risk?: number } | null {
    // **A purchase made with no node answering is the member's own to sign**:
    // it carries its buyer's pass and a stretch of its count, and what it is
    // expected to book rests on them, which the card shows the member
    // (`ScannedOfferCard`, `submit.ts::offlineReading`), not on the figures a
    // node serves now. Both its signatures are on it before any node sees it,
    // so it never reaches this rule from the pool; one that did is left alone.
    if (tx?.Sale?.offline) return null;
    const debtor = scoredDebtor(tx, me);
    if (debtor === null) return null;
    // **A mirror's buyer is the corridor to its partner, in the reading
    // itself**: the entry names the row (the node's word) and the readings
    // the validators vouched for say what that member is. Another member
    // there is a request this rule does not sign.
    if (via !== null && reading.row?.corridor !== via) return { held: 'corridor' };
    // A corridor row is served exact to everybody, so its figures are read as
    // the figures they are, not as the bound a sealed row gives.
    const sealed = via === null && sealsOthers(reading);
    // **A sale that only nets grants no credit**, so there is nothing to
    // score: a repayment, or a part payment that nets all of it. Nothing on the
    // wire says so; the ledger reads it off what this member owes the buyer,
    // and so does this — from this member's own book, and a book this device
    // cannot read is a request it cannot place, so it is held. The creditor
    // buying back a debt of this member's, term-less and free, is signed:
    // it can only discharge (`repaysMyDebt`). Anything else that only nets is
    // held for the member.
    if (Object.keys(tx)[0] === 'Sale') {
        const owes = reading.book?.owes;
        if (!Array.isArray(owes)) return { held: 'book' };
        const dust = reading.net?.dust ?? 0;
        if (netsEntirely(tx, owes, dust)) {
            return repaysMyDebt(tx, me, owes, dust)
                ? { band: 'accept', risk: 0, debtor, repayment: true }
                : { held: 'not-a-repayment' };
        }
    }
    // A panel binds the member to a remedy they have not read. The score
    // prices the buyer's default and says nothing about who would judge a
    // dispute, so this is out of the lane whatever the band.
    if (carriesArbitration(tx)) return { held: 'arbitration' };
    // **A term past the cover horizon is covered by nobody**, whatever the
    // buyer's standing: what their balance does not pay is this member's IOU,
    // and a default is this member's alone. The score prices the buyer and
    // says nothing about the term, so the member reads it — and a horizon
    // this device has not been told yet is a term it cannot check.
    const maturity = maturityOf(tx);
    const horizon = reading.net?.cover_horizon_epochs;
    if (maturity === null || typeof horizon !== 'number' || maturity > horizon) return { held: 'term' };
    // **And past the member's own longest term**, three of the chain's terms
    // unless they chose otherwise: the buyer chose the term, and a long one
    // holds the community's cover for as long as it runs. Left with its own
    // reason, never declined — the term says nothing against the buyer —
    // before any score is read.
    const longest = termCeiling(policy, reading.params?.min_maturity_epochs ?? reading.net?.min_maturity_epochs, horizon);
    if (longest === null) return { held: 'term' };
    if (maturity > longest) return { held: 'long-term' };

    // No ledger row for the counterparty yet: score nothing.
    const row = reading.row;
    if (!row) return { held: 'no-row' };

    const scored = decideBand(
        row,
        policy,
        riskK(reading.params),
        vBase(reading.params),
        { member: debtor, pricing },
        { rounded: sealed, dust: reading.net?.dust ?? 0 },
    );
    const risk = scored.risk;
    let band = scored.band;
    // **A buyer in default is signed nothing**, whatever the band: a name on
    // the trusted list is held, and so is a purchase its capacity covers, and
    // one KNOWN to leave this member an IOU is declined. Known: larger than
    // the capacity as served, which a sealed row rounds UP for this reader,
    // so a purchase it may still cover, an unknown capacity and an unreadable
    // amount are held, never declined.
    const amount = grantedAmount(tx);
    const open = row.open_default;
    if (typeof open === 'number' && open > (reading.net?.dust ?? 0)) {
        const capacity = row.capacity;
        const leavesIou = amount !== null && typeof capacity === 'number' && Number.isFinite(capacity) && amount > capacity;
        if (!leavesIou || trustedCeiling(policy, debtor) !== null) return { held: 'in-default', risk };
        return { band: 'reject', risk, debtor, defaulted: true };
    }
    // **A purchase the community covers whole is signed on a score in the
    // accept band, and never declined on the score.** Its covered part pays
    // this member at once and is owed to the community, so a default on it
    // lands on the seed that carried it and never on this member. The
    // member still decides what is signed without them: above the accept
    // threshold it waits for them. Declining it would act on a risk the
    // member does not bear, and measured over the swarm's populations,
    // declining covered purchases on the score declined chiefly honest
    // buyers whose purchases repay others, and raised the defaults that land
    // on the seed. **The capacity is the last reading's**, so what this
    // device has signed the buyer since is taken off it first (`drawn`), and
    // a rounded capacity is read at the half known to be there
    // (`coveredWhole`). A buyer whose open default this reading does not
    // serve is not in this lane.
    const clean = typeof open === 'number' && Number.isFinite(open);
    const covered = clean && amount !== null && coveredWhole(row, amount, sealed);
    if (
        covered &&
        band === 'accept' &&
        amount !== null &&
        amount <= policy.maxAmount &&
        coveredWhole(row, amount + drawn, sealed)
    ) {
        return { band: 'accept', risk, debtor, covered: true };
    }
    // **A trusted member is signed on their name up to their ceiling**, and
    // held above it like anybody else: the list says whom the member trusts,
    // the ceiling says how far, and neither moves the ledger's own verdict
    // below. **The ceiling bounds what they OWE this member, not one
    // request**: the IOUs already outstanding from them, plus this whole
    // purchase — read as if none of it were paid at once, the most it could
    // add. Per request, ten requests under a ceiling of 50 were 500 signed on
    // a name the member trusted for 50. Without the member's own book to read,
    // the total is unknown and the name signs nothing. **Cover is not asked
    // of a name**: the ceiling is the member's own statement of how much of
    // this person's IOUs they carry alone, and the customer the list exists
    // for is the one nobody has backed yet, whom no capacity covers. What this
    // device signed them that the book does not show yet counts as owed: ten
    // requests in one poll are ten times one, whatever the book says.
    const ceiling = trustedCeiling(policy, debtor);
    const book = reading.book;
    const owedAfter = book && amount !== null ? outstandingOwedBy(book.owed ?? [], debtor) + amount : null;
    const exposure = owedAfter === null ? null : owedAfter + drawn;
    if (ceiling !== null && exposure !== null && exposure <= ceiling) {
        band = 'accept';
    } else {
        // **A covered purchase is never declined on the score**: above the
        // accept threshold, above the member's ceiling, or pushed past the
        // cover only by what this device signed the buyer since the reading,
        // it waits.
        if (covered) {
            if (band !== 'accept') return { held: Number.isNaN(risk) ? 'figures' : 'review-band', risk };
            return { held: amount !== null && amount > policy.maxAmount ? 'ceiling' : 'in-flight', risk };
        }
        // A name the book alone would have signed on, held back only by what
        // this device signed them since, waits for the reading to catch up.
        if (drawn > 0 && ceiling !== null && owedAfter !== null && owedAfter <= ceiling) return { held: 'in-flight', risk };
        // **What would leave this member an IOU is theirs to judge**: the
        // part above the buyer's capacity is this member's alone if the buyer
        // does not pay, so it is never signed on a score. Under the decline
        // threshold it waits for them; at or above it, it is declined.
        if (band !== 'reject') {
            if (Number.isNaN(risk) || row.backing === 0) return { held: 'figures', risk };
            return { held: 'not-covered', risk };
        }
    }
    return { band, risk, debtor };
}

/**
 * **Does the buyer's capacity cover the whole purchase?** Then nothing of it
 * can be left as an IOU on this member — the reading the trade page gives a
 * request (`trade.ts::paymentLine`, `components/TradeTerms.svelte`), taken at
 * the bound the rule may sign on: a capacity rounded UP for this reader means
 * the true one lies in `(c/2, c]` (`risk.ts::conservativeInputs`), so only
 * half of it is known to be there. An absent capacity covers nothing that is
 * known.
 */
export function coveredWhole(
    row: { capacity?: number } | null,
    amount: number | null,
    rounded: boolean,
): boolean {
    const capacity = row?.capacity;
    if (amount === null || typeof capacity !== 'number' || !Number.isFinite(capacity)) return false;
    const known = rounded ? capacity / 2 : capacity;
    return amount <= known;
}

/** Are other members' amounts rounded for this reader? `display.ts::othersRounded`,
 *  read off one node's answer rather than the stores. */
function sealsOthers(reading: Reading): boolean {
    const seal = reading.params?.governed.find((g) => g.key === 'SealAmounts')?.value ?? 0;
    return seal >= 0.5 && !(reading.book?.is_validator ?? false);
}

/** The reading the stores hold: what the reading node served this poll. */
function storedReading(debtor: number | null): Reading {
    return {
        net: get(networkView),
        params: get(paramsView),
        row: debtor === null ? null : (get(membersList).find((m) => m.id === debtor) ?? null),
        book: get(myMember),
    };
}

/**
 * **The label the inbox shows for a decision's score**, read off the row it
 * was decided on and at the bound it was scored at (`conservativeInputs`):
 * presentation only, after the decision is made.
 */
function labelOf(reading: Reading, risk: number, via: string | null): RiskLabel | null {
    const row = reading.row;
    if (!row) return null;
    // An open default is named without the figures (`riskLabel`).
    const complete = row.backing !== undefined && row.debt !== undefined && row.d_in !== undefined && row.d_out !== undefined;
    const inputs = complete
        ? conservativeInputs({ backing: row.backing!, debt: row.debt!, d_in: row.d_in!, d_out: row.d_out! }, via === null && sealsOthers(reading))
        : null;
    // A list row carries the seed as its headline figure, a detail view as
    // the three-part object (`SeedMemberView`): the label wants the declaration.
    const seed = typeof row.seed === 'number' ? row.seed : row.seed?.declared;
    return riskLabel(inputs, risk, row.open_default, reading.net?.dust ?? 0, seed);
}

/**
 * **What a sale the rule signs leaves owed to the community**
 * (`due.ts::lineLeftUnpaid`), kept on its record line: the member reads no
 * card for it, so the line the card would have shown goes with the decision.
 * Read as it is signed, off this member's own book and the dry run that let it
 * through (`booked`), the figures the card reads; only where it is exact,
 * since the record line stands beside nothing that says what the rest paid.
 */
function signedLeftUnpaid(
    tx: Record<string, any>,
    me: number,
    reading: Reading,
    booked: BookedView | null | undefined,
    via: string | null,
): LeftUnpaid | null {
    const b = tx.Sale;
    const detail = get(myMember);
    const buyer = scoredDebtor(tx, me);
    if (!b || buyer === null || !detail || detail.id !== me) return null;
    const amount = grantedAmount(tx);
    const term = maturityOf(tx);
    if (amount === null || term === null) return null;
    const line = paymentLine({
        amount,
        owedByIou: totalOwed(owedTo(detail.owes ?? [], me, buyer)),
        balance: null,
        capacity: reading.row?.capacity,
        rounded: via === null && sealsOthers(reading),
        maturityEpochs: term,
        coverHorizon: reading.net?.cover_horizon_epochs,
        dust: reading.net?.dust ?? 0,
        booked: booked ?? null,
    });
    const left = lineLeftUnpaid(line, detail, buyer);
    return left?.exact ? left : null;
}

/** One line to the console for a request the rule left for its owner. */
const logged = new Map<string, string>();
function logLeft(entry: PendingEntryView, why: string): void {
    // Once per request and reason: the sweep asks again at every poll.
    if (logged.get(entry.digest) === why) return;
    logged.set(entry.digest, why);
    console.info(`[autosign] ${entry.digest.slice(0, 12)} left for you: ${why}`);
}

/** Decide one entry under the current policy. */
export async function processEntry(entry: PendingEntryView): Promise<AutoOutcome> {
    const me = get(currentActorId);
    if (me === null || !holdsSecret(me)) return 'left';
    const policy = get(acceptancePolicy);
    if (!policy.auto) return 'left';
    // **A request whose served digest does not cover what it shows is
    // decided by nobody**: signing it signs something unseen, and declining
    // it removes whatever entry the node keys on that digest — the member's
    // own real request, on every honest node (`submit.ts::pendingCoverage`).
    // The inbox marks it contradicted; the rule says why it left it.
    if (pendingCoverage(entry) === 'contradicted') {
        logLeft(entry, 'its digest does not cover the request it shows');
        return 'left';
    }
    // **A window longer than the ledger admits is no entry a device opened**:
    // no ledger takes it, and a grant keyed on it would never run out. Left
    // for the member, who sees the same refusal on it (`submit.ts::envelopeRefusal`).
    if (windowTooLong(entry.not_after_epoch, get(networkView)?.epoch)) {
        logLeft(entry, `its window reaches more than ${NOT_AFTER_WINDOW_EPOCHS} epochs past the ledger's, which no ledger admits`);
        return 'left';
    }

    // **A mirror pays the partner's amount at this ledger's rate**, signs
    // that rate (`tx.rate_ppb`, `ET-COR-014` at any other) and the entry says
    // how much (`amount_paid_minor`): a signed rate that is not the listed one,
    // or a figure the rate does not give, is a contradiction, decided by
    // nobody; one the rule cannot check, or a rate the validators have not
    // confirmed, is left for the member.
    if (isMirror(entry.tx)) {
        const corridors = get(corridorsList);
        const paid = mirrorPaid(entry, corridors);
        if (paid.state === 'contradicted') {
            logLeft(
                entry,
                paid.why === 'rate'
                    ? `it signs a rate other than this ledger's (${paid.servedMinor} minor units here at its rate, ${paid.expectedMinor} at this ledger's)`
                    : `it says it pays ${paid.servedMinor} minor units here, and this ledger's rate gives ${paid.expectedMinor}`,
            );
            return 'left';
        }
        if (paid.state !== 'checked') {
            logLeft(entry, "what it pays here cannot be checked against the corridor's rate");
            return 'left';
        }
        if ((await confirmPublic('corridors', corridors)) !== 'confirmed') {
            logLeft(entry, "the validators have not confirmed the corridor's rate");
            return 'left';
        }
    }

    // A mirror is judged as the sale it is, the corridor row the buyer; one
    // that does not say what its evidence says is decided by nobody.
    const trade = entryTrade(entry, ownIdentity(me), get(networkView)?.chain_id, get(corridorsList));
    if (trade === null) {
        logLeft(entry, 'its corridor evidence does not say what the request shows');
        return 'left';
    }
    const { tx, via } = trade;
    const pricing = get(subjectivePricing);
    const scored = scoredDebtor(tx, me);
    const reading = storedReading(scored);
    // What this device signed the same buyer that the reading does not show.
    const drawn = scored === null ? 0 : grantedTo(me, scored, entry.digest);
    const judged = judgeEntry(tx, me, policy, reading, pricing, drawn, via);
    if (judged === null) return 'left';
    // **A request left for its owner says which guard left it**: silence is
    // indistinguishable from a rule that is not running.
    if ('held' in judged) {
        logLeft(entry, judged.held + (judged.risk === undefined || Number.isNaN(judged.risk) ? '' : ` (risk ${Math.round(judged.risk * 100)}%)`));
        return 'left';
    }
    const decided = judged;
    const { band, risk, debtor, repayment, covered, defaulted } = decided;

    // **Every declared node is asked the same question**, and the rule acts
    // only where validators holding more than a third of the voting power
    // vouched for readings that decide the same way. Every figure above is
    // the reading node's word, and a node that reports the commitment every
    // other node reports can still misreport a row: this is where that would
    // become a signature nobody looked at.
    if ((uncorroborated.get(entry.digest) ?? 0) > Date.now()) return 'left';
    const agreed = await corroborate(get(networkNodes), me, debtor, (reading) => {
        const other = decideEntry(tx, me, policy, reading, pricing, drawn, via);
        // The same decision for the same reason: a repayment on one reading
        // and a scored purchase on another are two different claims about
        // the book, whatever band each lands in.
        return (
            other !== null &&
            other.band === band &&
            !!other.repayment === !!repayment &&
            !!other.covered === !!covered &&
            !!other.defaulted === !!defaulted
        );
    });
    if (!agreed) {
        logLeft(entry, 'the validators did not vouch for the same reading on every declared node');
        uncorroborated.set(entry.digest, Date.now() + CORROBORATION_RETRY_MS);
        return 'left';
    }
    uncorroborated.delete(entry.digest);

    // The ledger's own verdict comes first: never auto-sign what would be
    // rejected, and never auto-decline on the strength of a score alone when
    // the request is already dead — either way the member should see it.
    // **A dry run that did not come back says nothing about the request**:
    // the node refuses one for its read budget on a busy box (`check: 429`),
    // or the connection drops. Thrown, it reached the sweep as a failure and
    // the request was handled for the life of the page, decided by nobody and
    // logged by nobody; it is left instead, and asked again at the next poll.
    let chk: Awaited<ReturnType<typeof checkPending>>;
    try {
        chk = await checkPending(entry);
    } catch (e) {
        logLeft(entry, `the dry run did not come back (${String(e)}); asked again at the next poll`);
        return 'left';
    }
    if (!chk.ok) {
        logLeft(entry, `the ledger would refuse it now (${chk.code ?? 'no code'})`);
        return 'left';
    }

    // **What the sale leaves owed to the community**, read as it is decided:
    // the member reads no card for it, so its record line says it. A reading
    // that throws says nothing, and decides nothing either.
    let unpaid: LeftUnpaid | null = null;
    try {
        unpaid = band === 'accept' ? signedLeftUnpaid(tx, me, reading, chk.booked, via) : null;
    } catch {
        unpaid = null;
    }

    // **Kept before the signature is sent**, so nothing judged meanwhile reads
    // the buyer as if it had not been made, and kept if it fails (`granted`).
    // A repayment grants nothing.
    const amount = grantedAmount(tx);
    if (band === 'accept' && !repayment && amount !== null) recordGrant(entry, me, debtor, amount);
    // Filed under the identity that signs, as it stands when it signs.
    const filing = filingOf(me);
    const ok = band === 'accept' ? await signPending(entry) : await declinePending(entry);
    if (!ok) return 'failed';
    const label = repayment ? null : labelOf(reading, risk, via);
    // **What the record line says of the buyer's default**, read off the row
    // decided on and the rows this device holds (`lib/inDefault.ts`).
    const inDefault = repayment
        ? null
        : inDefaultOf(debtor, reading.row, via === null && sealsOthers(reading), reading.net?.dust ?? 0, [
              ...get(contractsList),
              ...(reading.book?.owed ?? []),
          ]);
    recordDecision(filing, {
        digest: entry.digest,
        band,
        risk,
        debtor,
        repayment,
        ...(covered ? { covered } : {}),
        ...(label ? { label } : {}),
        ...(unpaid ? { unpaid } : {}),
        ...(inDefault ? { inDefault } : {}),
        tx: entry.tx,
        at: Date.now(),
    });
    // A signature GRANTED credit in the member's name while they were not
    // watching; a decline gave nothing away and left nothing to collect.
    // Deliberately NOT awaited: the decision is made and recorded, and a
    // notification that never comes back would stall the sweep behind it —
    // the engine's own "a call that never returns is not an error". It logs
    // its own failures and answers to nobody here.
    if (band === 'accept') void notifySigned(entry.tx);
    return band === 'accept' ? 'signed' : 'declined';
}

/** Apply the policy to everything currently awaiting this device. */
async function sweep(entries: PendingEntryView[]): Promise<void> {
    try {
        await settleGrants();
    } catch {
        // Nothing released is the safe side: a grant still kept holds requests.
    }
    // **A node that took a call and never answered it is asked once a sweep**:
    // every dry run, signature and decline waits `api::POOL_POST_TIMEOUT_MS`,
    // so the same silence met by each request in turn held the rule for that
    // long times as many as waited. Once one ran out its deadline the rest are
    // not asked, not claimed, and so still there for the next sweep: none is
    // signed, declined or dropped.
    const silent = poolDeadlinesMissed();
    for (const e of entries) {
        if (handled.has(e.digest)) continue;
        if (poolDeadlinesMissed() !== silent) {
            const waiting = entries.filter((x) => !handled.has(x.digest)).length;
            console.warn(
                `[autosign] the node did not answer in time; ${waiting} undecided request(s) left for the next poll, not asked before it`,
            );
            break;
        }
        // Claim the digest before awaiting, so the next poll cannot race it.
        handled.add(e.digest);
        taken.add(e.digest);
        let outcome: AutoOutcome = 'failed';
        try {
            outcome = await processEntry(e);
        } catch (err) {
            // Past the dry run, a throw may come from a signature on its way:
            // not asked again, as a refused one is not, but never in silence.
            console.warn(`[autosign] ${e.digest.slice(0, 12)} not decided, and not asked again on this page: ${String(err)}`);
            outcome = 'failed';
        }
        if (outcome === 'left') handled.delete(e.digest);
        if (outcome === 'left' || outcome === 'failed') taken.delete(e.digest);
    }
}

let unsubscribe: (() => void) | null = null;
let unsubscribeActor: (() => void) | null = null;
let unsubscribeFiling: (() => void) | null = null;
let running = false;

/** Start applying the policy to the pending pool. Idempotent. */
export function startAcceptance(): void {
    if (unsubscribe) return;
    unsubscribeActor = currentActorId.subscribe(() => {
        handled.clear();
        taken.clear();
        uncorroborated.clear();
    });
    // The list shown follows the identity: the actor, the secret held for it
    // and the chain declared.
    let shown: Filing | null = null;
    unsubscribeFiling = actingFiling().subscribe((filing) => {
        if (shown !== null && sameFiling(shown, filing)) return;
        shown = filing;
        autoDecisions.set(loadDecisions(filing));
    });
    unsubscribe = pendingView.subscribe((p) => {
        const entries = p?.awaiting_me ?? [];
        if (entries.length === 0 || running) return;
        // Wait for a first full poll: scoring against an empty members list
        // would read every counterparty as unknown anyway.
        if (!get(firstLoadDone) || !get(nodeUp)) return;
        running = true;
        void sweep(entries).finally(() => {
            running = false;
        });
    });
}

export function stopAcceptance(): void {
    unsubscribe?.();
    unsubscribeActor?.();
    unsubscribeFiling?.();
    unsubscribe = null;
    unsubscribeActor = null;
    unsubscribeFiling = null;
    handled.clear();
    taken.clear();
    uncorroborated.clear();
    granted.clear();
}
