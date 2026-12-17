//! **The state's shape under protocols 17 to 19**, as they wrote it.
//!
//! What protocol 20 changed: a row seated as the seller of an ordinary
//! purchase records who stands behind its first purchase (`Seat.stood`), a
//! field appended to the seat. Frozen here are the `Seat` without it, and the
//! `Member` and the `State` that hold it; every other type is the next
//! shape's, unchanged since 17 (`shapes/17.json`, traced off the build that
//! wrote protocol 19's homes, is what holds them to that).

use std::collections::{BTreeMap, BTreeSet};

use edet_kernel::flow;

use crate::journal::Journal;
use crate::types::*;

/// Protocols 17 to 19's seat: protocol 20's without the window it opens.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Seat {
    pub sponsor: MemberId,
    pub held: flow::Held,
    #[serde(default)]
    pub drawn_for: Option<MemberId>,
}

/// Protocols 17 to 19's member: protocol 20's, holding their `Seat`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Member {
    pub id: MemberId,
    pub keys: Vec<Key>,
    #[serde(default)]
    pub address: Option<[u8; 20]>,
    #[serde(default)]
    pub retired_keys: Vec<Key>,
    #[serde(default)]
    pub consensus_key: Option<Key>,
    pub status: MemberStatus,
    pub joined_epoch: u64,
    pub guardian: Option<GuardianConfig>,
    pub pending_rotation: Option<PendingRotation>,
    pub beneficiaries: BTreeMap<MemberId, f64>,
    pub supporters_of: BTreeSet<MemberId>,
    pub rep: Reputation,
    #[serde(default)]
    pub pos: u64,
    #[serde(default)]
    pub pos_parts: Vec<(u64, u64)>,
    pub debt_out: u64,
    pub bonds: BTreeMap<u64, u64>,
    pub bond_free_used: u32,
    pub bond_saturated_epochs: u64,
    pub bond_denied_this_epoch: bool,
    #[serde(default)]
    pub seat: Option<Seat>,
    #[serde(default)]
    pub seat_slot: bool,
    #[serde(default)]
    pub drawn: BTreeMap<MemberId, MemberId>,
    #[serde(default)]
    pub legs: Vec<(ContractId, ContractId)>,
    #[serde(default)]
    pub relieved: BTreeMap<MemberId, u64>,
    #[serde(default)]
    pub levied: u64,
    #[serde(default)]
    pub last_signed_epoch: u64,
    #[serde(default)]
    pub sold: Sold,
    #[serde(default)]
    pub corridor: Option<String>,
}

/// Protocols 17 to 19's state: protocol 20's, holding their `Member`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct State {
    pub params: crate::params::Params,
    pub epoch: u64,
    pub members: Journal<MemberId, Member, true>,
    pub next_member: MemberId,
    pub key_index: Journal<Key, MemberId, true>,
    pub edges: crate::journal::Stakes,
    pub reserved: Journal<(usize, usize), u64>,
    pub committed: flow::Committed,
    pub pool_reserved: Journal<(usize, usize), u64>,
    pub pool_committed: flow::Committed,
    pub seat_reserved: Journal<(usize, usize), u64>,
    pub seat_committed: flow::Committed,
    pub seed_members: BTreeMap<MemberId, u64>,
    pub seed_amended_this_epoch: u64,
    pub contracts: crate::journal::Book,
    pub next_contract: ContractId,
    pub forfeit_reserve: BTreeMap<MemberId, u64>,
    pub recovered: u64,
    pub proposals: Journal<ProposalId, Proposal>,
    pub next_proposal: ProposalId,
    pub validators: BTreeMap<MemberId, u64>,
    pub chain_id: String,
    pub applied_by_expiry: Journal<u64, BTreeSet<[u8; 32]>>,
    pub last_begin_secs: u64,
    pub pauses: BTreeMap<u64, u64>,
    pub started_epoch: u64,
    pub corridors: Journal<String, Corridor>,
    pub root_salt: [u8; 32],
}

impl Seat {
    /// **The seat in protocol 20's shape**: every field moved as it is, and
    /// no window. A row seated under protocol 19 had no first purchase stood
    /// behind, and gains none at the halt.
    pub fn into_next(self) -> crate::types::Seat {
        let Seat { sponsor, held, drawn_for } = self;
        crate::types::Seat { sponsor, held, drawn_for, stood: None }
    }
}

impl Member {
    /// **The member in protocol 20's shape**: every field moved as it is, the
    /// seat converted (`Seat::into_next`).
    pub fn into_next(self) -> crate::types::Member {
        let Member {
            id,
            keys,
            address,
            retired_keys,
            consensus_key,
            status,
            joined_epoch,
            guardian,
            pending_rotation,
            beneficiaries,
            supporters_of,
            rep,
            pos,
            pos_parts,
            debt_out,
            bonds,
            bond_free_used,
            bond_saturated_epochs,
            bond_denied_this_epoch,
            seat,
            seat_slot,
            drawn,
            legs,
            relieved,
            levied,
            last_signed_epoch,
            sold,
            corridor,
        } = self;
        crate::types::Member {
            id,
            keys,
            address,
            retired_keys,
            consensus_key,
            status,
            joined_epoch,
            guardian,
            pending_rotation,
            beneficiaries,
            supporters_of,
            rep,
            pos,
            pos_parts,
            debt_out,
            bonds,
            bond_free_used,
            bond_saturated_epochs,
            bond_denied_this_epoch,
            seat: seat.map(Seat::into_next),
            seat_slot,
            drawn,
            legs,
            relieved,
            levied,
            last_signed_epoch,
            sold,
            corridor,
        }
    }
}

impl State {
    /// **The state in protocol 20's shape**: every field moved as it is, each
    /// member converted (`Member::into_next`), so no row has its first
    /// purchase stood behind.
    pub fn into_next(self) -> crate::State {
        let State {
            params,
            epoch,
            members,
            next_member,
            key_index,
            edges,
            reserved,
            committed,
            pool_reserved,
            pool_committed,
            seat_reserved,
            seat_committed,
            seed_members,
            seed_amended_this_epoch,
            contracts,
            next_contract,
            forfeit_reserve,
            recovered,
            proposals,
            next_proposal,
            validators,
            chain_id,
            applied_by_expiry,
            last_begin_secs,
            pauses,
            started_epoch,
            corridors,
            root_salt,
        } = self;
        crate::State {
            params,
            epoch,
            members: members.into_iter().map(|(id, m)| (id, m.into_next())).collect(),
            next_member,
            key_index,
            claimed: Default::default(),
            cover: Default::default(),
            edges,
            reserved,
            committed,
            pool_reserved,
            pool_committed,
            seat_reserved,
            seat_committed,
            seed_members,
            seed_amended_this_epoch,
            contracts,
            next_contract,
            forfeit_reserve,
            recovered,
            proposals,
            next_proposal,
            validators,
            chain_id,
            applied_by_expiry,
            last_begin_secs,
            pauses,
            started_epoch,
            corridors,
            root_salt,
        }
    }
}

impl From<&crate::types::Seat> for Seat {
    fn from(s: &crate::types::Seat) -> Seat {
        Seat { sponsor: s.sponsor, held: s.held.clone(), drawn_for: s.drawn_for }
    }
}

impl From<&crate::types::Member> for Member {
    fn from(m: &crate::types::Member) -> Member {
        Member {
            id: m.id,
            keys: m.keys.clone(),
            address: m.address,
            retired_keys: m.retired_keys.clone(),
            consensus_key: m.consensus_key,
            status: m.status,
            joined_epoch: m.joined_epoch,
            guardian: m.guardian.clone(),
            pending_rotation: m.pending_rotation.clone(),
            beneficiaries: m.beneficiaries.clone(),
            supporters_of: m.supporters_of.clone(),
            rep: m.rep.clone(),
            pos: m.pos,
            pos_parts: m.pos_parts.clone(),
            debt_out: m.debt_out,
            bonds: m.bonds.clone(),
            bond_free_used: m.bond_free_used,
            bond_saturated_epochs: m.bond_saturated_epochs,
            bond_denied_this_epoch: m.bond_denied_this_epoch,
            seat: m.seat.as_ref().map(Seat::from),
            seat_slot: m.seat_slot,
            drawn: m.drawn.clone(),
            legs: m.legs.clone(),
            relieved: m.relieved.clone(),
            levied: m.levied,
            last_signed_epoch: m.last_signed_epoch,
            sold: m.sold,
            corridor: m.corridor.clone(),
        }
    }
}

/// **What a protocol-19 build would have written for `s`**, every window
/// dropped: how a harness writes a home of this shape with the build it
/// tests. Converted back, a state no row of which has a window open is the
/// state it came from.
impl From<&crate::State> for State {
    fn from(s: &crate::State) -> State {
        State {
            params: s.params.clone(),
            epoch: s.epoch,
            members: s.members.iter().map(|(&id, m)| (id, Member::from(m))).collect(),
            next_member: s.next_member,
            key_index: s.key_index.clone(),
            edges: s.edges.clone(),
            reserved: s.reserved.clone(),
            committed: s.committed.clone(),
            pool_reserved: s.pool_reserved.clone(),
            pool_committed: s.pool_committed.clone(),
            seat_reserved: s.seat_reserved.clone(),
            seat_committed: s.seat_committed.clone(),
            seed_members: s.seed_members.clone(),
            seed_amended_this_epoch: s.seed_amended_this_epoch,
            contracts: s.contracts.clone(),
            next_contract: s.next_contract,
            forfeit_reserve: s.forfeit_reserve.clone(),
            recovered: s.recovered,
            proposals: s.proposals.clone(),
            next_proposal: s.next_proposal,
            validators: s.validators.clone(),
            chain_id: s.chain_id.clone(),
            applied_by_expiry: s.applied_by_expiry.clone(),
            last_begin_secs: s.last_begin_secs,
            pauses: s.pauses.clone(),
            started_epoch: s.started_epoch,
            corridors: s.corridors.clone(),
            root_salt: s.root_salt,
        }
    }
}
