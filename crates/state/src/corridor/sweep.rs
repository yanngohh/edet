//! The per-epoch corridor sweeps: sends that lapse, rows that close, and the
//! rows a corridor's records still name.

use edet_kernel::constants as k;

use crate::apply::{member, member_mut};
use crate::errors::*;
use crate::state::State;
use crate::types::*;

use super::transitions::close_send;

/// **How many of `sender`'s sends in flight on `corridor` are stale** on
/// calendar day `today`: older than `k::STALE_SEND_DAYS`, so their
/// beneficiaries have not signed within a day, and each holds a place in the
/// partner's window for the wait. Read off the sender's own numbers
/// (`Corridor.waiting`), never the line.
pub fn stale_waiting(state: &State, corridor: &Corridor, sender: MemberId, today: u64) -> usize {
    corridor.waiting.get(&sender).map_or(0, |numbers| {
        numbers
            .iter()
            .filter_map(|n| corridor.in_flight.get(n))
            .filter_map(|id| state.contracts.get(id).and_then(|c| c.send.as_ref()))
            .filter(|s| today > s.day.saturating_add(k::STALE_SEND_DAYS))
            .count()
    })
}

/// **The most stale sends `sender` may have waiting on a corridor**: a
/// corridor row, forwarding a partner's members' payments, is bounded per
/// partner (`k::MAX_STALE_FORWARDS`); a member as a member
/// (`k::MAX_STALE_SENDS`).
pub(super) fn stale_cap(state: &State, sender: MemberId) -> usize {
    if state.members.get(&sender).is_some_and(|m| m.corridor.is_some()) {
        k::MAX_STALE_FORWARDS
    } else {
        k::MAX_STALE_SENDS
    }
}

/// **Every send in flight on the corridor to `partner`, lost**: its record
/// says so, nothing is refunded, the index empties, and the inbound number a
/// hub's forward carried reads refused (`close_send`). The close and the
/// sweep.
pub(super) fn lose_in_flight(state: &mut State, partner: &str, only: impl Fn(&SendRecord) -> bool) -> Res<()> {
    let lost: Vec<(u64, ContractId)> = state
        .corridors
        .get(partner)
        .map(|c| {
            c.in_flight
                .iter()
                .filter(|(_, id)| state.contracts.get(id).and_then(|c| c.send.as_ref()).is_some_and(&only))
                .map(|(&n, &id)| (n, id))
                .collect()
        })
        .unwrap_or_default();
    for (n, contract) in lost {
        close_send(state, partner, n, contract, SendStatus::Lost)?;
    }
    Ok(())
}

/// A closed corridor's row: its negative debt to the reserve, then out if it
/// owes nothing and holds no bond.
pub(super) fn sweep_row(state: &mut State, row: MemberId) -> Res<()> {
    let held = member(state, row)?.pos;
    if held > 0 {
        let parts = crate::sale::spend_newest(state, row, held)?;
        let spent: u64 = parts.iter().map(|&(_, a)| a).sum();
        state.recovered = state.recovered.saturating_add(spent);
    }
    let m = member(state, row)?;
    if m.status != MemberStatus::Active || m.debt_out > state.params.dust_minor() || m.bond_enc() > 0 {
        return Ok(());
    }
    // Its listings are unwound both ways, as `Exit` unwinds them.
    let listed: Vec<MemberId> = m.beneficiaries.keys().copied().collect();
    for b in listed {
        if let Ok(bm) = member_mut(state, b) {
            bm.supporters_of.remove(&row);
        }
    }
    let listers: Vec<MemberId> = member(state, row)?.supporters_of.iter().copied().collect();
    for l in listers {
        if let Ok(lm) = member_mut(state, l) {
            lm.beneficiaries.remove(&row);
        }
    }
    let m = member_mut(state, row)?;
    m.beneficiaries.clear();
    m.supporters_of.clear();
    m.status = MemberStatus::Exited;
    Ok(())
}

/// **The boundary's look at a closed corridor whose row stayed**: whatever
/// reached it since (a hand-back of the levy) goes to the reserve, as nobody
/// can spend it, and the row exits the day it owes nothing and holds no bond.
pub(crate) fn sweep_closed(state: &mut State) {
    let rows: Vec<MemberId> = state
        .corridors
        .values()
        .filter(|c| c.status == CorridorStatus::Closed)
        .map(|c| c.row)
        .filter(|row| state.members.get(row).is_some_and(|m| m.status == MemberStatus::Active))
        .collect();
    for row in rows {
        let _ = sweep_row(state, row);
    }
}

// ------------------------------------------------------------------ sweep --

/// **The calendar day a send in flight is lost if nobody settles it**:
/// `k::CLOSED_RETENTION_EPOCHS` after its day; for a hub's forward,
/// `k::FORWARD_LOST_LEAD_DAYS` sooner for every hop the payment has already
/// made (`k::MAX_ROUTE_HOPS` less the chains still ahead), so the last hop's
/// send is lost first, its loss read as a refusal by the hop before it
/// (`close_send`), and so on back to the sender, whose own ledger refunds it
/// before it would have lost the send itself. The sender's own send keeps
/// the retention whole, routed or not.
pub fn lost_day(s: &SendRecord) -> u64 {
    let lead = match s.forwarded_from {
        Some(_) => (k::MAX_ROUTE_HOPS as u64).saturating_sub(s.route.len() as u64) * k::FORWARD_LOST_LEAD_DAYS,
        None => 0,
    };
    s.day.saturating_add(k::CLOSED_RETENTION_EPOCHS.saturating_sub(lead))
}

/// **A send nobody settled is lost a retention of calendar days after it was
/// made** (`lost_day`; a hub's forward sooner, hop by hop): one still in
/// flight whose day has come (`State::calendar_epoch`, the clock both ledgers
/// share) becomes `Lost`, refunded to nobody, the row keeping what it was
/// paid. A partner that settles a year late therefore costs the sender, who
/// could not be refunded on a word that never came, and never the partner,
/// whose record of a mirror outlives this by a retention (`prune`), so no
/// late settlement reads a mirrored send as refused. The partner refuses a
/// lost send at once (`refuse`), so a send nobody there signed does not hold
/// its line for ever. A hub's forward lost reads refused to the partner it
/// came from (`close_send`), which then refunds its sender, still in flight
/// there by the lead. In the boundary pass beside `sweep_closed`.
pub(crate) fn sweep_lost(state: &mut State) {
    let today = state.calendar_epoch(state.epoch);
    let partners: Vec<String> = state.corridors.keys().cloned().collect();
    for partner in partners {
        let _ = lose_in_flight(state, &partner, |s| lost_day(s) <= today);
    }
}

/// **The boundary's pruning of what a corridor keeps**: a run of the partner's
/// numbers mirrored below the watermark is dropped twice
/// `k::CLOSED_RETENTION_EPOCHS` after the newest mirror it holds: its record
/// must outlive every settlement the partner may still make, which is at
/// most a retention of calendar days after the send (`sweep_lost`), and
/// ledger epochs run no faster than calendar days. **A mirrored record ahead
/// of the watermark is kept whatever its age**, or a number a stuck prefix
/// held in the window for two retentions could be mirrored twice; a
/// forward's pending entry is kept until its onward send's word, which comes
/// within a retention. The sends' records are their contract rows', on the
/// rows' own schedule (`apply::prune_closed_rows`), and the numbers keep
/// running: `next_send` and `next_mirror` are watermarks, not counts.
pub(crate) fn prune(state: &mut State) {
    let epoch = state.epoch;
    let mirrored_for = 2 * k::CLOSED_RETENTION_EPOCHS;
    let stale: Vec<String> = state
        .corridors
        .iter()
        .filter(|(_, c)| {
            c.mirrored
                .iter()
                .any(|&(_, _, e)| epoch > crate::apply::horizon(e, mirrored_for))
        })
        .map(|(p, _)| p.clone())
        .collect();
    for partner in stale {
        if let Some(c) = state.corridors.get_mut(&partner) {
            c.mirrored.retain(|&(_, _, e)| epoch <= crate::apply::horizon(e, mirrored_for));
        }
    }
}

/// The members a corridor's records still name, which the sweep may not
/// retire: the sender of every send in flight, whose refund is paid to it.
pub(crate) fn named_members(state: &State) -> impl Iterator<Item = MemberId> + '_ {
    state
        .corridors
        .values()
        .flat_map(|c| c.in_flight.values())
        .filter_map(|id| state.contracts.get(id))
        .map(|c| c.debtor)
}

/// The contract rows a corridor's index still names, which the sweep may not
/// prune: the row of every send in flight.
pub(crate) fn named_contracts(state: &State) -> impl Iterator<Item = ContractId> + '_ {
    state.corridors.values().flat_map(|c| c.in_flight.values().copied())
}

/// A corridor row may not exit, declare a seed, register guardians or rotate
/// keys, register a consensus key, or be suspended: nobody signs for it.
pub(crate) fn refuse_row(state: &State, id: MemberId) -> Res<()> {
    if member(state, id)?.corridor.is_some() {
        return Err(Error(ET_COR_ROW));
    }
    Ok(())
}
