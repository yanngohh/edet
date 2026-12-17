/**
 * **Whether this member's standing carries one more account.**
 *
 * A trade that names a key with no row seats that row, and the seat is held
 * out of the SPONSOR's reach — one SEAT unit (`SeatFraction × v_base`, a dial
 * apart from the bond unit that prices writes), for as long as the row
 * exists. The reach is the seed's alone: negative debt the member holds
 * counts toward its write headroom and seats nobody.
 * The ledger refuses the trade at signing when the reach is short, but by
 * then the offer has gone out: in the civitas pilots six sponsors with no
 * reach opened 126 first-trade offers, and the newcomers tried to sign them
 * every day for a refusal that was never theirs to fix. So the question is
 * asked where the offer is composed, in the wallet's own words.
 */

import type { OperationBondView } from './api';
import { toMinor } from './repay';

/**
 * **What one seat holds of the reach**: the served seat unit, or the bond
 * unit from a node that predates the separation, where a seat cost one.
 * Null where neither is served above zero.
 */
export function seatUnit(bond: OperationBondView | null | undefined): number | null {
    if (!bond) return null;
    const seat = bond.seat_unit;
    if (typeof seat === 'number') return seat > 0 ? seat : null;
    return bond.unit > 0 ? bond.unit : null;
}

/**
 * How many more newcomers the standing carries; null while it is unknown.
 * The member's own reach, plus the rows its buyers' reach carries for it: a
 * seller who only sells seats its customers on the members who owe it.
 */
export function seatsLeft(bond: OperationBondView | null | undefined): number | null {
    const unit = seatUnit(bond);
    if (!bond || unit === null) return null;
    return Math.floor(bond.seat_reach / unit) + (bond.seats_drawable ?? 0);
}

/**
 * **Can this member sponsor a seat of their own right now?** The gate asks
 * BOTH budgets of one member before it takes a seat on them
 * (`bond::due_with_cache`): the seat reach carries one row — one SEAT unit —
 * and the work headroom covers the bond the trade itself reserves —
 * `workBond`, one BOND unit for a trade. A member with reach and no headroom
 * is not a sponsor, and neither is one whose headroom is a balance and whose
 * reach carries no seat: the trade then draws on a member who owes them, or
 * is refused `ET-BND-001`, the refusal that ARMS the forfeiture counter.
 * Compared on the minor grid the gate charges in.
 */
export function ownSeatNow(bond: OperationBondView, workBond: number = bond.unit): boolean {
    const unit = seatUnit(bond);
    if (unit === null) return false;
    return Math.floor(bond.seat_reach / unit) >= 1 && toMinor(bond.headroom) >= toMinor(workBond);
}

/**
 * **How many newcomers this member can bring in now**: its own seats while
 * its work headroom pays the bond a seating trade sets aside (`ownSeatNow`),
 * and the ones its buyers' reach carries for it — the count the home and a
 * code's card show. Null while it is unknown.
 *
 * `seatsLeft` counts every seat the reach carries, and a default holds none
 * of them: the seat layer reads no credit hold. What a defaulter cannot pay is
 * the bond, since its headroom is that reach less what it owes. An invited
 * newcomer in default, its reach its inviter's guarantee, read "Newcomers you
 * can bring in: 5" with every one of them refused `ET-BND-001`
 * (`a_defaulter_keeps_its_seats_and_takes_none_until_it_pays`); the seats
 * that wait are said once, in the count's help (`seatsWaiting`).
 */
export function seatsNow(bond: OperationBondView | null | undefined, workBond?: number): number | null {
    const unit = seatUnit(bond);
    if (!bond || unit === null) return null;
    const own = ownSeatNow(bond, workBond ?? bond.unit) ? Math.floor(bond.seat_reach / unit) : 0;
    return own + (bond.seats_drawable ?? 0);
}

/**
 * **The seats of its own a member's reach carries and it cannot take today**,
 * because its headroom does not pay the bond beside one: what `seatsLeft`
 * counts beyond `seatsNow`. Zero where none wait or nothing is known.
 */
export function seatsWaiting(bond: OperationBondView | null | undefined, workBond?: number): number {
    const left = seatsLeft(bond);
    const now = seatsNow(bond, workBond);
    return left === null || now === null ? 0 : Math.max(0, left - now);
}

/**
 * Whether an offer that would seat a row may go out. Unknown standing is
 * not a refusal — the ledger has the last word either way — so only a
 * position that is KNOWN to carry nothing blocks: no seat of the member's own
 * today (`ownSeatNow`) and no buyer whose reach carries one.
 */
export function canSeat(bond: OperationBondView | null | undefined): boolean {
    if (!bond || seatUnit(bond) === null) return true;
    return ownSeatNow(bond) || (bond.seats_drawable ?? 0) >= 1;
}

/**
 * **Why no account can be opened on this standing today**, where `canSeat`
 * says none can: `'reach'` when the standing carries no seat at all, so the
 * count a member sees is zero; `'headroom'` when it carries seats but not
 * the bond a trade reserves beside one (`ownSeatNow`), so the count is above
 * zero and still nothing opens. Null where one can, or nothing is known. A
 * note that said "you need a seat" under a card counting ten was read as a
 * contradiction, which it was: the two read different budgets.
 */
export function seatBlocker(bond: OperationBondView | null | undefined): 'reach' | 'headroom' | null {
    if (!bond || seatUnit(bond) === null || canSeat(bond)) return null;
    return (seatsLeft(bond) ?? 0) > 0 ? 'headroom' : 'reach';
}
