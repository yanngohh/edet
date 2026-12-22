/**
 * **Moving an IOU's due date later**, read the way the ledger runs it
 * (`crates/state/src/apply/contracts.rs::extend`).
 *
 * It is a bilateral act: the debtor and the creditor both sign, either may
 * start it, and the other signs from Requests like any pending request. The
 * ledger accepts it only on a row that is live and owes the COMMUNITY
 * nothing — a debt to the community has nobody to consent for it, and past its
 * date it is a default the seed members step in for — and is not carried over
 * (`Contract::carried`: the seed still stands behind its date), and only to a date
 * strictly later than the current one and no further than `MAX_HORIZON_EPOCHS`
 * from today. The checks run in that order, and so do the ones below.
 *
 * **Nor with a party that has left.** What a member that has left is paid goes
 * to the reserve (`sale/receipts.rs::receive`), so its signature on a later
 * date consents for a loss that is no longer its own, the case the
 * community's part already refuses. The wallet does not ask for it, and says
 * why where the row is.
 *
 * Pure, so the rule is tested here and the screens only ask it.
 */

import type { ContractView, MemberStatus } from './api';

/** `kernel::constants::MAX_HORIZON_EPOCHS`: the furthest a due date may be set from today. */
export const MAX_HORIZON_EPOCHS = 10_000;

/** Why a row cannot be extended at all, by this member. */
export type ExtendBlocker =
    /** The member is not one of its two parties, or the node did not name them. */
    | 'not-a-party'
    /** Settled, cured or expired: only a live row moves. */
    | 'closed'
    /** Some of it is owed to the community (or lent by it), or it is carried over and the seed stands
     *  behind its date: nobody who signs consents for that. */
    | 'covered'
    /** The other party has left the community: what it is paid goes to the reserve, so its
     *  signature consents for nobody who loses by the date. */
    | 'left';

/** What is wrong with a due date asked for, past the row itself. */
export type ExtendProblem =
    | ExtendBlocker
    /** Not a whole day later than the current due date. */
    | 'not-later'
    /** Past `MAX_HORIZON_EPOCHS` from today. */
    | 'too-long';

const isId = (n: unknown): n is number => typeof n === 'number' && Number.isInteger(n) && n >= 0;

/**
 * Why `me` cannot start an extension of `c`, or null when the row is one the
 * ledger would extend. **Unknown is not "owes nothing"**: a row whose
 * community part the node did not serve is not offered. `other` is the other
 * party's status as the member list serves it to every reader.
 */
export function extendBlocker(
    c: ContractView,
    me: number | null | undefined,
    other?: MemberStatus,
): ExtendBlocker | null {
    if (typeof me !== 'number' || !isId(c.debtor) || !isId(c.creditor)) return 'not-a-party';
    if (c.debtor === c.creditor || (c.debtor !== me && c.creditor !== me)) return 'not-a-party';
    if (c.status !== 'active') return 'closed';
    if (c.owed === 'community' || c.owed === 'levy' || typeof c.community_part !== 'number' || c.community_part > 0) {
        return 'covered';
    }
    if (c.covered) return 'covered';
    if (other === 'exited') return 'left';
    return null;
}

/** The furthest day a due date may be set to, from today. */
export function latestDueDate(epoch: number): number {
    return epoch + MAX_HORIZON_EPOCHS;
}

/**
 * What is wrong with moving `c`'s due date to `newMaturity`, in the ledger's
 * own order, or null when it would be accepted at `epoch`.
 */
export function extendProblem(
    c: ContractView,
    me: number | null | undefined,
    epoch: number,
    newMaturity: number,
    other?: MemberStatus,
): ExtendProblem | null {
    const blocker = extendBlocker(c, me, other);
    if (blocker !== null) return blocker;
    if (!Number.isInteger(newMaturity) || newMaturity <= c.maturity_epoch) return 'not-later';
    if (newMaturity > latestDueDate(epoch)) return 'too-long';
    return null;
}

/**
 * Whether the wallet offers to extend `c`: the ledger would accept SOME later
 * date, which a row already due at the horizon's end has not got.
 */
export function canExtend(
    c: ContractView,
    me: number | null | undefined,
    epoch: number,
    other?: MemberStatus,
): boolean {
    return extendProblem(c, me, epoch, c.maturity_epoch + 1, other) === null;
}

/** The other party of `c` to `me`, or null when `me` is not one of two. */
export function counterpartyOf(c: ContractView, me: number | null | undefined): number | null {
    if (typeof me !== 'number' || !isId(c.debtor) || !isId(c.creditor)) return null;
    if (c.debtor === me) return c.creditor;
    return c.creditor === me ? c.debtor : null;
}

/**
 * The row an `Extend` request names, among the rows this device holds, or
 * null for any other transaction or a row it does not hold. Read defensively:
 * the request is what a node served.
 */
export function extendedContract(tx: unknown, contracts: readonly ContractView[]): ContractView | null {
    const body = tx && typeof tx === 'object' ? (tx as { Extend?: { contract?: unknown } }).Extend : undefined;
    if (!body || typeof body !== 'object' || !isId(body.contract)) return null;
    return contracts.find((c) => c.id === body.contract) ?? null;
}

/**
 * Whether an extension of `c` is already waiting for a signature, among the
 * requests this member opened or is asked to sign. The row then offers no
 * second one: each would be a separate request, and the first to gather both
 * signatures moves the date under the other.
 */
export function extensionWaiting(c: ContractView, requests: readonly { tx: unknown }[]): boolean {
    return requests.some((r) => extendedContract(r.tx, [c]) !== null);
}
