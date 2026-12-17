//! The corridor invariants: each corridor row, its send and mirror indexes,
//! and the heights it records.

use crate::state::State;
use crate::types::{Member, MemberId, MemberStatus, ProposalKind};

/// **Every corridor is one the registry could have written** (`corridor`):
/// its row is a member tagged with its partner, keyless, with no consensus
/// key, no guardian set and no seed, active while the corridor is open and
/// active or exited once it is closed; every send in flight its index names
/// is a contract row carrying that send, in flight, numbered below the next,
/// and in its sender's own set, which holds nothing else; its window is one:
/// a mirrored record, a refused mark and a forward never past its far edge,
/// a mirrored record or a refused mark never below the watermark, which
/// stands on no number handled, the runs of mirrored numbers below it sorted,
/// disjoint and under it, and the runs of the days numbers entered the
/// window in order and reaching the watermark (`corridor::advance`); its
/// recorded set is sorted, names no key twice and has power to count. Read
/// whole on the cold path, and on the cached path for the corridors a block
/// moved (`corridors_hold_for`). The other direction, that every member
/// tagged with a partner is the registry's row for it, is asked of each
/// member (`corridor_member_row`), and that every contract row carrying a
/// send in flight is the one its corridor indexes, of each such row.
pub(super) fn corridors_hold(state: &State) -> Result<(), String> {
    for (partner, c) in state.corridors.iter() {
        corridor_holds(state, partner, c)?;
    }
    for contract in state.contracts.values() {
        send_indexed(state, contract)?;
    }
    Ok(())
}

/// `corridors_hold` over the corridors a block moved and the contract rows it
/// wrote: the cached path's share.
pub(crate) fn corridors_hold_for<'a>(
    state: &State,
    partners: impl Iterator<Item = &'a String>,
    contracts: impl Iterator<Item = crate::types::ContractId>,
) -> Result<(), String> {
    for partner in partners {
        if let Some(c) = state.corridors.get(partner) {
            corridor_holds(state, partner, c)?;
        }
    }
    for id in contracts {
        if let Some(contract) = state.contracts.get(&id) {
            send_indexed(state, contract)?;
        }
    }
    Ok(())
}

/// A contract row carrying a send in flight is the row its corridor's index
/// names for that number, and no other.
fn send_indexed(state: &State, contract: &crate::types::Contract) -> Result<(), String> {
    let Some(s) = &contract.send else { return Ok(()) };
    if s.status != crate::types::SendStatus::Sent {
        return Ok(());
    }
    let indexed = state
        .members
        .get(&s.row)
        .and_then(|m| m.corridor.as_deref())
        .and_then(|partner| state.corridors.get(partner))
        .and_then(|c| c.in_flight.get(&s.n))
        .copied();
    if indexed != Some(contract.id) {
        return Err(format!(
            "contract {}: a send in flight, number {} on row {}, which its corridor's index does not name",
            contract.id, s.n, s.row
        ));
    }
    // A hub's forward in flight is named by the inbound corridor's pending
    // entry for the partner's number it carries, and by nothing else.
    if let Some((in_row, n0)) = s.forwarded_from {
        let pending = state
            .members
            .get(&in_row)
            .and_then(|m| m.corridor.as_deref())
            .and_then(|partner| state.corridors.get(partner))
            .and_then(|c| c.forwards.get(&n0))
            .copied();
        if pending != Some(crate::types::Forward { row: s.row, m: s.n }) {
            return Err(format!(
                "contract {}: a forward in flight that the corridor of row {in_row} does not hold pending for number {n0}",
                contract.id
            ));
        }
    }
    Ok(())
}

fn corridor_holds(state: &State, partner: &str, c: &crate::types::Corridor) -> Result<(), String> {
    use crate::types::SendStatus;
    let Some(m) = state.members.get(&c.row) else {
        return Err(format!("corridor {partner}: its row {} is not a member", c.row));
    };
    if m.corridor.as_deref() != Some(partner) {
        return Err(format!("corridor {partner}: its row {} is the corridor to {:?}", c.row, m.corridor));
    }
    if !m.keys.is_empty() {
        return Err(format!("corridor {partner}: its row {} holds a key", c.row));
    }
    if m.consensus_key.is_some() || state.validators.contains_key(&c.row) {
        return Err(format!("corridor {partner}: its row {} holds a consensus key", c.row));
    }
    if m.guardian.is_some() || m.pending_rotation.is_some() {
        return Err(format!("corridor {partner}: its row {} holds a guardian set", c.row));
    }
    if state.seed_members.contains_key(&c.row) {
        return Err(format!("corridor {partner}: its row {} declares a seed", c.row));
    }
    // An open corridor's row is active; a closed corridor's row has
    // exited, or stays active while it owes (`corridor::enact_close`).
    let status_holds = match c.status {
        crate::types::CorridorStatus::Open => m.status == MemberStatus::Active,
        crate::types::CorridorStatus::Closed => matches!(m.status, MemberStatus::Active | MemberStatus::Exited),
    };
    if !status_holds {
        return Err(format!("corridor {partner} is {:?} and its row {} is {:?}", c.status, c.row, m.status));
    }
    // The sends in flight: each a contract row carrying this very send, in
    // flight, in its sender's own set, which holds nothing but them.
    if c.in_flight.keys().next_back().is_some_and(|&n| n >= c.next_send) {
        return Err(format!("corridor {partner}: a send numbered past the next, {}", c.next_send));
    }
    let mut waiting = 0usize;
    for (&n, &id) in &c.in_flight {
        let Some(contract) = state.contracts.get(&id) else {
            return Err(format!("corridor {partner}: send {n} names contract {id}, which is gone"));
        };
        let carried = contract
            .send
            .as_ref()
            .is_some_and(|s| s.row == c.row && s.n == n && s.status == SendStatus::Sent);
        if !carried {
            return Err(format!("corridor {partner}: send {n} names contract {id}, which does not carry it in flight"));
        }
        if !c.waiting.get(&contract.debtor).is_some_and(|set| set.contains(&n)) {
            return Err(format!("corridor {partner}: send {n} is not in its sender's set"));
        }
        waiting += 1;
    }
    if c.waiting.values().map(|set| set.len()).sum::<usize>() != waiting || c.waiting.values().any(|s| s.is_empty()) {
        return Err(format!("corridor {partner}: the senders' sets name a number not in flight"));
    }
    // The window.
    let window_end = c.next_mirror.saturating_add(edet_kernel::constants::CORRIDOR_WINDOW);
    if c.handled.keys().next().is_some_and(|&n| n < c.next_mirror)
        || c.handled.keys().next_back().is_some_and(|&n| n >= window_end)
    {
        return Err(format!("corridor {partner}: a mirrored record outside the window"));
    }
    if c.handled.contains_key(&c.next_mirror)
        || c.refused.contains(&c.next_mirror)
        || c.forwards.contains_key(&c.next_mirror)
    {
        return Err(format!("corridor {partner}: the watermark {} stands on a number handled", c.next_mirror));
    }
    if c.refused.iter().next().is_some_and(|&n| n < c.next_mirror)
        || c.refused.iter().next_back().is_some_and(|&n| n >= window_end)
    {
        return Err(format!("corridor {partner}: a refused number outside the window"));
    }
    if c.forwards.keys().next_back().is_some_and(|&n| n >= window_end) {
        return Err(format!("corridor {partner}: a forward past the window"));
    }
    // Every pending forward names an onward send in flight on the outbound
    // row's corridor that carries this very number.
    for (&n, f) in &c.forwards {
        let carried = state
            .members
            .get(&f.row)
            .and_then(|m| m.corridor.as_deref())
            .and_then(|out| state.corridors.get(out))
            .and_then(|out| out.in_flight.get(&f.m))
            .and_then(|id| state.contracts.get(id))
            .and_then(|k| k.send.as_ref())
            .is_some_and(|s| s.status == SendStatus::Sent && s.forwarded_from == Some((c.row, n)));
        if !carried {
            return Err(format!(
                "corridor {partner}: number {n} is forwarded as send {} of row {}, which does not carry it",
                f.m, f.row
            ));
        }
    }
    let runs_hold = c.entered.first().is_some_and(|&(from, _)| from <= c.next_mirror)
        && c.entered.last().is_some_and(|&(from, _)| from < window_end)
        && c.entered.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 <= w[1].1);
    if !runs_hold {
        return Err(format!("corridor {partner}: the days its numbers entered the window are not in order"));
    }
    let mirrored_hold = c.mirrored.iter().all(|&(from, to, _)| from <= to && to < c.next_mirror)
        && c.mirrored.windows(2).all(|w| w[0].1 < w[1].0 && w[0].1 + 1 < w[1].0);
    if !mirrored_hold {
        return Err(format!(
            "corridor {partner}: the runs of mirrored numbers are not sorted, disjoint and below the watermark"
        ));
    }
    if !c.partner_set.windows(2).all(|w| w[0].0 < w[1].0) {
        return Err(format!("corridor {partner}: the partner's set is not sorted by key, once each"));
    }
    let power: u128 = c.partner_set.iter().map(|&(_, p)| p as u128).sum();
    if power == 0 {
        return Err(format!("corridor {partner}: the partner's set carries no power"));
    }
    // The set was recorded at an epoch the ledger has reached: a record dated
    // ahead of the clock would be trusted past its period.
    if c.recorded_epoch > state.epoch {
        return Err(format!(
            "corridor {partner}: the set was recorded at epoch {}, ahead of the ledger's {}",
            c.recorded_epoch, state.epoch
        ));
    }
    // A rate of nothing mirrors nothing and no step moves it; a unit of
    // nothing divides by nothing at the next unit update.
    if c.rate_ppb == 0 {
        return Err(format!("corridor {partner}: a rate of nothing"));
    }
    if c.partner_unit == 0 {
        return Err(format!("corridor {partner}: a partner unit of nothing"));
    }
    if m.address.is_some() {
        return Err(format!("corridor {partner}: its row {} has an address", c.row));
    }
    Ok(())
}

/// **A height a corridor follows never moves back**, except by a repointing:
/// `CorridorSetUpdate` and `CorridorPartnerUnit` each read a partner height past
/// the one recorded (`ET-COR-010`, `ET-COR-013`) and write it, and only the
/// vote that repoints a corridor, to another chain id or to the one it has,
/// re-anchors both at the height it read, which may be lower. So a height below
/// the one the last clean audit saw is a figure no update wrote unless a
/// repointing to this corridor's id is on record.
///
/// **Asked of the delta path only**, and of the corridors a block moved
/// (`heights` is the cache's memory of the last audit): the definition reads
/// one state and has no earlier one to compare it with, and a cache that is
/// cold holds nothing. The record is moved to what the block left either way.
pub(super) fn heights_hold<'a>(
    state: &State,
    partners: impl Iterator<Item = &'a String>,
    seen: &mut std::collections::BTreeMap<String, (u64, u64)>,
) -> Result<(), String> {
    for partner in partners {
        let Some(c) = state.corridors.get(partner) else {
            seen.remove(partner);
            continue;
        };
        let now = (c.partner_height, c.unit_height);
        if let Some(&(set, unit)) = seen.get(partner) {
            if (now.0 < set || now.1 < unit) && !repointed_to(state, partner) {
                return Err(format!(
                    "corridor {partner}: a height it follows moved back, from {set} and {unit} to {} and {}",
                    now.0, now.1
                ));
            }
        }
        seen.insert(partner.clone(), now);
    }
    Ok(())
}

/// Whether a repointing that names `partner` as the chain id it moves to has
/// been enacted and is still on record.
fn repointed_to(state: &State, partner: &str) -> bool {
    state.proposals.values().any(|p| {
        p.enacted && matches!(&p.kind, ProposalKind::RepointCorridor { new_chain_id, .. } if new_chain_id == partner)
    })
}

/// A member tagged as a corridor is the row of exactly that corridor.
pub(super) fn corridor_member_row(state: &State, id: MemberId, m: &Member) -> Result<(), String> {
    // A row seated with a key has the address it was seated with; a corridor
    // row, keyless, has none.
    if m.corridor.is_none() && m.address.is_none() && !m.keys.is_empty() {
        return Err(format!("member {id} holds a key and has no address"));
    }
    let Some(partner) = &m.corridor else { return Ok(()) };
    match state.corridors.get(partner) {
        Some(c) if c.row == id => Ok(()),
        _ => Err(format!("member {id} is the corridor to {partner}, which the registry does not name it for")),
    }
}
