/**
 * **What a member sold over the last term**, beside the two acts it bears on
 * (`/member`'s `sold`, `State::sold_minor`, a tally no rule reads).
 *
 * An inviter stands behind a newcomer's first purchase, and if the newcomer
 * never pays it owes the community the covered amount `LEG_TERMS` (two) terms
 * later, paid by what it sells: so it should stand behind no more than two
 * terms of its own sales, and the guaranteed sale's card shows the last term
 * beside what it would stand behind. And a seed member nobody buys from
 * repays a lent leg only as it sells, so a seed amendment's card shows what
 * its author sold.
 *
 * Nothing is said before the chain has run a term whole (`last_term` null):
 * a fresh community has no last term, and warning every founder that it sold
 * nothing would be noise at the one moment invitations matter most.
 *
 * Pure, so the components around it are tested through it.
 */

import type { ContractView, MemberDetail } from './api';
import { MINOR, toMinor } from './repay';

/**
 * The terms a leg is written out (`crates/kernel/src/constants.rs::LEG_TERMS`):
 * a seed member or an inviter has this many terms to pay a share of a default
 * from its sales before the levy lends it. Pinned to the Rust source by
 * `sales.test.ts`, which reads it.
 */
export const LEG_TERMS = 2;

/**
 * **What a member sold in the last term**, as the node served it, or null
 * where it served none: before the chain has run a term whole, or a node that
 * does not serve the tally. Exact for the member itself and a validator, the
 * power-of-two bucket for anybody else.
 */
export function soldLastTerm(detail: Pick<MemberDetail, 'sold'> | null | undefined): number | null {
    const v = detail?.sold?.last_term;
    return typeof v === 'number' && Number.isFinite(v) && v >= 0 ? v : null;
}

/**
 * **What `me` stands behind**: the covered part of every live row naming it
 * as guarantor (`ContractView.guarantor`, served to the parties, the
 * guarantor among them), `outstanding − uncovered`, which is what it owes the
 * community if those newcomers never pay. An inviter's rows are owed to it;
 * the first purchase of a newcomer it bought from is owed to somebody else,
 * so the rows come from both lists, each row once.
 */
export function standingBehind(me: number, owed: ContractView[], others: ContractView[] = []): number {
    const seen = new Set<number>();
    const minor = [...owed, ...others]
        .filter((c) => (seen.has(c.id) ? false : (seen.add(c.id), true)))
        .filter((c) => c.guarantor === me && c.status === 'active')
        .reduce((s, c) => s + Math.max(0, toMinor(c.outstanding) - toMinor(c.uncovered)), 0);
    return minor / MINOR;
}

/** The guaranteed sale's figure, as its card says it. */
export interface GuaranteeAgainstSales {
    /** What the seller sold in the last term. */
    sold: number;
    /** What it would stand behind once this sale is signed: its open
     *  guarantees and this one's cover. */
    behind: number;
    /** Whether that is more than `LEG_TERMS` terms of what it sold. */
    over: boolean;
}

/**
 * **A newcomer's first purchase, read against the seller's sales**: what the
 * seller sold in the last term, and whether what it would stand behind after
 * this sale is more than that. Null where the node serves no last term, or
 * the seller's own detail is not here: the card then says nothing.
 *
 * @param detail the seller's own detail view (exact figures)
 * @param me the seller's id
 * @param cover what this sale's cover is, as the payment line reads it
 * @param contracts the rows the reader is served, where the first purchases
 *   of newcomers it bought from are (owed to others, so not in `owed`)
 *
 * Over is read against `LEG_TERMS` times the last term's sales: the leg
 * falls due that many terms after a default, and the seller pays it from
 * what it sells meanwhile.
 */
export function guaranteeAgainstSales(
    detail: Pick<MemberDetail, 'sold' | 'owed'> | null | undefined,
    me: number | null,
    cover: number | null,
    contracts: ContractView[] = [],
): GuaranteeAgainstSales | null {
    const sold = soldLastTerm(detail);
    if (sold === null || me === null || !detail || cover === null || !Number.isFinite(cover)) return null;
    const behind = (toMinor(standingBehind(me, detail.owed ?? [], contracts)) + toMinor(Math.max(0, cover))) / MINOR;
    return { sold, behind, over: toMinor(behind) > LEG_TERMS * toMinor(sold) };
}
