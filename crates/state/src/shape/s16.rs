//! **The state's shape under protocol 16**, as protocol 16 wrote it.
//!
//! What protocol 17 changed: the governed constants gained a ninth, the stake
//! fraction φ (`Params.stake_fraction`), and `ParamKey` its variant, appended,
//! so every byte string of the old enum reads as it did. Frozen here are
//! `Params` without φ and the `State` that holds it; every other type is the
//! next shape's (`s17`), unchanged since 16 (`shapes/16.json`, traced off the
//! protocol-16 build, is what holds them to that).

use std::collections::{BTreeMap, BTreeSet};

use edet_kernel::constants as k;
use edet_kernel::flow;

use super::s17::Member;
use crate::journal::Journal;
use crate::types::*;

/// Protocol 16's governed constants: protocol 17's without φ.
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
    pub gov_cooldown_epochs: u64,
    pub min_validators: u64,
    pub last_amend_epoch: BTreeMap<ParamKey, u64>,
    pub last_redenom_epoch: Option<u64>,
}

/// Protocol 16's state: protocol 17's (`s17::State`), holding protocol 16's
/// `Params`.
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

impl State {
    /// **The state in protocol 17's shape**: every field moved as it is, φ at
    /// its constant (`k::STAKE_FRACTION`), as a genesis founds it. Stakes
    /// standing were written whole and stay so; φ caps the ones written
    /// after the halt.
    pub fn into_next(self) -> super::s17::State {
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
            gov_cooldown_epochs,
            min_validators,
            last_amend_epoch,
            last_redenom_epoch,
        } = params;
        super::s17::State {
            params: crate::params::Params {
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
                stake_fraction: k::STAKE_FRACTION,
                gov_cooldown_epochs,
                min_validators,
                last_amend_epoch,
                last_redenom_epoch,
            },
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
        }
    }
}

/// **What a protocol-16 build would have written for `s`**, φ and every
/// window dropped (`s17::State::from`): how a harness writes a home of this
/// shape with the build it tests. Converted back, a state whose φ is the
/// constant and no row of which has a window open is the state it came from.
impl From<&crate::State> for State {
    fn from(s: &crate::State) -> State {
        State::from(&super::s17::State::from(s))
    }
}

/// What a protocol-16 build would have written for a state of protocol 17's
/// shape, φ dropped.
impl From<&super::s17::State> for State {
    fn from(s: &super::s17::State) -> State {
        let p = &s.params;
        State {
            params: Params {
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
                gov_cooldown_epochs: p.gov_cooldown_epochs,
                min_validators: p.min_validators,
                last_amend_epoch: p.last_amend_epoch.clone(),
                last_redenom_epoch: p.last_redenom_epoch,
            },
            epoch: s.epoch,
            members: s.members.clone(),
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
