//! The bond gate: the check a payer's debt must pass, and the denial it
//! raises.

use crate::errors::*;
use crate::state::State;
use crate::tx::Tx;
use crate::types::*;

use super::helpers::{member, member_mut};
use super::{Charged, Sponsor};

// ------------------------------------------------------------ bond gate --

/// Charge this transition's operation bond, or refuse it.
///
/// Runs after the envelope checks and BEFORE dispatch, and — like
/// `record_applied` above — charges UNCONDITIONALLY once the gate is cleared,
/// whether or not the dispatched transition then succeeds. That is the half
/// that does the anti-spam work. A bond refunded on failure would leave the
/// cheapest attack in the alphabet completely unpriced: submit transitions
/// designed to fail, consume a consensus round and a durable write for each,
/// and pay nothing. Honest clients are unaffected, because a transition that
/// fails validation was a client bug either way and the bond returns on
/// schedule regardless.
///
/// **A refusal here leaves nothing behind, because nothing was admitted.**
/// Uniformity with every other rejection would argue for burning the id anyway;
/// the two branches below charge nothing on the way out, so recording first
/// would make a gate refusal the one durable write in the alphabet that nobody
/// pays for — which is the attack the note above says must be impossible.
/// Ordering is what settles it: gate, then record, then dispatch. A rejection
/// at DISPATCH still spends its id, which is where the deferred-replay policy
/// actually bites.
///
/// The decision itself lives in `bond::due`, shared verbatim with the
/// advisory screens at mempool admission and block proposal. Only the
/// mutations — spending an allowance slot, encumbering a bond, recording a
/// denial — happen here, because only here is authoritative. What was charged
/// is returned to the caller so that `refund` can undo it exactly, for the one
/// case where dispatch then finds the envelope authorised nothing at all.
pub(super) fn bond_gate(
    state: &mut State,
    tx: &Tx,
    signers: &[Key],
    gate: &mut crate::bond::GateCache,
) -> Res<(Charged, Option<Sponsor>)> {
    match crate::bond::due_with_cache(state, tx, signers, gate) {
        // A zero-bond class: the permissionless cranks and the recovery path.
        crate::bond::Due::Free => Ok((Charged::Free, None)),
        // The allowance carries a member whose HEADROOM is spent, not a member
        // with nothing behind them: `bond::due` grants it only where
        // `conferrable > dust`, because a per-key allowance is the
        // free-signature bound's own defect one layer down. What carries a
        // newcomer is the counterparty — their first trade is billed to the
        // established member who chose to make it, which is the same member
        // already taking the first uncovered risk.
        crate::bond::Due::Allowance(payer) => {
            member_mut(state, payer)?.bond_free_used += 1;
            Ok((Charged::Allowance(payer), None))
        }
        // The row's own seat slot: spent here whether or not dispatch then
        // accepts the transition, exactly as an allowance slot is — a refused
        // first write is not retried free.
        crate::bond::Due::Slot(payer) => {
            member_mut(state, payer)?.seat_slot = false;
            Ok((Charged::Slot(payer), None))
        }
        // **A row is a stock and the work is a rate, so a seating trade is
        // charged twice from two budgets.** Order is the whole of it: status,
        // then the work bond exactly as `Due::Bond` charges it, then the seat
        // reach — which arms NOTHING and charges NOTHING when it refuses,
        // because a member who has brought in as many people as their backing
        // carries has not abused anything, and arming the saturation counter
        // there would let the epoch sweep forfeit their bonds for it.
        crate::bond::Due::Seat { payer, bond, rows } => {
            if !matches!(member(state, payer)?.status, MemberStatus::Active) {
                return Err(Error(ET_BOND_STATUS));
            }
            if !state.headroom_covers(payer, bond) {
                deny(state, payer)?;
                return Err(Error(ET_BOND_EXHAUSTED));
            }
            if !state.can_seat_minor(payer, rows as u64) {
                return Err(Error(ET_BOND_SEAT_UNBACKED));
            }
            let release_at = state.epoch.saturating_add(state.params.bond_release_epochs.max(1));
            *member_mut(state, payer)?.bonds.entry(release_at).or_insert(0) += bond;
            Ok((Charged::Bond { payer, release_at, amount: bond }, Some(Sponsor { id: payer, drawn_for: None })))
        }
        crate::bond::Due::Bond(payer, bond) => {
            // **A budget zeroed by STATUS is not a budget that was spent**, and
            // the two must not share a refusal. `bond_headroom` returns 0.00
            // for any member that is not `Active`, so a suspended member's
            // every priced transition landed on `ET-BND-001` below — telling
            // them to wait for a release that cannot come, because nothing was
            // ever charged — and, because that branch arms the saturation
            // counter, the epoch sweep then forfeited the bonds they were
            // holding from BEFORE the suspension. Measured: 20.00 encumbered,
            // gone permanently into `forfeit_reserve` in three epochs, for
            // nothing but trying to use their own wallet.
            //
            // The counter exists to catch a member who kept pushing past a
            // limit they could have respected. A status is not that limit, and
            // a sanction the community voted for must not quietly grow a second
            // one nobody proposed. Refused here, before the counter, with the
            // reason that is actually true.
            if !matches!(member(state, payer)?.status, MemberStatus::Active) {
                return Err(Error(ET_BOND_STATUS));
            }
            if !state.headroom_covers(payer, bond) {
                // Record the denial for the saturation counter that
                // `begin_block` folds at the epoch boundary. Written even
                // though we are about to return an error, because the whole
                // forfeiture path depends on knowing the member kept pushing
                // after being refused.
                deny(state, payer)?;
                return Err(Error(ET_BOND_EXHAUSTED));
            }
            let release_at = state.epoch.saturating_add(state.params.bond_release_epochs.max(1));
            *member_mut(state, payer)?.bonds.entry(release_at).or_insert(0) += bond;
            Ok((Charged::Bond { payer, release_at, amount: bond }, None))
        }
        // A priced class nobody present can pay for: a refusal rather than a
        // free pass, because a trade may name a party by key, and admitting an
        // unpayable transition would let a ring of free keys write accounts
        // into the ledger for nothing.
        // **A seat drawn on a buyer of the seller**: no signer had reach, so
        // the gate charges nothing and the row's seat is held on the buyer
        // `due` named. The refusal it can still meet — the reservation
        // itself, at `seat_pair` — cannot fire on the state the gate asked.
        crate::bond::Due::Drawn { sponsor, party } => {
            Ok((Charged::Drawn, Some(Sponsor { id: sponsor, drawn_for: Some(party) })))
        }
        crate::bond::Due::Unpayable => Err(Error(ET_BOND_NO_PAYER)),
    }
}

/// Arm the saturation counter of a payer the gate refused. **A corridor row's is
/// never armed**: it signed nothing, so a refusal is not a limit it kept pushing
/// past, and a counter anybody's mirror could arm would let the sweep forfeit
/// the bonds the row's own payers hold.
fn deny(state: &mut State, payer: MemberId) -> Res<()> {
    let m = member_mut(state, payer)?;
    if m.corridor.is_none() {
        m.bond_denied_this_epoch = true;
    }
    Ok(())
}
