//! Inclusion proofs: proving one record against a state root, and checking
//! such a proof holding neither the ledger nor any secret.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::state::State;
use crate::types::{ContractId, MemberId};

use super::leaves::{hashes, id_key, replay_window, section_roots, sections, stake_row, Sections};
use super::{
    encode, fold_path, leaf_hash, leaf_salt, merkle, salt_marker, section_hash, value_digest, RootError, Section,
};

/// One record, provable against a root by someone holding neither the ledger
/// nor `root_salt`.
///
/// Carries its own leaf salt, which is the whole point: `verify` recomputes
/// the leaf and needs no secret, while `root_salt` — from which this salt was
/// derived one-way — never leaves the nodes that hold the ledger. What the
/// salt unblinds is this leaf in this epoch and nothing else: not the
/// siblings on the path, not this key's value in any other epoch
/// (`leaf_salt`).
///
/// The proof supplies hashes and a claimed position; it carries no
/// structure. Which side each sibling is on, and how many siblings each of
/// the two paths must hold, is derived by `verify` from `index`,
/// `leaf_count` and `section` — and the position is committed inside the leaf
/// hash while the count is committed at the section root, so both are part of
/// what the root signed rather than claims the proof gets to make.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InclusionProof {
    pub section: Section,
    /// The leaf's position among its section's leaves — its key's rank,
    /// since leaves sit in key order.
    pub index: u64,
    /// How many leaves the section held.
    pub leaf_count: u64,
    pub key: Vec<u8>,
    pub value: Vec<u8>,
    pub leaf_salt: [u8; 32],
    /// Sibling hashes, leaf up to its section's leaves root.
    pub path: Vec<[u8; 32]>,
    /// Sibling hashes, that section's root up to the state root.
    pub section_path: Vec<[u8; 32]>,
}

/// Prove that `key` holds `value` in `section` of this state.
///
/// `None` when the key is not in that section — this proves presence only.
/// Absence is provable against the same format (leaves are in key order,
/// every leaf commits to its index and every section commits to its leaf
/// count, so two adjacent leaves bracket a missing key) but is not
/// implemented; see the spec's §Standing.
pub fn prove(state: &State, section: Section, key: &[u8]) -> Result<Option<InclusionProof>, RootError> {
    let built = sections(state)?;
    let entries = built.get(section);
    let Some(index) = entries.iter().position(|(k, _)| k == key) else {
        return Ok(None);
    };
    let value = leaf_value(state, &built, section, key)?
        .ok_or_else(|| RootError("a leaf present in the section had no value".into()))?;

    let (_, path) = merkle(&hashes(entries), Some(index));
    let (_, section_path) = merkle(&section_roots(&built), Some(section.position()));

    Ok(Some(InclusionProof {
        section,
        index: index as u64,
        leaf_count: entries.len() as u64,
        leaf_salt: leaf_salt(&state.root_salt, salt_marker(state), section, key, &value_digest(&value)),
        key: key.to_vec(),
        value,
        path,
        section_path,
    }))
}

/// The `codec` bytes a leaf commits to, for the one key of a KEYED section.
///
/// `None` is the section not holding that key, which is what tells a patch a
/// leaf was removed — so `Stakes` answers `None` for an account the graph
/// does not name, matching `stake_keys`, and `Replay` for an epoch outside
/// the window. The `Ledger` leaf is not here: its value is built once with
/// the rest of the state (`ledger_leaf`) and carried, because two
/// constructions of one struct are two things that can disagree.
pub(super) fn record_value(state: &State, section: Section, key: &[u8]) -> Result<Option<Vec<u8>>, RootError> {
    let id = match <[u8; 8]>::try_from(key) {
        Ok(bytes) => Some(u64::from_be_bytes(bytes)),
        Err(_) => None,
    };
    match (section, id) {
        (Section::Members, Some(id)) => state.members.get(&id).map(|m| encode("member", m)).transpose(),
        (Section::Contracts, Some(id)) => state.contracts.get(&id).map(|c| encode("contract", c)).transpose(),
        (Section::Proposals, Some(id)) => state.proposals.get(&id).map(|p| encode("proposal", p)).transpose(),
        (Section::Validators, Some(id)) => state.validators.get(&id).map(|p| encode("validator", p)).transpose(),
        (Section::Stakes, Some(id)) if holds_a_stake_row(state, id) => {
            encode("stake row", &stake_row(state, id)).map(Some)
        }
        (Section::Replay, Some(epoch)) if replay_window(state.epoch).contains(&epoch) => {
            let no_ids: BTreeSet<[u8; 32]> = BTreeSet::new();
            encode("replay bucket", state.applied_by_expiry.get(&epoch).unwrap_or(&no_ids)).map(Some)
        }
        // The corridor whose row this is, through the row's own tag.
        (Section::Corridors, Some(row)) => state
            .members
            .get(&row)
            .and_then(|m| m.corridor.as_deref())
            .and_then(|partner| state.corridors.get(partner))
            .map(|c| encode("corridor", c))
            .transpose(),
        _ => Ok(None),
    }
}

/// Whether the `Stakes` section holds a leaf for this account — the
/// membership test of `stake_keys`, answered for one id without building the
/// set. Two range probes rather than a walk.
fn holds_a_stake_row(state: &State, id: u64) -> bool {
    let c = id as usize;
    state.members.contains_key(&id)
        || state.edges.range((c, 0)..=(c, usize::MAX)).next().is_some()
        || state.reserved.range((c, 0)..=(c, usize::MAX)).next().is_some()
        || state.pool_reserved.range((c, 0)..=(c, usize::MAX)).next().is_some()
        || state.seat_reserved.range((c, 0)..=(c, usize::MAX)).next().is_some()
}

/// The `codec` bytes a leaf commits to, for any section.
fn leaf_value(state: &State, built: &Sections, section: Section, key: &[u8]) -> Result<Option<Vec<u8>>, RootError> {
    match section {
        Section::Ledger if key.is_empty() => Ok(Some(built.ledger_value.clone())),
        Section::Ledger => Ok(None),
        keyed => record_value(state, keyed, key),
    }
}

/// Prove member `id`'s record. The common case: a member showing what the
/// ledger said about them at a height whose root was published.
pub fn prove_member(state: &State, id: MemberId) -> Result<Option<InclusionProof>, RootError> {
    prove(state, Section::Members, &id_key(id))
}

/// Prove contract `id`'s record — the other common case, and the one an
/// arbitrator asks for.
pub fn prove_contract(state: &State, id: ContractId) -> Result<Option<InclusionProof>, RootError> {
    prove(state, Section::Contracts, &id_key(id))
}

/// Check a proof against a root.
///
/// Needs nothing else: no ledger, no node, no `root_salt`. A member can hand
/// this and a published root to somebody who has never run edet.
///
/// Two folds and one section hash, each against a shape the proof does not
/// get to choose: the leaf's fold is derived from its committed `index` and
/// the `leaf_count` that must then hash into the section root, and the top
/// fold from the section's fixed position in the eight-section tree. Each
/// fold consumes exactly the siblings its shape dictates, so a hash cannot be
/// moved across the boundary between them, and a path cannot be replayed at
/// another position or against a tree of another size.
pub fn verify(root: &[u8; 32], proof: &InclusionProof) -> bool {
    let leaf = leaf_hash(&proof.leaf_salt, proof.section, proof.index, &proof.key, &proof.value);
    let Some(leaves_root) = fold_path(leaf, proof.index, proof.leaf_count, &proof.path) else {
        return false;
    };
    let section_root = section_hash(proof.section, proof.leaf_count, &leaves_root);
    let Some(top) =
        fold_path(section_root, proof.section.position() as u64, Section::ALL.len() as u64, &proof.section_path)
    else {
        return false;
    };
    &top == root
}
