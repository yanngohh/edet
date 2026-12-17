/**
 * **What a purchase nets, and which purchases are repayments.**
 *
 * Only a balance pays a debt. A debt owed to the COMMUNITY — the covered part
 * of a purchase — is paid down by whatever its debtor is paid next, by
 * anybody; nobody holds it and nobody has to buy anything back. What is left
 * to a creditor is an IOU: paid the same way once the debtor's community part
 * is paid, or NETTED when its holder buys from the debtor, which is the one
 * discharge a purchase makes in kind (`crates/state/src/sale/`).
 *
 * Every purchase nets first what the seller owes the buyer by IOU, the row due
 * EARLIEST first (the id breaking a tie, so a defaulted row, past its date,
 * before every live one; netting it cures it). **Whether a sale is a
 * REPAYMENT is the ledger's reading of the book, never a field**
 * (`sale::repays`): both parties hold accounts and the whole amount nets —
 * every row it reaches but the last closes, the last takes at least its
 * installment floor, and nothing at or below dust is left over. A repayment is
 * free, moves no balance, books nothing and ignores its term. Any other sale
 * nets what it can, with no floor, and pays the rest from the buyer's balance,
 * the community's cover and, past both, an IOU the seller holds
 * (`trade.ts::paymentLine`).
 *
 * This module reads the same book the same way, so a page can say what a
 * purchase nets before anybody signs it, and the acceptance rule can tell a
 * repayment of its member's own IOU, which it signs, from every other sale
 * that only nets, which it holds. Pure: the rows, the amount and dust are the
 * caller's.
 */

import type { ContractView } from './api';

/**
 * Minor units per denomination unit (`crates/kernel/src/constants.rs::MINOR`).
 * Pinned to the Rust source by `__tests__/repay.test.ts`, which reads it.
 */
export const MINOR = 100;

/**
 * A partial repayment takes at least `original / MAX_INSTALLMENTS` off the row
 * it leaves open (`constants.rs::MAX_INSTALLMENTS`, read by
 * `apply::below_installment_floor`). Pinned like `MINOR`.
 */
export const MAX_INSTALLMENTS = 128;

/** `State::to_minor`, for the non-negative amounts a form carries. */
export function toMinor(x: number): number {
    if (!Number.isFinite(x) || x <= 0) return 0;
    const scaled = x * MINOR;
    const nearest = Math.round(scaled);
    if (Math.abs(scaled - nearest) <= 1e-9 * Math.max(nearest, 1)) return nearest;
    return Math.floor(scaled);
}

/** What a row's creditor may take in kind, in minor units (`in_kind`: the
 *  creditor part, less the leg a seed member still owes for the piece); the
 *  creditor part where a node predates the figure, and zero for a row whose
 *  view predates the parts, rather than a guess. */
const iouOf = (c: ContractView): number => toMinor(c.in_kind ?? c.creditor_part ?? 0);

/**
 * What `debtor` owes `creditor` by IOU, which a purchase between them nets:
 * their open and defaulted rows with a creditor's part, earliest due first and
 * the id breaking a tie — the order the ledger walks (`sale::nettable_rows`).
 * A debt to the community is not the buyer's to net, so a row owing its
 * creditor nothing is not here.
 */
export function owedTo(contracts: ContractView[], debtor: number, creditor: number): ContractView[] {
    return contracts
        .filter(
            (c) =>
                c.debtor === debtor &&
                c.creditor === creditor &&
                (c.status === 'active' || c.status === 'expired') &&
                iouOf(c) > 0,
        )
        .sort((a, b) => a.maturity_epoch - b.maturity_epoch || a.id - b.id);
}

/** The total those rows owe their creditor, in major units. */
/**
 * **What others still owe `me` in IOUs**, minor units summed and returned in
 * major units: the creditor part of every open row naming `me` as creditor
 * and somebody else as debtor — a purchase's uncovered part, an IOU, a piece
 * held after a default, a remnant. A row naming its own debtor is a leg, owed
 * to nobody here. What `Exit` gives up: once a member has left, what its
 * debtors pay on these goes to the community's reserve (`sale::receive`).
 */
export function iousHeldBy(rows: readonly ContractView[] | null | undefined, me: number | null | undefined): number {
    if (typeof me !== 'number') return 0;
    let minor = 0;
    for (const c of rows ?? []) {
        if (c.creditor !== me || c.debtor === me) continue;
        if (c.status !== 'active' && c.status !== 'expired') continue;
        if (c.owed === 'levy' || c.owed === 'paid') continue;
        minor += toMinor(Math.max(0, c.creditor_part ?? 0));
    }
    return minor / MINOR;
}

export function totalOwed(rows: ContractView[]): number {
    return rows.reduce((s, c) => s + iouOf(c), 0) / MINOR;
}

/** The installment floor of a row, in major units, rounded UP to the minor
 *  grid: the least a payment that leaves it open may take. */
export function installmentFloor(c: ContractView): number {
    return Math.ceil(toMinor(c.original) / MAX_INSTALLMENTS) / MINOR;
}

/**
 * The floor the ledger asks of a partial take (`apply::below_installment_floor`):
 * below it when it leaves the row open and is less than `original /
 * MAX_INSTALLMENTS`. Read against the whole row, as the ledger reads it.
 */
function belowFloor(c: ContractView, take: number): boolean {
    return take < toMinor(c.outstanding) && take * MAX_INSTALLMENTS < toMinor(c.original);
}

/**
 * **Is a sale of `amount` against these rows a repayment?** `sale::repays`,
 * walked over `owedTo`'s rows for the seller toward the buyer. The caller
 * answers the other half — both parties hold accounts — by naming members.
 */
export function repays(rows: ContractView[], amount: number, dust = 0): boolean {
    const floor = toMinor(dust);
    let left = toMinor(amount);
    if (left <= floor) return false;
    for (const c of rows) {
        if (left <= floor) return false;
        const owed = iouOf(c);
        const take = Math.min(left, owed);
        if (take < owed && belowFloor(c, take)) return false;
        left -= take;
        if (left === 0) return true;
    }
    return false;
}

/**
 * What an ORDINARY sale nets against these rows: the dry pass `sale::sale`
 * runs before anything moves — earliest due first, up to the amount, with no
 * installment floor — in major units.
 */
export function nettable(rows: ContractView[], amount: number): number {
    const total = toMinor(amount);
    let netted = 0;
    for (const c of rows) {
        const left = total - netted;
        if (left <= 0) break;
        netted += Math.min(iouOf(c), left);
    }
    return netted / MINOR;
}

/**
 * **What a purchase of `amount` from a debtor of the buyer's nets**, over the
 * seller's IOUs toward the buyer:
 *
 *   - `nothing`: no amount above dust, or no IOU between them;
 *   - `repayment`: it only nets — free, moves no balance, ignores its term;
 *   - `nets`: it nets all of it but is not a repayment — a part payment under
 *     the installment floor of the row it stops on (`floor` names that row
 *     and the least it would take), or a remainder at or below dust — so it
 *     is an ordinary sale: bonded, and still moving no balance;
 *   - `rest`: more than is owed by IOU — it nets `nets`, and `rest` is paid
 *     like any purchase: from the buyer's balance, then the community's
 *     cover, then an IOU the seller holds (`trade.ts::paymentLine`).
 */
export type SaleOutcome =
    | { kind: 'nothing'; owed: number }
    | { kind: 'repayment'; owed: number }
    | { kind: 'nets'; owed: number; floor: { row: ContractView; min: number } | null }
    | { kind: 'rest'; owed: number; nets: number; rest: number };

export function saleOutcome(rows: ContractView[], amount: number, dust = 0): SaleOutcome {
    const owed = totalOwed(rows);
    const total = toMinor(amount);
    if (rows.length === 0 || total <= toMinor(dust)) return { kind: 'nothing', owed };
    if (repays(rows, amount, dust)) return { kind: 'repayment', owed };
    const nets = nettable(rows, amount);
    if (total > toMinor(nets) + toMinor(dust)) {
        return { kind: 'rest', owed, nets, rest: (total - toMinor(nets)) / MINOR };
    }
    return { kind: 'nets', owed, floor: floorBinding(rows, total, toMinor(dust)) };
}

/** The row a payment of `total` minor units stops on, when it leaves that row
 *  open below its installment floor — walked as `repays` walks, so a payment
 *  that fails on a remainder at or below dust names no row. */
function floorBinding(rows: ContractView[], total: number, dust: number): { row: ContractView; min: number } | null {
    let left = total;
    for (const c of rows) {
        if (left <= dust) return null;
        const owed = iouOf(c);
        const take = Math.min(left, owed);
        if (take < owed) {
            return belowFloor(c, take) ? { row: c, min: installmentFloor(c) } : null;
        }
        left -= take;
        if (left <= 0) return null;
    }
    return null;
}

/** The member a `Party` names by id, or null — a party named by key is one the
 *  wallet cannot place in the book. */
const memberOf = (p: unknown): number | null =>
    p && typeof p === 'object' && 'Member' in p && typeof (p as { Member: unknown }).Member === 'number'
        ? (p as { Member: number }).Member
        : null;

/**
 * **What this transaction nets between its parties**, read the ledger's way
 * against the rows the caller holds (`contracts`): the `saleOutcome` of a
 * `Sale` naming two members, or null — for anything else, and for a party
 * named by key, which the wallet cannot place in the book. Rows the caller
 * does not hold read as "nothing owed", so a caller that acts on a repayment
 * (the acceptance rule) asks only where it holds the seller's book, and holds
 * the request otherwise. **A sale that carries a panel is never a free
 * repayment** (`sale::sale` takes that path only with no panel): it nets the
 * same rows and records a closed row for the panel's window, so it reads as
 * one that only nets.
 */
export function saleOutcomeOf(
    tx: Record<string, any> | null | undefined,
    contracts: ContractView[],
    dust = 0,
): SaleOutcome | null {
    const b = tx && typeof tx === 'object' ? tx.Sale : undefined;
    if (!b) return null;
    const seller = memberOf(b.seller);
    const buyer = memberOf(b.buyer);
    if (seller === null || buyer === null || seller === buyer) return null;
    if (typeof b.amount !== 'number' || !Number.isFinite(b.amount)) return null;
    const outcome = saleOutcome(owedTo(contracts, seller, buyer), b.amount, dust);
    return b.arb && outcome.kind === 'repayment' ? { kind: 'nets', owed: outcome.owed, floor: null } : outcome;
}

/** Is this transaction a repayment — free, moving no balance? */
export function isRepayment(tx: Record<string, any> | null | undefined, contracts: ContractView[], dust = 0): boolean {
    return saleOutcomeOf(tx, contracts, dust)?.kind === 'repayment';
}

/**
 * Does this sale net all of its amount against what the seller owes the
 * buyer by IOU, moving no balance and booking nothing? A repayment, or an
 * ordinary sale that still only nets (a part payment under the floor, which
 * is bonded). Either way the seller is paying the buyer back in kind, and
 * there is no payment, date or term to describe.
 */
export function netsEntirely(tx: Record<string, any> | null | undefined, contracts: ContractView[], dust = 0): boolean {
    const kind = saleOutcomeOf(tx, contracts, dust)?.kind;
    return kind === 'repayment' || kind === 'nets';
}
