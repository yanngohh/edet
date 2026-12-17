/**
 * **A negative debt keeps its value.** The wallet shows a positive balance as
 * a debt below zero (`display.ts::debtFigure`), so its copy calls it that.
 *
 * Every part of a balance carries an epoch stamped when the purchase that
 * made it was written, `/network`'s `fade_epochs` ahead (`Params::fade_epochs`,
 * `ParamKey::FadeTerms` terms, three at genesis; a vote moves only parts
 * created after it), and keeps it wherever it is spent. A buyer spends the
 * part stamped LAST first. The node serves `gone_epoch`, the stamp, and
 * `amount`, what the part holds now.
 *
 * Nothing is taken from a part day by day, whatever its stamp, except in two
 * ways:
 *
 * - **A seed member's leg left unpaid past its date is LENT, a slice a
 *   day.** What a seed member owes the community for a covered
 *   debtor's default is its own debt for two terms, paid by what it sells; once
 *   it falls due unpaid, each epoch boundary of the term after its date
 *   (`sale::levy_legs`) lends a slice of it, in this order: from the reserve
 *   (what seed members paid back that nobody is owed, and what reached an
 *   exited row), then from the balances of seed members, then from the
 *   parts of every balance past their stamp, then from every balance in
 *   proportion to what it holds that day. A balance bears, in proportion and
 *   for as long as it is held, the losses the guarantors have not yet
 *   covered, and is given back as they sell. The leg stays the seed
 *   member's own debt, what is lent of it owed back to the holders
 *   (`ContractView.lent`; a `levy` row
 *   once all of it is): what it sells pays it first, the lent part first, and
 *   so does what its defaulter pays on the piece it holds; that waits in
 *   the reserve for the next boundary, whose hand-back (`sale::hand_back`)
 *   returns it in proportion to what was taken from each
 *   (`MemberDetail.levied`). Nothing comes back from a seed member nobody
 *   buys from, and an exit forfeits it.
 * - **A listing runs its holder's parts down.** A member who lists
 *   beneficiaries sees each part run down a straight line to nothing by its
 *   stamp, and what it loses pays those beneficiaries' debts to the
 *   community (`sale::lapse`); what they do not owe stays with the holder.
 *
 * So a part can outlive its stamp with its whole value, and the wallet names
 * a date beside a part only for a member whose listing runs it down. The
 * order the parts are listed in, earliest stamp first, is a listing's. The
 * levy reads the stamp too, but only to take a part past it ahead of any
 * balance in proportion (`hasPartPastStamp`): a balance nobody spends is
 * what a listing is for.
 */

import type { BalancePartView } from './api';
import { epochsAsDays } from './epoch';

/** How long a listing takes to run down a part created now, in days off the
 *  served epoch length: `fadeEpochs` is `/network`'s `fade_epochs`. Null
 *  where it is not served yet. */
export function fadeDays(
    fadeEpochs: number | null | undefined,
    net: { epoch_secs?: number } | null | undefined,
): number | null {
    if (typeof fadeEpochs !== 'number' || !Number.isFinite(fadeEpochs)) return null;
    return epochsAsDays(fadeEpochs, net);
}

/** The parts still holding something, earliest stamp first: the order a
 *  listing runs them down in. The levy reads the stamp only to take
 *  the parts past it ahead of any balance in proportion. */
export function partsOldestFirst(parts: readonly BalancePartView[] | null | undefined): BalancePartView[] {
    return (parts ?? []).filter((p) => p.amount > 0).sort((a, b) => a.gone_epoch - b.gone_epoch);
}

/** What the levy took from this member's negative debt to lend a seed
 *  member's leg and has not yet given back, where there is any: null for
 *  none, and for a node that does not serve it, so the wallet shows the
 *  tally only above zero. */
export function owedBack(me: { levied?: number | null } | null | undefined): number | null {
    const levied = me?.levied;
    return typeof levied === 'number' && Number.isFinite(levied) && levied > 0 ? levied : null;
}

/**
 * **Is any part of the balance past its stamp?** A part holding something
 * whose stamp is at or before the epoch the wallet knows has stood its window:
 * the levy takes such parts of every balance before it takes any balance in
 * proportion (`sale::levy_legs`), and a balance nobody means to spend is what
 * a listing is for. False without the parts (`balance_parts` is served to the
 * member itself only) and without a known epoch.
 */
export function hasPartPastStamp(
    parts: readonly BalancePartView[] | null | undefined,
    epoch: number | null | undefined,
): boolean {
    if (typeof epoch !== 'number' || !Number.isFinite(epoch)) return false;
    return (parts ?? []).some((p) => p.amount > 0 && p.gone_epoch <= epoch);
}

/** Does this member list beneficiaries? Only then does anything run its
 *  negative debt down day by day. Null where the listing is not served to
 *  this reader: the wallet then says neither that a part keeps its value nor
 *  when a listing runs it down. */
export function listsBeneficiaries(me: { beneficiaries?: readonly unknown[] } | null | undefined): boolean | null {
    const listing = me?.beneficiaries;
    return Array.isArray(listing) ? listing.length > 0 : null;
}

/** The epoch by which a listing has run `part` down: its stamp, or the next
 *  boundary for a part already past it, which that boundary offers whole. */
export function runsDownBy(part: BalancePartView, epoch: number | null | undefined): number {
    return typeof epoch === 'number' && Number.isFinite(epoch) ? Math.max(part.gone_epoch, epoch + 1) : part.gone_epoch;
}

/** A part as My Wallet lists it, and the epoch a listing runs it down by —
 *  null without a known listing, since nothing then dates its end. */
export interface PartRow {
    part: BalancePartView;
    runsDownBy: number | null;
}

/** The rows My Wallet lists, earliest stamp first. */
export function partRows(
    parts: readonly BalancePartView[] | null | undefined,
    lists: boolean | null,
    epoch: number | null | undefined,
): PartRow[] {
    return partsOldestFirst(parts).map((part) => ({ part, runsDownBy: lists === true ? runsDownBy(part, epoch) : null }));
}
