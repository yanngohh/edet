/**
 * An arbitration panel, read the way the ledger runs it.
 *
 * What the ledger does (`crates/state/src/apply/contracts.rs::arb_attest`, `arb_award`):
 *
 *   * The window is counted from the contract's CREATION, not from its
 *     maturity: attestations are taken while `epoch ≤ created + window`, and
 *     the epoch sweep resolves the panel at the first boundary after that.
 *   * The award is the median of EVERY attestation the window received,
 *     minted then — never at quorum, which would make the panel a race — and
 *     only if at least `quorum` arbiters attested at all.
 *   * It runs from the original CREDITOR (the seller) to the original DEBTOR
 *     (the buyer): it is the buyer's remedy for non-delivery, an ordinary
 *     uncovered claim bounded by the agreed ceiling and by the original
 *     amount.
 *
 * The form that wrote these terms called the window "epochs after maturity"
 * and defaulted it to 10, so a panel on a thirty-epoch purchase closed twenty
 * epochs before the debt fell due; and an empty ceiling was sent as 0, which
 * caps every award at nothing. Pure, so both are tested here.
 */

import type { ArbTermsView, ContractView } from './api';
import { toMinor } from './repay';

/** `kernel::constants::MAX_HORIZON_EPOCHS`: the longest window the ledger accepts. */
export const MAX_WINDOW_EPOCHS = 10_000;

/**
 * How long past the due date a panel's window stays open by default. A
 * complaint about a delivery is usually made around the time the debt is
 * paid, so the window outlives the maturity by this much.
 */
export const DEFAULT_WINDOW_MARGIN = 30;

/** The window a form starts from, for a trade maturing `maturityEpochs` out. */
export function defaultArbWindow(maturityEpochs: number): number {
    const m = Number.isFinite(maturityEpochs) && maturityEpochs > 0 ? Math.floor(maturityEpochs) : 0;
    return Math.min(MAX_WINDOW_EPOCHS, m + DEFAULT_WINDOW_MARGIN);
}

export type WindowProblem =
    /** Not a whole number of epochs, or none at all. */
    | 'invalid'
    /** It would close before the debt falls due. */
    | 'before-due'
    /** Past the longest window the ledger accepts. */
    | 'too-long';

/**
 * What is wrong with a window, or null. A window that closes before the debt
 * falls due is refused here rather than signed: the award is minted when it
 * closes, so a panel whose window ends first judges a delivery before anybody
 * can know whether it happened.
 */
export function arbWindowProblem(windowEpochs: number, maturityEpochs: number): WindowProblem | null {
    if (!Number.isInteger(windowEpochs) || windowEpochs < 1) return 'invalid';
    if (windowEpochs > MAX_WINDOW_EPOCHS) return 'too-long';
    if (windowEpochs < maturityEpochs) return 'before-due';
    return null;
}

/**
 * The award ceiling a form sends. Empty (or not a positive number) means THE
 * AMOUNT — the ledger bounds every award by the original amount anyway — and
 * never 0, which would cap every award at nothing. A ceiling above the amount
 * is the amount, for the same reason.
 */
export function awardCeiling(typed: number | null | undefined, amount: number): number {
    if (typeof typed !== 'number' || !Number.isFinite(typed) || !(typed > 0)) return amount;
    return Math.min(typed, amount);
}

/**
 * The quorum a form starts from: a MAJORITY of the panel. The ledger accepts
 * any quorum the parties sign; this is only what the form proposes, and the
 * member may type another.
 *
 * A quorum does not make a majority of the panel necessary. The award is the
 * median of the ATTESTATIONS, and nothing compels an arbiter to attest, so the
 * award is set by a majority of whoever turns up (`decidingFew`). At a quorum
 * of one a single arbiter decides; at three of sixteen, two colluders and one
 * honest arbiter mint the ceiling. A majority quorum raises that to about a
 * quarter of the panel. Asking every arbiter to attest would raise it to a
 * majority, and let any one of them block the award by staying silent.
 */
export function defaultQuorum(arbiterCount: number): number {
    const n = Number.isFinite(arbiterCount) && arbiterCount > 0 ? Math.floor(arbiterCount) : 0;
    return Math.floor(n / 2) + 1;
}

/**
 * The fewest arbiters who, agreeing, set the award alone: a strict majority of
 * the smallest attendance the quorum admits, when the rest do not attest.
 */
export function decidingFew(quorum: number): number {
    const q = Number.isFinite(quorum) && quorum > 0 ? Math.floor(quorum) : 1;
    return Math.floor(q / 2) + 1;
}

/** The last epoch an attestation is accepted in: creation plus the window. */
export function windowClosesAt(c: Pick<ContractView, 'created_epoch'> & { arb?: ArbTermsView | null }): number | null {
    if (!c.arb) return null;
    return c.created_epoch + c.arb.window_epochs;
}

/** Is the panel still taking attestations at `epoch`? */
export function windowOpen(c: ContractView, epoch: number): boolean {
    const closes = windowClosesAt(c);
    return closes !== null && !c.arb_awarded && epoch <= closes;
}

/**
 * The contracts on which `me` sits on a panel that is still taking
 * attestations — whatever the contract's status. A buyer's remedy for
 * non-delivery is for a buyer who PAID as much as for one who did not, so a
 * panel is a duty for as long as its window is open, not only on a default.
 */
export function panelDuties(contracts: ContractView[], me: number | null, epoch: number): ContractView[] {
    if (me === null) return [];
    return contracts.filter((c) => !!c.arb && c.arb.arbiters.includes(me) && windowOpen(c, epoch));
}

/**
 * The first named arbiter who is one of the trade's two parties, or null. The
 * ledger refuses a panel with the buyer or the seller on it, but only when the
 * trade completes — after the seller has signed — so the form asks before
 * anything leaves the device. A party still being seated has no member id and
 * cannot be named, so it is never on the list.
 */
export function partyOnPanel(arbiters: number[], parties: (number | null)[]): number | null {
    return arbiters.find((a) => parties.includes(a)) ?? null;
}

/**
 * **The panel purchase a row is the award of**, or null (`apply::arb_award`).
 * The ledger books an award as an ordinary row from the purchase's seller to
 * its buyer, covered on the seller's capacity where it reaches and an IOU past
 * it, after whatever the seller's balance paid, and names no purchase on it:
 * on its own the row read as a purchase the seller had made. So it is read off
 * the panel row: the parties reversed, created the epoch the window closed
 * into (`created + window + 1`, the sweep running at every boundary), after
 * it, and no more than the award. A purchase between the same two, the same
 * way round and that same epoch reads as the award too: rare, and the price
 * of naming it without a field on the ledger.
 */
export function awardOf(row: ContractView, contracts: ContractView[]): ContractView | null {
    if (typeof row.debtor !== 'number' || typeof row.creditor !== 'number') return null;
    return (
        contracts.find(
            (c) =>
                c.id < row.id &&
                !!c.arb &&
                !!c.arb_awarded &&
                (c.arb_award ?? 0) > 0 &&
                c.creditor === row.debtor &&
                c.debtor === row.creditor &&
                row.created_epoch === c.created_epoch + c.arb.window_epochs + 1 &&
                toMinor(row.original) <= toMinor(c.arb_award ?? 0),
        ) ?? null
    );
}
