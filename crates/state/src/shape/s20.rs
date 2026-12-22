//! **The state's shape under protocols 20 to 24**, as they wrote it.
//!
//! What protocol 25 changed: a purchase made with no node answering signs a
//! stretch of its buyer's count, and the ledger records each member's
//! (`Member.count`), the epoch a vote suspended a member in
//! (`Member.suspended_at`), the epoch a pending exit falls due at
//! (`Member.exit_at`), the epoch an active row was found empty in
//! (`Member.empty_since`) and the last guardian rotation that moved its keys
//! (`Member.last_rotation`), five fields appended to the member; and the
//! governed constants gained the pass life (`Params.pass_life`) and the cover
//! window (`Params.cover_window`), with `ParamKey` a variant for each,
//! appended, so every byte string of the old enum reads as it did. Frozen
//! here are the `Member` without the five, the `Params` without the two and
//! the `State` that holds them; every other type is the next shape's, unchanged since 20
//! (`shapes/20.json`, traced off the build that wrote protocol 24's homes, is
//! what holds them to that).

use std::collections::{BTreeMap, BTreeSet};

use edet_kernel::constants as k;
use edet_kernel::flow;

use crate::journal::Journal;
use crate::types::*;

/// Protocols 17 to 24's governed constants: protocol 25's without the pass
/// life and the cover window.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Params {
    pub v_base: f64,
    pub dust: f64,
    pub risk_k: f64,
    pub theta_adopt: f64,
    pub theta_adopt_validator: f64,
    pub seal_amounts: f64,
    pub stake_decay: f64,
    pub bond_fraction: f64,
    pub seat_fraction: f64,
    pub seed_rate: f64,
    pub cover_horizon: f64,
    pub bond_free_allowance: u32,
    pub bond_release_epochs: u64,
    pub bond_forfeit_epochs: u64,
    pub min_maturity_epochs: u64,
    pub fade_terms: f64,
    pub lapse: bool,
    pub stake_fraction: f64,
    pub gov_cooldown_epochs: u64,
    pub min_validators: u64,
    pub last_amend_epoch: BTreeMap<ParamKey, u64>,
    pub last_redenom_epoch: Option<u64>,
}

impl Params {
    /// **The governed constants in protocol 25's shape**: every field moved
    /// as it is, and the pass life and the cover window at their genesis
    /// values (`k::PASS_LIFE_EPOCHS`, `k::COVER_WINDOW_EPOCHS`), which no vote
    /// before protocol 25 could move.
    pub fn into_next(self) -> crate::params::Params {
        let Params {
            v_base,
            dust,
            risk_k,
            theta_adopt,
            theta_adopt_validator,
            seal_amounts,
            stake_decay,
            bond_fraction,
            seat_fraction,
            seed_rate,
            cover_horizon,
            bond_free_allowance,
            bond_release_epochs,
            bond_forfeit_epochs,
            min_maturity_epochs,
            fade_terms,
            lapse,
            stake_fraction,
            gov_cooldown_epochs,
            min_validators,
            last_amend_epoch,
            last_redenom_epoch,
        } = self;
        crate::params::Params {
            v_base,
            dust,
            risk_k,
            theta_adopt,
            theta_adopt_validator,
            seal_amounts,
            stake_decay,
            bond_fraction,
            seat_fraction,
            seed_rate,
            cover_horizon,
            bond_free_allowance,
            bond_release_epochs,
            bond_forfeit_epochs,
            min_maturity_epochs,
            fade_terms,
            lapse,
            stake_fraction,
            pass_life: k::PASS_LIFE_EPOCHS as f64,
            cover_window: k::COVER_WINDOW_EPOCHS as f64,
            gov_cooldown_epochs,
            min_validators,
            last_amend_epoch,
            last_redenom_epoch,
        }
    }
}

impl From<&crate::params::Params> for Params {
    fn from(p: &crate::params::Params) -> Params {
        Params {
            v_base: p.v_base,
            dust: p.dust,
            risk_k: p.risk_k,
            theta_adopt: p.theta_adopt,
            theta_adopt_validator: p.theta_adopt_validator,
            seal_amounts: p.seal_amounts,
            stake_decay: p.stake_decay,
            bond_fraction: p.bond_fraction,
            seat_fraction: p.seat_fraction,
            seed_rate: p.seed_rate,
            cover_horizon: p.cover_horizon,
            bond_free_allowance: p.bond_free_allowance,
            bond_release_epochs: p.bond_release_epochs,
            bond_forfeit_epochs: p.bond_forfeit_epochs,
            min_maturity_epochs: p.min_maturity_epochs,
            fade_terms: p.fade_terms,
            lapse: p.lapse,
            stake_fraction: p.stake_fraction,
            gov_cooldown_epochs: p.gov_cooldown_epochs,
            min_validators: p.min_validators,
            last_amend_epoch: p.last_amend_epoch.clone(),
            last_redenom_epoch: p.last_redenom_epoch,
        }
    }
}

/// Protocols 20 to 24's member: protocol 25's without its count, the epoch
/// of its suspension, the epoch its exit falls due at, the epoch it was found
/// empty in and its last rotation.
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

/// Protocols 20 to 24's state: protocol 25's, holding their `Params` and
/// their `Member`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct State {
    pub params: Params,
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

impl Member {
    /// **The member in protocol 25's shape**: every field moved as it is, an
    /// empty count, no epoch of suspension, no exit pending, no epoch found
    /// empty and no last rotation. A purchase booked before the halt signed no
    /// stretch, so no stretch is recorded; a member suspended before it has no
    /// epoch the ledger kept, so a purchase it signed offline is refused rather
    /// than booked as an IOU; an exit before it left in one act, so none
    /// waits; a row is found empty at the first sweep after the halt, and
    /// waits from there; and a key retired before the halt signs nothing,
    /// since no purchase signed before it carries offline terms.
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
            seat,
            seat_slot,
            drawn,
            legs,
            relieved,
            levied,
            last_signed_epoch,
            sold,
            corridor,
            count: Count::default(),
            suspended_at: None,
            exit_at: None,
            empty_since: None,
            last_rotation: None,
        }
    }
}

impl State {
    /// **The state in protocol 25's shape**: every field moved as it is, the
    /// governed constants and each member converted (`Params::into_next`,
    /// `Member::into_next`), so no count holds a stretch and the pass life
    /// and the cover window stand at their genesis values.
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
            params: params.into_next(),
            epoch,
            members: members.into_iter().map(|(id, m)| (id, m.into_next().into())).collect(),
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
            seat: m.seat.clone(),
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

/// **What a protocol-24 build would have written for `s`**, every count,
/// epoch of suspension, pending exit, epoch found empty and last rotation
/// dropped, and the pass life: how a harness writes a home of this shape with
/// the build it tests. Converted back, a state no member of which holds a
/// stretch, an epoch of suspension, a pending exit, an epoch found empty or a
/// last rotation, with the pass life at genesis, is the state it came from.
impl From<&crate::State> for State {
    fn from(s: &crate::State) -> State {
        State {
            params: Params::from(&s.params),
            epoch: s.epoch,
            members: s.members.iter().map(|(&id, m)| (id, Member::from(&**m))).collect(),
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
