//! The leaves of each section: the key and value of every record the root
//! commits to, and the per-section hashes built from them.

use std::collections::{BTreeMap, BTreeSet};

use rayon::prelude::*;
use serde::Serialize;

use edet_kernel::constants as k;

use crate::params::Params;
use crate::state::State;
use crate::types::{Contract, ContractId, Corridor, Member, MemberId, Proposal, ProposalId};

use super::{encode, leaf_hash, leaf_salt, merkle, salt_marker, section_hash, value_digest, RootError, Section};

/// A member id / contract id / proposal id / expiry epoch as leaf-key bytes.
/// Big-endian so the byte order matches the numeric order the `BTreeMap`
/// iterates in — which is what makes the leaves sorted by key, so a leaf's
/// `index` is its key's rank, which is what a non-membership proof would rest
/// on (§Standing).
pub(super) fn id_key(id: u64) -> [u8; 8] {
    id.to_be_bytes()
}

/// One creditor's row of the stake graph: `(debtor, stake, the part below it
/// in millionths of a minor unit, credit reserved, of it pooled, seat
/// reserved)`, debtor ascending, in minor units.
///
/// The one definition, called by the full build and by a proof alike: two
/// constructions of one leaf's value are two things that can disagree. Ids
/// are written as `u64` explicitly and never as `usize`, so the encoding does
/// not depend on the width of the machine that computed it.
///
/// Both reservation layers ride the same row because both are keyed by the
/// arc: an arc's credit hold and its seat hold are two facts about one edge,
/// and a section of their own would rehash a second tree for the same writes.
/// The pool's share of an arc's credit hold is a third fact about it: which
/// part a later request may move is what decides the next answer.
pub(super) fn stake_row(state: &State, creditor: u64) -> Vec<StakeRow> {
    let c = creditor as usize;
    let range = (c, 0)..=(c, usize::MAX);
    let mut row: BTreeMap<u64, (u64, u64, u64, u64, u64)> = BTreeMap::new();
    for (&(_, d), &w) in state.edges.range(range.clone()) {
        row.entry(d as u64).or_default().0 = w;
    }
    for (&(_, d), &p) in state.edges.parts().range(range.clone()) {
        row.entry(d as u64).or_default().4 = p as u64;
    }
    for (&(_, d), &r) in state.reserved.range(range.clone()) {
        row.entry(d as u64).or_default().1 = r;
    }
    for (&(_, d), &r) in state.pool_reserved.range(range.clone()) {
        row.entry(d as u64).or_default().2 = r;
    }
    for (&(_, d), &r) in state.seat_reserved.range(range) {
        row.entry(d as u64).or_default().3 = r;
    }
    row.into_iter().map(|(d, (w, r, p, s, part))| (d, w, part, r, p, s)).collect()
}

/// `(debtor, stake, the part below it, credit reserved, of it pooled, seat
/// reserved)`.
pub(super) type StakeRow = (u64, u64, u64, u64, u64, u64);

/// The accounts the `Stakes` section holds a leaf for: every member, plus any
/// creditor the graph names that is not one.
///
/// Invariant 3 refuses an edge naming an unknown account, so on any audited
/// ledger this is exactly the member set and the section appends precisely
/// when `Members` does. The union is there because the root must commit to
/// what the state HOLDS rather than to what an invariant says it should: a
/// root that skipped an edge because its creditor was missing from the member
/// table would commit to less than the ledger, silently, on exactly the state
/// the audit exists to catch.
pub(super) fn stake_keys(state: &State) -> BTreeSet<u64> {
    let mut keys: BTreeSet<u64> = state.members.keys().copied().collect();
    keys.extend(state.edges.keys().map(|&(c, _)| c as u64));
    keys.extend(state.reserved.keys().map(|&(c, _)| c as u64));
    keys.extend(state.pool_reserved.keys().map(|&(c, _)| c as u64));
    // A seat arc outlives the stake it was taken on — decay is floored at the
    // credit reservation and never at this one — so the seat map can name an
    // arc that `edges` no longer holds, and the root must commit to it.
    keys.extend(state.seat_reserved.keys().map(|&(c, _)| c as u64));
    keys
}

/// The replay window the `Replay` section is defined over: one leaf per epoch
/// in `[epoch, epoch + MAX_TX_LIFETIME_EPOCHS]`, whether or not the state
/// holds a bucket there.
///
/// Defined over the WINDOW and not over the map's keys, so an absent bucket
/// and an empty one are the same leaf: the root commits to the ledger, not to
/// a serialisation of it. A bucket outside the window is a `RootError` rather
/// than a leaf nobody could prove — `apply` refuses one at both ends
/// (`ET_TX_EXPIRED`, `ET_TX_WINDOW_TOO_LONG`) and `begin_block` prunes below
/// it, so the state machine cannot produce one.
pub(super) fn replay_window(epoch: u64) -> std::ops::RangeInclusive<u64> {
    epoch..=epoch.saturating_add(k::MAX_TX_LIFETIME_EPOCHS)
}

/// Refuse a state whose replay cache holds a bucket the `Replay` section has
/// no position for.
///
/// Asked by the definition and by the cache alike, and it has to be: a patch
/// that quietly ignored an out-of-window bucket would answer where the
/// definition errors, which is the one thing the two may never do. Two
/// lookups rather than a scan — the map is ordered, so its ends bound it.
pub(super) fn check_replay_window(state: &State) -> Result<(), RootError> {
    let window = replay_window(state.epoch);
    for (&e, _) in [state.applied_by_expiry.first_key_value(), state.applied_by_expiry.last_key_value()]
        .into_iter()
        .flatten()
    {
        if !window.contains(&e) {
            return Err(RootError(format!(
                "replay bucket {e} is outside the window [{}, {}] the section is defined over",
                window.start(),
                window.end()
            )));
        }
    }
    Ok(())
}

/// Everything in `State` that is not one of the six keyed sections.
///
/// A struct of references rather than an ad-hoc byte concatenation so the
/// field list is legible and `serde` does the framing. Every field is a
/// scalar or `O(U)`, which is what lets this be re-encoded on every block:
/// `last_begin_secs` moves on every block that did work, so this leaf is
/// never clean.
///
/// Two absences are deliberate. `root_salt` is committed to transitively —
/// every leaf's salt derives from it, so a node holding a different one
/// computes a different root and fails agreement at once — and including it
/// as a *value* would mean an inclusion proof for this leaf disclosed the
/// secret that keeps every other leaf unguessable. `key_index` is a function
/// of `members` and nothing else, and the audit round-trips it in both
/// directions on every block, so a divergent index is a halted node rather
/// than a silent one; committing it would put an `O(N)` map of public keys
/// back in this leaf for no claim the ledger does not already make.
#[derive(Serialize)]
struct LedgerLeaf<'a> {
    params: &'a Params,
    epoch: u64,
    next_member: MemberId,
    next_contract: ContractId,
    next_proposal: ProposalId,
    /// What this epoch's ceremonies have already admitted (§Governance). Not in
    /// the capacity path, but replicated and hashed like everything else: it is
    /// what the amendment rate bound subtracts, so two validators disagreeing
    /// about it would disagree about which amendments are valid.
    seed_amended_this_epoch: u64,
    chain_id: &'a str,
    last_begin_secs: u64,
    /// Who has declared a seed at all, and how much. The source arcs of the
    /// capacity path — a root that committed to the stake graph but not to
    /// these would let a validator move the community's covered credit
    /// without moving the hash.
    seed_members: &'a BTreeMap<MemberId, u64>,
    /// What is drawn through each seed arc. `O(U)`, so it stays here rather
    /// than becoming rows of its own.
    committed: &'a edet_kernel::flow::Committed,
    /// The pool's part of `committed`: which seed flow a later request may
    /// move. `O(U)`, like it.
    pool_committed: &'a edet_kernel::flow::Committed,
    /// What the live seats hold on each seed arc. `O(U)` for the same
    /// reason, and hashed for the same one: it is what bounds how many rows a
    /// community can ever seat, so a validator moving it without moving the
    /// hash would be moving the ledger's account table.
    seat_committed: &'a edet_kernel::flow::Committed,
    forfeit_reserve: &'a BTreeMap<MemberId, u64>,
    /// The reserve, negative debt nobody holds: it counts in the conservation
    /// the audit asks, so a validator moving it without moving the hash would
    /// be minting negative debt.
    recovered: u64,
    /// The days the chain did not run (`State::pauses`), one entry per
    /// outage: what turns a ledger epoch into a day, and what decides whether
    /// the next block resumes after a halt. `O(outages)`, so here.
    pauses: &'a BTreeMap<u64, u64>,
    /// The epoch the chain started running at (`State::started_epoch`): read
    /// by the views alone, and hashed like everything else, or two validators
    /// could serve a sales figure for different terms.
    started_epoch: u64,
}

/// One section's leaves: the key bytes kept alongside each leaf hash, so
/// `prove` can find a key's position without rebuilding the section.
pub(super) type Leaves = Vec<(Vec<u8>, [u8; 32])>;

/// Every section's leaves, in key order, indexed by the section's POSITION.
pub(super) struct Sections {
    pub(super) leaves: [Leaves; Section::ALL.len()],
    /// The ledger leaf's own encoded value, carried out of the one place it
    /// is built. `prove` needs it and must not construct a second
    /// `LedgerLeaf`: two constructions of the same struct are two things
    /// that can disagree the day a field is added to `State`, and the one
    /// inside `sections` is the one the exhaustive destructure guards.
    /// Record leaves are not carried the same way — re-encoding ONE record
    /// on demand is cheap, while holding every record's bytes would be paid
    /// on every block by `state_root`, which never looks at them.
    pub(super) ledger_value: Vec<u8>,
}

impl Sections {
    pub(super) fn get(&self, section: Section) -> &[(Vec<u8>, [u8; 32])] {
        &self.leaves[section.position()]
    }
}

/// Below this many leaves a section is hashed on the calling thread.
///
/// Dispatching a parallel job costs more than the hashes it would
/// distribute, and the definition is computed after every transition in the
/// state harness and the swarm, where most sections are a few hundred rows
/// at most and `Replay` is always thirty-one. **The bytes are identical
/// either way** — both collects are indexed, so both put every leaf back
/// where it started — which is what
/// `the_root_is_the_same_serially_and_in_parallel` holds them to, at a size
/// that crosses this line.
///
/// Measured as a RATIO, both branches in one sitting on one box. Where the
/// pool pays, at a fixed 2,000 edges: 1.3 ms against 1.7 ms at 1,000
/// members, 4.1 against 7.2 at 5,000, 60.0 against 135.5 at 100,000. Where
/// it does not: the swarm corpus, whose sections are hundreds of rows and
/// whose driver builds the definition after every transition, runs 284 s
/// against 124 s. So the line sits above every community-sized section and
/// below the sizes the pool was measured for.
const PARALLEL_LEAVES: usize = 1_024;

/// One section's leaves.
///
/// **Hashed in parallel, collected in ORDER.** A leaf commits its own index
/// and the tree folds the leaves in position, so the order is the format:
/// `par_iter().enumerate()` over an indexed parallel iterator collecting into
/// a `Result<Vec<_>, _>` puts every leaf back where it started, whatever
/// thread computed it and however many threads there were. A collect that
/// reordered — by completion, by hash, by anything — would be a different
/// root on a machine with a different core count, which is a consensus fault
/// rather than a performance one.
/// `the_root_is_the_same_serially_and_in_parallel` is the probe.
fn record_leaves<V: Serialize + Sync>(
    root_salt: &[u8; 32],
    marker: u64,
    section: Section,
    entries: impl Iterator<Item = (u64, V)>,
    what: &str,
) -> Result<Leaves, RootError> {
    let entries: Vec<(u64, V)> = entries.collect();
    let one = |index: usize, id: u64, value: &V| -> Result<(Vec<u8>, [u8; 32]), RootError> {
        let key = id_key(id).to_vec();
        let bytes = encode(what, value)?;
        let salt = leaf_salt(root_salt, marker, section, &key, &value_digest(&bytes));
        let hash = leaf_hash(&salt, section, index as u64, &key, &bytes);
        Ok((key, hash))
    };
    if entries.len() < PARALLEL_LEAVES {
        entries.iter().enumerate().map(|(i, (id, value))| one(i, *id, value)).collect()
    } else {
        entries
            .par_iter()
            .enumerate()
            .map(|(i, (id, value))| one(i, *id, value))
            .collect()
    }
}

/// The scalar leaf — everything in `State` that is not one of the seven keyed
/// sections — as its encoded value and its leaf hash.
///
/// **One construction of `LedgerLeaf`, and the completeness gate for all
/// eight sections.** `State` is destructured EXHAUSTIVELY here — no `..` rest
/// pattern — so adding a field to it fails to compile until the field is
/// placed: in this leaf, or in a keyed section with a binding here saying
/// which. That is the completeness mechanism (§Standing of the spec): a root
/// that quietly stopped covering part of the state would let a validator
/// alter it undetected, and since `app_hash` is this root, would also break
/// agreement silently rather than loudly.
///
/// Built in one place because both the full build and an incremental refresh
/// need it: two constructions of the same struct are two things that can
/// disagree the day a field is added.
pub(super) fn ledger_leaf(state: &State) -> Result<(Vec<u8>, [u8; 32]), RootError> {
    let State {
        // The seven keyed sections, each with leaves of its own; the
        // corridors one leaf a corridor, keyed by its row.
        members: _,
        contracts: _,
        proposals: _,
        validators: _,
        edges: _,
        reserved: _,
        pool_reserved: _,
        seat_reserved: _,
        applied_by_expiry: _,
        corridors: _,
        // A function of `members`, round-tripped in both directions by the
        // audit on every block, so a divergent index is a halted node rather
        // than a silent one. Committing it would put an `O(N)` map of public
        // keys in this leaf for no claim the ledger does not already make.
        key_index: _,
        // A function of `members` too, and a cost rather than a rule: a
        // reader checks each member it names, and a stale one answers nobody
        // (`journal::ClaimedKeys`). Not in the encoding, so nothing to commit.
        claimed: _,
        // A function of the stakes, the holds and the seed, a cost and never
        // a rule: a search it answers today's answers alike, and an absent
        // one answers nobody (`state::cover`). Not in the encoding.
        cover: _,
        // Committed transitively: every leaf's salt derives from it, so a
        // node holding a different one computes a different root and fails
        // agreement at once. As a leaf VALUE it would be disclosed by an
        // inclusion proof for this leaf, unblinding every other leaf.
        root_salt: _,
        // And the scalar leaf itself.
        params,
        epoch,
        next_member,
        next_contract,
        next_proposal,
        seed_amended_this_epoch,
        chain_id,
        last_begin_secs,
        seed_members,
        committed,
        pool_committed,
        seat_committed,
        forfeit_reserve,
        recovered,
        pauses,
        started_epoch,
    } = state;

    let leaf = LedgerLeaf {
        params,
        epoch: *epoch,
        next_member: *next_member,
        next_contract: *next_contract,
        next_proposal: *next_proposal,
        seed_amended_this_epoch: *seed_amended_this_epoch,
        chain_id,
        last_begin_secs: *last_begin_secs,
        seed_members,
        committed,
        pool_committed,
        seat_committed,
        forfeit_reserve,
        recovered: *recovered,
        pauses,
        started_epoch: *started_epoch,
    };
    let bytes = encode("ledger", &leaf)?;
    let key: &[u8] = &[];
    let salt = leaf_salt(&state.root_salt, salt_marker(state), Section::Ledger, key, &value_digest(&bytes));
    let hash = leaf_hash(&salt, Section::Ledger, 0, key, &bytes);
    Ok((bytes, hash))
}

/// One section's leaves, in key order.
///
/// The single definition of what each section holds. The full build calls it
/// eight times; [`RootCache`] calls it for a section it has to rebuild and
/// for the two it rebuilds on every block, so a cache can never disagree with
/// the definition about a section's contents — only about how much of it was
/// recomputed.
pub(super) fn section_leaves(state: &State, section: Section) -> Result<Leaves, RootError> {
    let salt = &state.root_salt;
    let marker = salt_marker(state);
    match section {
        Section::Members => {
            record_leaves::<&Member>(salt, marker, section, state.members.iter().map(|(k, v)| (*k, &**v)), "member")
        }
        Section::Contracts => record_leaves::<&Contract>(
            salt,
            marker,
            section,
            state.contracts.iter().map(|(k, v)| (*k, &**v)),
            "contract",
        ),
        Section::Proposals => {
            record_leaves::<&Proposal>(salt, marker, section, state.proposals.iter().map(|(k, v)| (*k, v)), "proposal")
        }
        Section::Validators => {
            record_leaves::<u64>(salt, marker, section, state.validators.iter().map(|(k, v)| (*k, *v)), "validator")
        }
        Section::Stakes => record_leaves::<Vec<StakeRow>>(
            salt,
            marker,
            section,
            stake_keys(state).into_iter().map(|c| (c, stake_row(state, c))),
            "stake row",
        ),
        Section::Replay => {
            check_replay_window(state)?;
            let no_ids: BTreeSet<[u8; 32]> = BTreeSet::new();
            record_leaves::<&BTreeSet<[u8; 32]>>(
                salt,
                marker,
                section,
                replay_window(state.epoch).map(|e| (e, state.applied_by_expiry.get(&e).unwrap_or(&no_ids))),
                "replay bucket",
            )
        }
        Section::Ledger => Ok(vec![(Vec::new(), ledger_leaf(state)?.1)]),
        // By row, the leaf's key: the registry is by partner id, and a row is
        // one corridor's for good (`invariants::corridors_hold`).
        Section::Corridors => {
            let mut rows: Vec<(u64, &Corridor)> = state.corridors.values().map(|c| (c.row, c)).collect();
            rows.sort_by_key(|&(row, _)| row);
            record_leaves::<&Corridor>(salt, marker, section, rows.into_iter(), "corridor")
        }
    }
}

/// Build every section's leaves.
pub(super) fn sections(state: &State) -> Result<Sections, RootError> {
    let mut leaves: [Leaves; Section::ALL.len()] = Default::default();
    for section in Section::ALL {
        leaves[section.position()] = section_leaves(state, section)?;
    }
    Ok(Sections { leaves, ledger_value: ledger_leaf(state)?.0 })
}

pub(super) fn hashes(entries: &[(Vec<u8>, [u8; 32])]) -> Vec<[u8; 32]> {
    entries.iter().map(|(_, h)| *h).collect()
}

/// The eight section roots, in top-tree position order.
pub(super) fn section_roots(built: &Sections) -> Vec<[u8; 32]> {
    Section::ALL
        .iter()
        .map(|&sec| {
            let entries = built.get(sec);
            section_hash(sec, entries.len() as u64, &merkle(&hashes(entries), None).0)
        })
        .collect()
}
