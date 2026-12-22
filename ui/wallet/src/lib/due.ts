/**
 * **A debt that is about to fall due, or has.** The one thing a wallet must
 * say without being asked.
 *
 * The Contracts page shows "due in N days" beside each record, and nothing
 * brings a member to that page. In the civitas pilots every default whose
 * debtor held the cash was a debtor nobody had told, and the run that told
 * people what fell due recorded none. A reminder is not advice about whether
 * to pay — it is the date, which the ledger holds and the member does not.
 *
 * Two states, each announced once per contract: **falling due**, within
 * `DUE_SOON_EPOCHS` of maturity, and **past due**, once the sweep has marked
 * it or the clock has passed it. A contract that was announced as falling
 * due is announced again when it passes — that is a different sentence — and
 * never a third time. Announced on the waiting channel, since a debt due is
 * something only the member can act on, and shown at the top of My Contracts
 * as a short block ahead of the full list.
 *
 * Each notice says how the debt is paid as well as when: **by selling, to
 * anybody**. Whatever the member is paid for a sale pays down what they owe
 * before it becomes their balance — the part owed to the community first,
 * then an IOU to its holder — earliest due first, so nobody has to buy
 * anything back from them. And to whom it is owed, since a covered part and
 * an IOU are two different creditors (`ContractView.owed`).
 *
 * **And a first purchase the member stands behind** (`ContractView.guarantor`,
 * served to it as a party to the risk), falling due within the same window:
 * still unpaid when its day closes, what is not carried lands on the member
 * (`loss::substitute_guarantor`), its negative debt paying it first. A civitas
 * inviter that stood behind a newcomer's 395.80 declined, the day before it
 * fell due, a purchase from that newcomer that would have paid 236.64 of it,
 * and the next day lost its 95.73 balance and owed the community 300.07: the
 * row's card said so, on a page nothing had brought it to.
 */

import { get, writable } from 'svelte/store';
import { _ as _t } from 'svelte-i18n';

import type { ContractView, MemberDetail } from './api';
import type { PaymentLine } from './trade';
import { currentActorId } from './actors';
import { CHANNEL_WAITING, notifyIfAway } from './background';
import { actingFiling, filedUnder, fileUnder, type Filing } from './filing';
import { memberName } from './display';
import { epochDate } from './epoch';
import { listsBeneficiaries } from './lapse';
import { contractsList, networkView } from './node';
import { formatNumber } from '../common/functions';
import { MINOR, toMinor } from './repay';

/** How many epochs ahead a maturity counts as falling due. */
export const DUE_SOON_EPOCHS = 3;

/** `behind`: a first purchase the member stands behind, falling due. */
export type DueState = 'soon' | 'past' | 'behind';

export interface DueNotice {
    contract: ContractView;
    state: DueState;
    /** Epochs until maturity; zero on the due day, negative once past it. */
    left: number;
}

/**
 * My debts that are falling due or past due, and the first purchases I stand
 * behind that fall due, nearest first. Pure: the contracts, who I am, and the
 * clock.
 *
 * Past due is the ledger's word where it has said one (`expired`) and the
 * clock's where it has not yet — the sweep marks a contract at the boundary,
 * so between maturity and the next boundary an `active` debt is past due in
 * every sense but the record's. A first purchase I stand behind is said up to
 * its day and not past it: what the sweep lands on me is my own share then,
 * said as mine.
 */
export function dueNotices(contracts: ContractView[], me: number | null, epoch: number): DueNotice[] {
    if (me === null) return [];
    const out: DueNotice[] = [];
    for (const c of contracts) {
        const left = c.maturity_epoch - epoch;
        if (c.guarantor === me && c.debtor !== me) {
            if (c.status === 'active' && behindAmount(c) > 0 && left >= 0 && left <= DUE_SOON_EPOCHS) {
                out.push({ contract: c, state: 'behind', left });
            }
            continue;
        }
        if (c.debtor !== me || c.outstanding <= 0) continue;
        if (c.status === 'expired' || (c.status === 'active' && left < 0)) {
            out.push({ contract: c, state: 'past', left });
        } else if (c.status === 'active' && left <= DUE_SOON_EPOCHS) {
            out.push({ contract: c, state: 'soon', left });
        }
    }
    return out.sort((a, b) => a.left - b.left || a.contract.id - b.contract.id);
}

/**
 * **What lands on the member that stands behind a first purchase** if it is
 * not paid (`loss::substitute_guarantor`): the part the community covered,
 * still owed to it, or the whole of a piece carried over (`sale::carry`),
 * which is all covered and goes back to the community unpaid. An IOU part is
 * its seller's and never the guarantor's.
 */
export function behindAmount(c: ContractView): number {
    return owedToWhom(c).kind === 'carried' ? c.outstanding : (c.community_part ?? 0);
}

/**
 * **The debt of mine that falls due first**, among the rows I owe: what My
 * Wallet names under a debt above zero, so the figure says when as well as
 * how much. `past` on the same reading as `dueNotices` — the ledger's word
 * where it has said one, the clock's where it has not yet; an unknown clock
 * (`epoch` null) trusts the ledger alone. Null when nothing is open.
 *
 * `dueTotal` is every open row that falls due on that row's date, the figure
 * said beside the date: "8.00 of it falls due on" a day three rows share
 * named one of them.
 */
export function nextDue(
    owes: readonly ContractView[] | null | undefined,
    epoch: number | null | undefined,
): { contract: ContractView; past: boolean; pastTotal: number; dueTotal: number } | null {
    const known = typeof epoch === 'number' && Number.isFinite(epoch);
    const isPast = (c: ContractView) => c.status === 'expired' || (known && c.maturity_epoch < (epoch as number));
    const open = (owes ?? []).filter((c) => c.outstanding > 0 && (c.status === 'active' || c.status === 'expired'));
    let first: ContractView | null = null;
    // **Everything past due, not the first row of it**: "You owe 60.35, and
    // 48.80 of it is past due" read the earliest row alone where three were.
    let pastMinor = 0;
    for (const c of open) {
        if (isPast(c)) pastMinor += toMinor(c.outstanding);
        if (first === null || c.maturity_epoch < first.maturity_epoch || (c.maturity_epoch === first.maturity_epoch && c.id < first.id)) {
            first = c;
        }
    }
    if (first === null) return null;
    const day = first.maturity_epoch;
    const dueMinor = open.reduce((sum, c) => (c.maturity_epoch === day ? sum + toMinor(c.outstanding) : sum), 0);
    return { contract: first, past: isPast(first), pastTotal: pastMinor / MINOR, dueTotal: dueMinor / MINOR };
}

/** What one notice is announced under: once per contract per state. */
export function noticeKey(n: DueNotice): string {
    return `${n.contract.id}:${n.state}`;
}

/**
 * Which of these notices have not been announced yet, given what has. Pure,
 * so the dedupe rule is testable without a store.
 */
export function unannounced(notices: DueNotice[], announced: Set<string>): DueNotice[] {
    return notices.filter((n) => !announced.has(noticeKey(n)));
}

/**
 * Announced keys, persisted and bounded, so a restart re-announces nothing
 * and a device that is restarted often is not told the same due date every
 * morning. Keys of contracts no longer due are forgotten. **Filed under the
 * identity told** (`filing.ts`): a contract id is a row of one ledger, so
 * another identity's contract of the same id is not silenced by this one's.
 */
const KEY = 'edet-due-announced';
const MAX_ANNOUNCED = 200;

function load(filing: Filing | null): Set<string> {
    const keys = filedUnder(KEY, filing);
    return Array.isArray(keys) ? new Set(keys.filter((k): k is string => typeof k === 'string').slice(0, MAX_ANNOUNCED)) : new Set();
}

function save(filing: Filing | null, keys: Set<string>): void {
    if (filing === null) return;
    fileUnder(KEY, filing, [...keys].slice(-MAX_ANNOUNCED));
}

/** What My Contracts shows above the list: the current notices. */
export const dueNow = writable<DueNotice[]>([]);

let announced = new Set<string>();
/** The identity `announced` is filed under. */
let told: Filing | null = null;
let unsubscribers: Array<() => void> = [];

/**
 * **To whom a row is owed**, as its parts say: the community, its creditor,
 * or both — the covered part of a purchase to the community and the rest to
 * the seller. A leg past its date is its own case: a seed member's share of a
 * default, lent over the term after its date a slice each day, by the reserve,
 * then by seed members' balances, then by the parts of every balance past
 * their stamp, then by every balance in proportion to what it holds, so what
 * has been lent is owed back to them (`lending`, the row's creditor
 * part, `ContractView.lent`) and the rest is still owed to the community; all
 * of it lent, the row is `levy`. It is the seed member's own debt and names it
 * where a creditor would stand, so read as a creditor's row it would say the
 * seed member owes itself. A piece of a covered purchase that fell due unpaid
 * and was carried over (`sale::carry`) is owed to the member whose negative
 * debt paid the community for it, for one more term, its slice of the cover
 * kept: active, covered and owed to its creditor, which no IOU is
 * (`carried`). Pure, so the six cases are testable.
 */
export type OwedTo =
    | { kind: 'community' }
    | { kind: 'creditor' }
    | { kind: 'carried' }
    | { kind: 'levy' }
    | { kind: 'lending'; lent: number; community: number }
    | { kind: 'both'; community: number; creditor: number };

/**
 * **What the levy has lent of a leg**: `ContractView.lent` where the node
 * serves it, and otherwise the creditor part of a row owed to the community,
 * which on a leg is the same figure (`community_part = outstanding − lent`).
 * Zero for every row that is not a leg past its date.
 */
export function lentPart(c: Pick<ContractView, 'owed' | 'creditor_part'> & { lent?: number }): number {
    if (c.owed === 'levy') return c.creditor_part ?? 0;
    if (c.owed !== 'community') return 0;
    if (typeof c.lent === 'number' && Number.isFinite(c.lent)) return Math.max(0, c.lent);
    return Math.max(0, c.creditor_part ?? 0);
}

/**
 * **A seed member's own lent leg**: a `levy` row that names `me` as its
 * debtor and its creditor at once, with something left on it — a leg the
 * levy has lent all of, over the term after its date. What it owes goes back
 * to the members who lent it, its sales pay it before anything else, and
 * until it is paid it is a default on its record — so the wallet shows it
 * under what the member owes, in those words (`ContractCard`).
 */
export function ownLentLeg(
    c: Pick<ContractView, 'owed' | 'debtor' | 'creditor' | 'outstanding'>,
    me: number | null | undefined,
): boolean {
    return typeof me === 'number' && c.owed === 'levy' && c.debtor === me && c.creditor === me && c.outstanding > 0;
}

/**
 * **A seed member's share of a default, owed to the community**: a row whose
 * debtor stands where its creditor would (`Owed::Community`), in its term or
 * partly lent. Its parties are that member and the community, so wherever a
 * contract's parties are drawn the community is named as the party owed,
 * never the member twice. A `levy` row, lent whole, is owed back to the
 * members who lent it, and keeps its two names.
 */
export function legOwedToCommunity(c: Pick<ContractView, 'owed' | 'debtor' | 'creditor'>): boolean {
    return c.owed === 'community' && typeof c.debtor === 'number' && c.debtor === c.creditor;
}

/**
 * **A member's own leg, in its term**: its share of a default it stood behind
 * — as the seed member whose seed carried it, or as the member that invited
 * the defaulter — owed to the community for a term and paid by its sales,
 * nothing of it lent yet. Its row names the member on both sides, and the
 * card's head names the community as the party owed (`legOwedToCommunity`);
 * it is not an ordinary debt to the community: past its date nobody steps in
 * for it, the community's reserve
 * and then every holder of negative debt lend it a slice each day over the
 * term after it (`sale::levy_legs`), owed back to them as it is lent
 * (`ownPartlyLentLeg`) and `levy` once all of it is (`ownLentLeg`). The
 * wallet says so where it is listed and in the notice that it falls due, or
 * the member reads the purchase's sentence ("the seed members step in") on
 * the one row they are the seed member of.
 */
export function ownLeg(
    c: Pick<ContractView, 'owed' | 'debtor' | 'creditor' | 'outstanding' | 'creditor_part'> & { lent?: number },
    me: number | null | undefined,
): boolean {
    return (
        typeof me === 'number' &&
        c.owed === 'community' &&
        c.debtor === me &&
        c.creditor === me &&
        c.outstanding > 0 &&
        lentPart(c) <= 0
    );
}

/**
 * **A member's own leg, partly lent**: past its date, the levy lends it a
 * slice each day over the term after it, so part of it is owed back to the
 * members who lent it and the rest is still owed to the community. Read by
 * its parts it is a row owed to the community and to a creditor, and the
 * creditor is the member itself: "partly covered" and "an IOU to you". The
 * wallet says what is owed back beside what is still owed to the community
 * (`owedToWhom`'s `lending`).
 */
export function ownPartlyLentLeg(
    c: Pick<ContractView, 'owed' | 'debtor' | 'creditor' | 'outstanding' | 'creditor_part'> & { lent?: number },
    me: number | null | undefined,
): boolean {
    return (
        typeof me === 'number' &&
        c.owed === 'community' &&
        c.debtor === me &&
        c.creditor === me &&
        c.outstanding > 0 &&
        lentPart(c) > 0
    );
}

export function owedToWhom(
    c: Pick<ContractView, 'community_part' | 'creditor_part'> & {
        owed?: ContractView['owed'];
        lent?: number;
        covered?: boolean;
        status?: ContractView['status'];
    },
): OwedTo {
    if (c.owed === 'levy') return { kind: 'levy' };
    if (c.owed === 'creditor' && c.covered === true && c.status === 'active') return { kind: 'carried' };
    const community = c.community_part ?? 0;
    const creditor = c.creditor_part ?? 0;
    // A row owed to the community with a creditor part is a leg the levy is
    // lending: no purchase is owed `community`.
    if (c.owed === 'community' && creditor > 0) {
        return { kind: 'lending', lent: lentPart({ owed: 'community', creditor_part: creditor, lent: c.lent }), community };
    }
    if (community > 0 && creditor > 0) return { kind: 'both', community, creditor };
    return community > 0 ? { kind: 'community' } : { kind: 'creditor' };
}

/**
 * **What a receipt pays before its receiver holds any of it**
 * (`sale::receive`): every live row the receiver owes, earliest due first
 * (`maturity_epoch`, then the id); on a leg — a row naming its own debtor —
 * what the levy lent of it first, owed back to the members who lent it, then
 * what it still owes the community; on any other row the part owed to the
 * community before its creditor's. What is left is the receiver's, as
 * negative debt. A seller read "paid to you now" over a receipt that went
 * whole to what members had lent on its leg, and a defaulter "you are paid in
 * full" over one that went to its default.
 *
 * Kinds, in the order the walk first reaches them: `lent` (a leg's part the
 * levy lent), `leg` (a leg's part still owed to the community), `default` (a
 * row of its own in default), `debt` (any other). Null where the receiver
 * owes nothing, or nothing is paid now. `parts` is null where the walk cannot
 * be known exactly, and the card says only that the receipt pays what is owed
 * first: the receipt is a bound (`received` null), the receiver lists
 * beneficiaries, whose shares come out of it after its debts due soon
 * (`sale::split`), or its rows do not add up to the debt the node serves.
 * `netted` is what a purchase nets first against the receiver's IOUs to its
 * buyer (`paymentLine`'s `nets`), off those rows earliest due first, as the
 * ledger nets them before the receipt walks the rest.
 */
export type FirstPayKind = 'lent' | 'leg' | 'default' | 'debt';

export interface ReceiptFirst {
    parts: { kind: FirstPayKind; amount: number }[] | null;
    /** What is left to the receiver; null where `parts` is. */
    left: number | null;
}

/** The receiver's live rows, earliest due first, the id breaking a tie
 *  (`sale::obligations`). */
function liveRows(owes: readonly ContractView[] | null | undefined, me: number): ContractView[] {
    return (owes ?? [])
        .filter((c) => c.debtor === me && c.outstanding > 0 && (c.status === 'active' || c.status === 'expired'))
        .sort((a, b) => a.maturity_epoch - b.maturity_epoch || a.id - b.id);
}

/** Whether those rows add up to the debt the node serves, within a minor
 *  unit: a list the node cut short is not the whole walk. */
function addsUp(rows: readonly ContractView[], debt: number | null | undefined): boolean {
    const owed = rows.reduce((s, c) => s + toMinor(c.outstanding), 0);
    return typeof debt === 'number' && Math.abs(owed - toMinor(debt)) <= 1;
}

/** What a purchase nets off the receiver's IOUs to its buyer, row by row in
 *  minor units, earliest due first (`repay.ts::owedTo`'s order), before the
 *  receipt walks anything. */
function netOff(rows: readonly ContractView[], netted: { creditor: number; amount: number } | null | undefined): Map<number, number> {
    const off = new Map<number, number>();
    let toNet = netted ? toMinor(netted.amount) : 0;
    for (const c of rows) {
        if (toNet <= 0) break;
        if (!netted || c.creditor !== netted.creditor || c.creditor === c.debtor) continue;
        const take = Math.min(toNet, toMinor(c.in_kind ?? c.creditor_part ?? 0));
        off.set(c.id, take);
        toNet -= take;
    }
    return off;
}

/** What a receipt of `received` minor units pays on each row, in minor units
 *  (`sale::receive`): on a leg what the levy lent, then what the community is
 *  owed; on any other row the community's part, then the creditor's less what
 *  netted. */
function walk(
    rows: readonly ContractView[],
    off: Map<number, number>,
    received: number,
): { row: ContractView; lent: number; community: number; creditor: number }[] {
    let left = received;
    return rows.map((c) => {
        const community = toMinor(c.community_part ?? 0);
        const creditor = Math.max(0, toMinor(c.creditor_part ?? 0) - (off.get(c.id) ?? 0));
        const leg = c.creditor === c.debtor;
        const lent = leg ? Math.min(left, creditor) : 0;
        left -= lent;
        const toCommunity = Math.min(left, community);
        left -= toCommunity;
        const toCreditor = leg ? 0 : Math.min(left, creditor);
        left -= toCreditor;
        return { row: c, lent, community: toCommunity, creditor: toCreditor };
    });
}

export function receiptPaysFirst(o: {
    owes: readonly ContractView[] | null | undefined;
    me: number;
    /** The receiver's debt as served: its live rows must add up to it. */
    debt: number | null | undefined;
    /** What the receipt is, exactly, or null where only a bound is known. */
    received: number | null;
    netted?: { creditor: number; amount: number } | null;
    /** Whether the receiver lists beneficiaries; null where it is not served. */
    listing: boolean | null;
}): ReceiptFirst | null {
    const rows = liveRows(o.owes, o.me);
    if (o.received !== null && toMinor(o.received) === 0) return null;
    if (rows.length === 0) return (o.debt ?? 0) > 0 ? { parts: null, left: null } : null;
    if (o.received === null || o.listing !== false || !addsUp(rows, o.debt)) {
        return { parts: null, left: null };
    }
    let left = toMinor(o.received);
    const paid = new Map<FirstPayKind, number>();
    const pay = (kind: FirstPayKind, minor: number) => {
        if (minor > 0) paid.set(kind, (paid.get(kind) ?? 0) + minor);
    };
    for (const p of walk(rows, netOff(rows, o.netted), left)) {
        if (p.row.creditor === p.row.debtor) {
            pay('lent', p.lent);
            pay('leg', p.community);
        } else {
            pay(p.row.status === 'expired' ? 'default' : 'debt', p.community + p.creditor);
        }
        left -= p.lent + p.community + p.creditor;
    }
    if (paid.size === 0) return null;
    return { parts: [...paid].map(([kind, minor]) => ({ kind, amount: minor / MINOR })), left: left / MINOR };
}

/**
 * **What a sale leaves owed to the community that falls due by the last IOU
 * it pays down.** A purchase nets what its seller owes the buyer first, and
 * only the negative debt the seller is then paid reaches a debt to the
 * community (`receiptPaysFirst`'s walk), so a seller owing its buyer an IOU
 * and the community a debt due no later can sell that buyer the whole IOU and
 * pay the community nothing (`sale/`).
 *
 * Read off the seller's own rows: null where they do not add up to the debt
 * served, where nothing nets, or where nothing owed to the community and due
 * by the latest row netted is left. `exact` where the receipt is known
 * (`received`) and no beneficiary can take a share of it (none listed, or
 * nothing received): `amount` is what the sale leaves. Otherwise the walk
 * takes the least the receipt can be (`receivedAtLeast`, nothing where a
 * beneficiary may share it), and `amount` is all the seller owes the
 * community on each row that leaves unpaid, none of which the netting pays.
 */
export interface LeftUnpaid {
    amount: number;
    /** The row's due day, or the earliest of several. */
    due: number;
    rows: number;
    exact: boolean;
}

export function communityLeftUnpaid(o: {
    owes: readonly ContractView[] | null | undefined;
    me: number;
    debt: number | null | undefined;
    received: number | null;
    receivedAtLeast?: number;
    netted: { creditor: number; amount: number } | null;
    listing: boolean | null;
}): LeftUnpaid | null {
    if (!o.netted || toMinor(o.netted.amount) <= 0) return null;
    const rows = liveRows(o.owes, o.me);
    if (!addsUp(rows, o.debt)) return null;
    const off = netOff(rows, o.netted);
    const netted = rows.filter((c) => (off.get(c.id) ?? 0) > 0);
    if (netted.length === 0) return null;
    const latest = Math.max(...netted.map((c) => c.maturity_epoch));
    const exact = o.received !== null && (toMinor(o.received) === 0 || o.listing === false);
    const receipt = exact ? toMinor(o.received ?? 0) : o.listing === false ? toMinor(o.receivedAtLeast ?? 0) : 0;
    let amount = 0;
    let due = Infinity;
    let count = 0;
    for (const p of walk(rows, off, receipt)) {
        const owed = toMinor(p.row.community_part ?? 0);
        if (p.row.maturity_epoch > latest || owed - p.community <= 0) continue;
        amount += exact ? owed - p.community : owed;
        due = Math.min(due, p.row.maturity_epoch);
        count += 1;
    }
    return count === 0 ? null : { amount: amount / MINOR, due, rows: count, exact };
}

/**
 * **`communityLeftUnpaid`, read off a sale's payment line by its seller**
 * (`trade.ts::paymentLine`): the receipt is the price less the IOU, exact
 * where the line is (a dry run's `booked`, the figures themselves, or no IOU
 * left at all) and at least that where the IOU is a bound.
 */
export function lineLeftUnpaid(
    line: PaymentLine,
    seller: Pick<MemberDetail, 'id' | 'owes' | 'debt' | 'beneficiaries'>,
    buyer: number,
): LeftUnpaid | null {
    if (!(line.nets > 0)) return null;
    const paid = line.iou === null ? null : (toMinor(line.rest) - toMinor(line.iou)) / MINOR;
    return communityLeftUnpaid({
        owes: seller.owes,
        me: seller.id,
        debt: seller.debt,
        received: line.covered !== null && (!line.bounds || line.iou === 0) ? paid : null,
        receivedAtLeast: paid ?? 0,
        netted: { creditor: buyer, amount: line.nets },
        listing: listsBeneficiaries(seller),
    });
}

/** **What `communityLeftUnpaid` found, in words**: what the sale leaves, or,
 *  where the receipt is not known, what the netting pays none of. */
export function leftUnpaidPhrase(
    u: LeftUnpaid,
    t: (key: string, opts?: any) => string,
    dateOf: (epoch: number) => string,
): string {
    const amount = formatNumber(u.amount);
    const date = dateOf(u.due);
    if (u.exact) {
        return u.rows > 1
            ? t('payment.leavesUnpaidSeveral', {
                  values: { amount, date },
                  default: `This sale leaves ${amount} you owe the community unpaid, the first of it due ${date}.`,
              })
            : t('payment.leavesUnpaid', {
                  values: { amount, date },
                  default: `This sale leaves the ${amount} you owe the community, due ${date}, unpaid.`,
              });
    }
    return u.rows > 1
        ? t('payment.paysNothingOfSeveral', {
              values: { amount, date },
              default: `That pays nothing of the ${amount} you owe the community, the first of it due ${date}.`,
          })
        : t('payment.paysNothingOf', {
              values: { amount, date },
              default: `That pays nothing of the ${amount} you owe the community, due ${date}.`,
          });
}

/** **A partly lent leg's two parts, in words**: what is owed back to the
 *  members the levy took from, and what is still owed to the community. */
export function lendingPhrase(owed: { lent: number; community: number }, t: (key: string, opts?: any) => string): string {
    const lent = formatNumber(owed.lent);
    const community = formatNumber(owed.community);
    return t('contracts.lendingParts', {
        values: { lent, community },
        default: `${lent} owed back to members, ${community} still owed to the community`,
    });
}

/**
 * **Whether a row falling due has a part the carry may take**
 * (`sale::carry`): an active purchase with a part owed to the community,
 * alone or beside an IOU. Not an IOU (nobody but its creditor stands behind
 * it), not a row already carried over (served `creditor`: carried once), not a
 * leg (served `community`, lent by the levy).
 */
export function carriable(c: Pick<ContractView, 'owed' | 'status' | 'community_part'>): boolean {
    return c.owed === 'purchase' && c.status === 'active' && (c.community_part ?? 0) > 0;
}

/** The phrase a notice names the creditor with (`owedToWhom`). */
export function owedPhrase(c: ContractView, t: (key: string, opts?: any) => string, nameOf: (id: number) => string): string {
    const who = c.creditor === undefined ? '' : nameOf(c.creditor);
    const owed = owedToWhom(c);
    if (owed.kind === 'community') {
        return t('waiting.owedCommunity', { default: 'owed to the community' });
    }
    if (owed.kind === 'levy') {
        return t('waiting.owedLevy', { default: 'owed back to the members who lent your share of a default you stood behind' });
    }
    if (owed.kind === 'lending') return lendingPhrase(owed, t);
    if (owed.kind === 'creditor' || owed.kind === 'carried') {
        return t('waiting.owedCreditor', { values: { who }, default: `owed to ${who}` });
    }
    const community = formatNumber(owed.community);
    const creditor = formatNumber(owed.creditor);
    return t('waiting.owedBoth', {
        values: { community, creditor, who },
        default: `${community} of it owed to the community and ${creditor} to ${who}`,
    });
}

/**
 * **A first purchase the member stands behind, falling due**: whose it is,
 * what of it lands on the member, that the debtor's receipts pay it down —
 * the member's own purchase from them among them — and what lands on the
 * member if it is still unpaid when its day closes. A carried piece is not
 * carried again: it goes back to the community and lands on the member
 * whole (`sale::carry`'s hand-back, then the sweep).
 */
function describeBehind(n: DueNotice, t: (key: string, opts?: any) => string): string {
    const c = n.contract;
    const values = {
        id: c.id,
        name: get(memberName)(c.debtor),
        amount: formatNumber(behindAmount(c)),
        days: n.left,
        date: get(epochDate)(c.maturity_epoch),
    };
    if (carriable(c)) {
        return n.left <= 0
            ? t('waiting.behindBodyToday', {
                  values,
                  default: `Contract #${values.id}: ${values.name}'s first purchase, ${values.amount} of it covered on your standing, falls due today. What they are paid pays it down, by you or any buyer; still unpaid when the day closes, the part the community covered may be carried over a term by members' negative debt, and what is not carried you owe the community, your negative debt paying it first, and they then owe it to you.`,
              })
            : t('waiting.behindBodySoon', {
                  values,
                  default: `Contract #${values.id}: ${values.name}'s first purchase, ${values.amount} of it covered on your standing, falls due on ${values.date}, in ${values.days} days. What they are paid pays it down, by you or any buyer; still unpaid when that day closes, the part the community covered may be carried over a term by members' negative debt, and what is not carried you owe the community, your negative debt paying it first, and they then owe it to you.`,
              });
    }
    return n.left <= 0
        ? t('waiting.behindBodyTodayCarried', {
              values,
              default: `Contract #${values.id}: ${values.name}'s first purchase, ${values.amount} of it covered on your standing and carried over a term, falls due today. What they are paid pays it down, by you or any buyer; still unpaid when the day closes, you owe the community what it covered, your negative debt paying it first, and they then owe it to you.`,
          })
        : t('waiting.behindBodySoonCarried', {
              values,
              default: `Contract #${values.id}: ${values.name}'s first purchase, ${values.amount} of it covered on your standing and carried over a term, falls due on ${values.date}, in ${values.days} days. What they are paid pays it down, by you or any buyer; still unpaid when that day closes, you owe the community what it covered, your negative debt paying it first, and they then owe it to you.`,
          });
}

function describe(n: DueNotice): string {
    const t = get(_t);
    if (n.state === 'behind') return describeBehind(n, t);
    const owed = owedPhrase(n.contract, t, get(memberName));
    const amount = formatNumber(n.contract.outstanding);
    // **A leg falling due is lent, not stepped in for**: the sentence a
    // purchase gets ("marked a default") leaves out who pays it then and that
    // it is still owed. Past its date it is lent a slice each day over the
    // term after it; lent whole, it is said as `levy`.
    const me = get(currentActorId);
    if (n.state === 'soon' && ownLeg(n.contract, me)) {
        const date = get(epochDate)(n.contract.maturity_epoch);
        return n.left <= 0
            ? t('waiting.legBodyToday', {
                  values: { id: n.contract.id, amount },
                  default: `Contract #${n.contract.id}: ${amount}, your share of a default you stood behind, falls due today. What you are paid pays it down; still unpaid when the day closes, the community's reserve and its members' negative debt lend it a slice each day over the term after it, and you owe what they lend back to them.`,
              })
            : t('waiting.legBodySoon', {
                  values: { id: n.contract.id, amount, days: n.left, date },
                  default: `Contract #${n.contract.id}: ${amount}, your share of a default you stood behind, falls due on ${date}, in ${n.left} days. What you are paid pays it down; still unpaid when that day closes, the community's reserve and its members' negative debt lend it a slice each day over the term after it, and you owe what they lend back to them.`,
              });
    }
    if (n.state === 'past' && ownLeg(n.contract, me)) {
        return t('waiting.legBodyPast', {
            values: { id: n.contract.id, amount },
            default: `Contract #${n.contract.id}: ${amount}, your share of a default you stood behind, is past its date: from the next day the community's reserve and its members' negative debt lend it a slice each day for a term, and you owe what they lend back to them. What you are paid pays it down.`,
        });
    }
    const lending = owedToWhom(n.contract);
    if (n.state === 'past' && lending.kind === 'lending' && ownPartlyLentLeg(n.contract, me)) {
        const parts = lendingPhrase(lending, t);
        return t('waiting.legBodyLending', {
            values: { id: n.contract.id, amount, parts },
            default: `Contract #${n.contract.id}: ${amount}, your share of a default you stood behind, is past its date and lent a slice each day: ${parts}. What you are paid pays it down, what is owed back first.`,
        });
    }
    if (n.state === 'past') {
        return t('waiting.dueBodyPast', {
            values: { id: n.contract.id, amount, owed },
            default: `Contract #${n.contract.id}: ${amount}, ${owed}, is past due and marked a default. What you are paid still pays it down, and paid in full the default is cured.`,
        });
    }
    const date = get(epochDate)(n.contract.maturity_epoch);
    // **A covered part falling due may be carried, not defaulted**
    // (`sale::carry`): members' negative debt past its stamp may pay the
    // community for it and hold it a term more, so "marked a default" is said
    // only of what nothing carries. An IOU, and a row already carried over, have
    // no carry ahead of them: their sentence stays.
    if (carriable(n.contract)) {
        return n.left <= 0
            ? t('waiting.dueBodyTodayCovered', {
                  values: { id: n.contract.id, amount, owed },
                  default: `Contract #${n.contract.id}: ${amount}, ${owed}, falls due today. What you are paid pays it down; still unpaid when the day closes, the part the community covered may be carried over a term by members' negative debt, and what is not carried is marked a default.`,
              })
            : t('waiting.dueBodySoonCovered', {
                  values: { id: n.contract.id, amount, owed, days: n.left, date },
                  default: `Contract #${n.contract.id}: ${amount}, ${owed}, falls due on ${date}, in ${n.left} days. What you are paid pays it down; still unpaid when that day closes, the part the community covered may be carried over a term by members' negative debt, and what is not carried is marked a default.`,
              });
    }
    return n.left <= 0
        ? t('waiting.dueBodyToday', {
              values: { id: n.contract.id, amount, owed },
              default: `Contract #${n.contract.id}: ${amount}, ${owed}, falls due today. What you are paid pays it down; still unpaid when the day closes, it is marked a default.`,
          })
        : t('waiting.dueBodySoon', {
              values: { id: n.contract.id, amount, owed, days: n.left, date },
              default: `Contract #${n.contract.id}: ${amount}, ${owed}, falls due on ${date}, in ${n.left} days. What you are paid pays it down; still unpaid when that day closes, it is marked a default.`,
          });
}

function look(): void {
    const me = get(currentActorId);
    const epoch = get(networkView)?.epoch;
    if (epoch === undefined) return;
    const notices = dueNotices(get(contractsList), me, epoch);
    dueNow.set(notices);
    const t = get(_t);
    for (const n of unannounced(notices, announced)) {
        announced.add(noticeKey(n));
        void notifyIfAway(
            n.state === 'past'
                ? t('waiting.duePastTitle', { default: 'A debt of yours is past due' })
                : n.state === 'behind'
                  ? t('waiting.behindTitle', { default: 'A first purchase you stand behind falls due' })
                  : t('waiting.dueSoonTitle', { default: 'A debt of yours falls due' }),
            describe(n),
            CHANNEL_WAITING,
        );
    }
    // Forget what is no longer due, so a contract that is paid and later
    // re-enters nothing is not silenced by its own past.
    const live = new Set(notices.map(noticeKey));
    announced = new Set([...announced].filter((k) => live.has(k)));
    save(told, announced);
}

/** Start announcing what falls due. Idempotent. */
export function startDueNotices(): void {
    if (unsubscribers.length > 0) return;
    const onActor = actingFiling().subscribe((filing) => {
        told = filing;
        announced = load(filing);
        look();
    });
    const onContracts = contractsList.subscribe(() => look());
    const onNetwork = networkView.subscribe(() => look());
    unsubscribers = [onActor, onContracts, onNetwork];
}

export function stopDueNotices(): void {
    for (const u of unsubscribers) u();
    unsubscribers = [];
}

/** Test-only. */
export function resetDueForTests(): void {
    announced = new Set();
    told = null;
    dueNow.set([]);
}
