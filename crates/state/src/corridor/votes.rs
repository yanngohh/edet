//! The guards and enactments of the corridor votes.

use std::collections::BTreeMap;

use crate::apply::{member, member_mut};
use crate::errors::*;
use crate::state::State;
use crate::types::*;

use super::sweep::{lose_in_flight, sweep_row};
use super::transitions::{normalised, repointed_rate};
use super::window::{path_safe, rate_step_holds, MAX_RATE_PPB, RATE_ONE_PPB};
use super::{open_corridor, MAX_CHAIN_ID_LEN};

// ------------------------------------------------------------- governance --

/// **The guards of the five corridor votes**, asked where the vote is
/// proposed (`at_enactment == false`: what no later state can mend) and where
/// it enacts (`true`: against the ledger as it stands then). A rate's
/// cooldown is the enactment's to ask, as a parameter's is
/// (`apply::enactment_holds`).
pub(crate) fn check_kind(state: &State, kind: &ProposalKind, at_enactment: bool) -> Res<()> {
    // A chain id a corridor may name is one a URL path carries unescaped: the
    // evidence's path is signed as written, and this chain's own id stands in
    // the paths the partner is asked for.
    let bad_chain = |id: &str| id.len() > MAX_CHAIN_ID_LEN || !path_safe(id);
    match kind {
        ProposalKind::OpenCorridor {
            partner_chain_id,
            partner_set,
            partner_height: _,
            partner_unit,
            forwarding: _,
        } => {
            if bad_chain(partner_chain_id)
                || !path_safe(&state.chain_id)
                || *partner_chain_id == state.chain_id
                || state.corridors.contains_key(partner_chain_id)
                || normalised(partner_set.clone()).is_none()
                || *partner_unit == 0
            {
                return Err(Error(ET_COR_OPEN));
            }
            Ok(())
        }
        ProposalKind::CloseCorridor { partner_chain_id } => {
            let corridor = state.corridors.get(partner_chain_id).ok_or(Error(ET_COR_NOT_OPEN))?;
            if corridor.status != CorridorStatus::Open {
                return Err(Error(ET_COR_NOT_OPEN));
            }
            if !at_enactment {
                return Ok(());
            }
            // **Only a bond refuses a close.** A send in flight is lost, so a
            // partner gone for good cannot keep the corridor open; a negative
            // debt the row holds is swept to the reserve; a debt it owes
            // stays on the row and falls due at the close (`enact_close`). A
            // bond releases on its own schedule and is the row's alone.
            if member(state, corridor.row)?.bond_enc() > 0 {
                return Err(Error(ET_COR_CLOSE));
            }
            Ok(())
        }
        ProposalKind::RepointCorridor {
            partner_chain_id,
            new_chain_id,
            partner_set,
            partner_height: _,
            partner_unit,
            forwarding: _,
        } => {
            // An open corridor only: a closed one is final for its id.
            let corridor = open_corridor(state, partner_chain_id)?;
            // The same id re-anchors the recorded set, unit and height;
            // another id must be free. A unit that moved divides the rate,
            // which must stay a rate.
            if bad_chain(new_chain_id)
                || !path_safe(&state.chain_id)
                || *new_chain_id == state.chain_id
                || (new_chain_id != partner_chain_id && state.corridors.contains_key(new_chain_id))
                || normalised(partner_set.clone()).is_none()
                || repointed_rate(corridor, *partner_unit).is_none()
            {
                return Err(Error(ET_COR_OPEN));
            }
            Ok(())
        }
        ProposalKind::CorridorRate { partner_chain_id, rate_ppb } => {
            let corridor = open_corridor(state, partner_chain_id)?;
            // The range is the proposal's; a re-denomination may carry an
            // open proposal past it with the rate in force (`State::rescale`).
            if !at_enactment && !(1..=MAX_RATE_PPB).contains(rate_ppb) {
                return Err(Error(ET_GOV_OUT_OF_RANGE));
            }
            if !rate_step_holds(corridor.rate_ppb, *rate_ppb) {
                return Err(Error(ET_GOV_DIAL_STEP));
            }
            Ok(())
        }
        // A switch on an open corridor, at either door.
        ProposalKind::CorridorForwards { partner_chain_id, forwarding: _ } => {
            open_corridor(state, partner_chain_id).map(|_| ())
        }
        _ => Ok(()),
    }
}

/// `ProposalKind::OpenCorridor` enacted: the row, then the registry entry. The
/// row is a member in every other respect, seated by no one and keyless. The
/// rate is one to one, the unit the vote read at `partner_height`, the
/// forwarding dial as the vote set it.
pub(crate) fn enact_open(
    state: &mut State,
    partner: String,
    partner_set: Vec<(Key, u64)>,
    partner_height: u64,
    partner_unit: u64,
    forwarding: bool,
) -> Res<()> {
    let set = normalised(partner_set).ok_or(Error(ET_COR_OPEN))?;
    if partner_unit == 0 {
        return Err(Error(ET_COR_OPEN));
    }
    let today = state.calendar_epoch(state.epoch);
    let row = state.new_account(Vec::new());
    member_mut(state, row)?.corridor = Some(partner.clone());
    state.corridors.insert(
        partner,
        Corridor {
            row,
            status: CorridorStatus::Open,
            partner_set: set,
            partner_height,
            recorded_epoch: state.epoch,
            rate_ppb: RATE_ONE_PPB,
            partner_unit,
            unit_height: partner_height,
            rate_cooldown_until: 0,
            forwarding,
            next_send: 0,
            in_flight: BTreeMap::new(),
            waiting: BTreeMap::new(),
            next_mirror: 0,
            refused: Default::default(),
            entered: vec![(0, today)],
            handled: BTreeMap::new(),
            mirrored: Vec::new(),
            forwards: BTreeMap::new(),
        },
    );
    Ok(())
}

/// `ProposalKind::CloseCorridor` enacted: every send still in flight marked
/// lost (nothing is refunded; a hub's forward among them reads refused to
/// the partner it came from), the row's negative debt **swept to the
/// reserve** (`State::recovered`, as a refund to a sender that exited is:
/// nobody signs for the row, so nobody could spend it), every live debt the
/// row owes **due now**, the corridor `Closed`, and the row exited if it owes
/// nothing.
///
/// **A row that owes stays, and the vote settles its loss when it is taken.**
/// Each live obligation the row owes that is not yet due has its date moved
/// to this epoch, so the boundary's default crank marks it expired at the next
/// boundary and the substitution lands on the arcs that carried it, the seed
/// members who backed the row; what nobody covered stays its creditor's IOU,
/// in default. A debt owed to the community is never extended (`Extend`); this
/// is the opposite move, taken by the vote of the seed members who carry the
/// loss, so a dead partner's deficit does not wait out a term it can never be
/// paid in. The boundary exits the row the day it owes nothing
/// (`sweep_closed`). A closed corridor admits no send, mirror, forward,
/// refusal, set update or unit update, and settles none of its sends.
pub(crate) fn enact_close(state: &mut State, partner: &str) -> Res<()> {
    let row = state.corridors.get(partner).ok_or(Error(ET_COR_NOT_OPEN))?.row;
    let epoch = state.epoch;
    lose_in_flight(state, partner, |_| true)?;
    if let Some(c) = state.corridors.get_mut(&partner.to_string()) {
        c.status = CorridorStatus::Closed;
    }
    let due: Vec<ContractId> = state
        .contracts
        .values()
        .filter(|c| c.debtor == row && c.status == ContractStatus::Active && c.maturity_epoch > epoch)
        .map(|c| c.id)
        .collect();
    for id in due {
        if let Some(c) = state.contracts.get_mut(&id) {
            c.maturity_epoch = epoch;
        }
    }
    sweep_row(state, row)
}

/// `ProposalKind::RepointCorridor` enacted: the entry moves to the recovered
/// partner's chain id with its row, its sends and its watermarks, and reads the
/// set and the unit the vote carried, both as read at `partner_height`, and
/// the dial as the vote set it; a unit that moved divides the rate as a
/// `CorridorPartnerUnit` would (`repointed_rate`). Naming the id it already
/// has moves nothing but the record: the set, the unit and the height, which
/// the next set update and the next unit update are measured against, and
/// the dial.
pub(crate) fn enact_repoint(
    state: &mut State,
    partner: &str,
    new_chain_id: String,
    partner_set: Vec<(Key, u64)>,
    partner_height: u64,
    partner_unit: u64,
    forwarding: bool,
) -> Res<()> {
    let set = normalised(partner_set).ok_or(Error(ET_COR_OPEN))?;
    let rate = repointed_rate(open_corridor(state, partner)?, partner_unit).ok_or(Error(ET_COR_OPEN))?;
    let epoch = state.epoch;
    let anchor = |corridor: &mut Corridor| {
        corridor.partner_set = set;
        corridor.partner_height = partner_height;
        corridor.recorded_epoch = epoch;
        corridor.rate_ppb = rate;
        corridor.partner_unit = partner_unit;
        corridor.unit_height = partner_height;
        corridor.forwarding = forwarding;
    };
    if new_chain_id == partner {
        anchor(state.corridors.get_mut(&partner.to_string()).ok_or(Error(ET_COR_NOT_OPEN))?);
        return Ok(());
    }
    let row = state.corridors.get(partner).ok_or(Error(ET_COR_NOT_OPEN))?.row;
    member_mut(state, row)?.corridor = Some(new_chain_id.clone());
    let mut corridor = state.corridors.remove(&partner.to_string()).ok_or(Error(ET_COR_NOT_OPEN))?;
    anchor(&mut corridor);
    state.corridors.insert(new_chain_id, corridor);
    Ok(())
}

/// `ProposalKind::CorridorRate` enacted: the rate the vote carried, and the
/// corridor's next rate vote closed for a `Params::gov_cooldown_epochs`.
pub(crate) fn enact_rate(state: &mut State, partner: &str, rate_ppb: u64) -> Res<()> {
    let until = crate::apply::horizon(state.epoch, state.params.gov_cooldown_epochs);
    if !state.corridors.get(partner).is_some_and(|c| c.status == CorridorStatus::Open) {
        return Err(Error(ET_COR_NOT_OPEN));
    }
    let corridor = state.corridors.get_mut(&partner.to_string()).ok_or(Error(ET_COR_NOT_OPEN))?;
    corridor.rate_ppb = rate_ppb;
    corridor.rate_cooldown_until = until;
    Ok(())
}

/// `ProposalKind::CorridorForwards` enacted: the dial as the vote set it, on
/// an open corridor.
pub(crate) fn enact_forwards(state: &mut State, partner: &str, forwarding: bool) -> Res<()> {
    if !state.corridors.get(partner).is_some_and(|c| c.status == CorridorStatus::Open) {
        return Err(Error(ET_COR_NOT_OPEN));
    }
    let corridor = state.corridors.get_mut(&partner.to_string()).ok_or(Error(ET_COR_NOT_OPEN))?;
    corridor.forwarding = forwarding;
    Ok(())
}
