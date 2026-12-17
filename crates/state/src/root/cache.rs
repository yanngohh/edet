//! The incremental tree: per-section trees patched from the rows a block
//! wrote, and the cache that refreshes the root from them.

use std::collections::BTreeSet;

use crate::journal::Dirty;
use crate::state::State;
use crate::types::{ContractId, MemberId};

use super::leaves::{check_replay_window, id_key, ledger_leaf, section_leaves, sections, Leaves};
use super::proof::{record_value, InclusionProof};
use super::{
    empty_section, fold_level, inner_hash, leaf_hash, leaf_salt, merkle, salt_marker, section_hash, value_digest,
    RootError, Section,
};

// ------------------------------------------------------ the incremental root ----

/// One section's tree, held level by level so a patch can fold a changed leaf
/// to the section root without touching its neighbours.
///
/// `levels[0]` is the leaf hashes in key order; each level above is the fold
/// of the one below, and the last holds a single node. `leaves` keeps the key
/// bytes beside each hash, so a patch can find a key's position and a proof
/// can be read off without rebuilding anything.
#[derive(Clone, Debug, Default)]
pub(super) struct SectionTree {
    leaves: Leaves,
    pub(super) levels: Vec<Vec<[u8; 32]>>,
    pub(super) root: [u8; 32],
}

/// The root of a section's leaves — the top of `levels`, or the empty
/// section's own domain-separated hash.
fn leaves_root(levels: &[Vec<[u8; 32]>]) -> [u8; 32] {
    match levels.last() {
        Some(top) if !top.is_empty() => top[0],
        _ => empty_section(),
    }
}

impl SectionTree {
    pub(super) fn built(section: Section, leaves: Leaves) -> SectionTree {
        let mut levels = vec![leaves.iter().map(|(_, h)| *h).collect::<Vec<[u8; 32]>>()];
        while levels.last().expect("levels always holds the leaf level").len() > 1 {
            let (up, _, _) = fold_level(levels.last().expect("levels always holds the leaf level"), None);
            levels.push(up);
        }
        let root = section_hash(section, leaves.len() as u64, &leaves_root(&levels));
        SectionTree { leaves, levels, root }
    }

    /// Fold `dirty` leaf positions up to the section root, recomputing only
    /// the nodes above them.
    ///
    /// A node one level up changes exactly when one of its children did, or
    /// when it gained a second child — and a leaf that gained a sibling was
    /// itself appended, so it is in `dirty` and its parent falls out of the
    /// same rule. The level is still resized where it grew, and everything
    /// from the previously-promoted node's parent to the new end is marked,
    /// which is the same set arrived at from the other side.
    ///
    /// `O(k log N)` inner hashes for `k` dirty leaves.
    fn refold(&mut self, section: Section, dirty: BTreeSet<usize>) {
        let mut dirty = dirty;
        let mut level = 0usize;
        loop {
            let n = self.levels[level].len();
            if n <= 1 {
                break;
            }
            let want = n.div_ceil(2);
            if self.levels.len() == level + 1 {
                self.levels.push(Vec::new());
            }
            let mut next: BTreeSet<usize> = dirty.iter().map(|i| i / 2).collect();
            let above = self.levels[level + 1].len();
            if above != want {
                self.levels[level + 1].resize(want, [0u8; 32]);
                next.extend(above.saturating_sub(1)..want);
            }
            let (below, at) = self.levels.split_at_mut(level + 1);
            let src = &below[level];
            let dst = &mut at[0];
            for &j in &next {
                dst[j] = if 2 * j + 1 < n { inner_hash(&src[2 * j], &src[2 * j + 1]) } else { src[2 * j] };
            }
            dirty = next;
            level += 1;
        }
        self.levels.truncate(level + 1);
        self.root = section_hash(section, self.leaves.len() as u64, &leaves_root(&self.levels));
    }

    /// The sibling hashes from `index` to the section's leaves root, by the
    /// rule `fold_level` folds with: a node at an even position takes the one
    /// to its right unless it is the last of an odd level, in which case it is
    /// promoted and takes none.
    fn path(&self, index: usize) -> Vec<[u8; 32]> {
        let mut path = Vec::new();
        let mut t = index;
        for level in &self.levels {
            let n = level.len();
            if n <= 1 {
                break;
            }
            if t.is_multiple_of(2) {
                if t + 1 < n {
                    path.push(level[t + 1]);
                }
            } else {
                path.push(level[t - 1]);
            }
            t /= 2;
        }
        path
    }
}

/// What a section's journals say a refresh has to do to it.
enum Patch {
    Clean,
    Keys(BTreeSet<Vec<u8>>),
    All,
}

/// **The state root a validator computes.** The same 32 bytes as
/// [`state_root`], reached by rehashing the rows a block wrote and the paths
/// above them instead of the whole ledger.
///
/// The pure [`state_root`] stays the DEFINITION, and the two are held equal
/// after every transition in the tree — by the state harness, by the swarm
/// driver, and by `the_cached_root_is_the_definition`. This is the same
/// discipline `invariants::audit` and `audit_with_cache` are under, and for
/// the same reason: a cache that could disagree with its definition is a
/// consensus fault rather than a performance one.
///
/// What makes it sound is not a rule the call sites keep. It is
/// [`crate::journal::Journal`]: every mutable path to a committed map either
/// records its key or marks the whole map, so the worst a missed attribution
/// can cost is a rebuild. What makes it CHEAP is that every whole-map
/// mutation in the tree sits at the epoch boundary or behind a governance
/// transition, and every per-block path is a point operation.
///
/// Two sections are rebuilt on every refresh and counted: `Validators`, which
/// is a handful of leaves, and the scalar `Ledger` leaf, which is never clean
/// because `last_begin_secs` moves on every block that did work.
///
/// Not persisted. `Replica::open` builds it once from the snapshot, which is
/// the price of one boundary block.
#[derive(Clone, Debug, Default)]
pub struct RootCache {
    /// `salt_marker` at the last build. `None` is cold.
    marker: Option<u64>,
    pub(super) sections: [SectionTree; Section::ALL.len()],
    root: [u8; 32],
    /// The scalar leaf's bytes, so `prove` can serve it without a second
    /// `LedgerLeaf`.
    ledger_value: Vec<u8>,
    leaves_hashed: u64,
    full_builds: u64,
    structural_rebuilds: u64,
}

impl RootCache {
    /// Leaf hashes computed since this cache was created. The point of the
    /// cache is a cost, and a cost claim needs a figure a probe can read.
    pub fn leaves_hashed(&self) -> u64 {
        self.leaves_hashed
    }

    /// Whole-tree builds: one per epoch boundary, plus one to warm a cold
    /// cache.
    pub fn full_builds(&self) -> u64 {
        self.full_builds
    }

    /// Sections rebuilt because a patch found a leaf removed or inserted in
    /// the middle. **No section moves inside an epoch** — every removal is at
    /// the boundary, and every append is at the end — so this stays at zero
    /// between two boundaries, and a counter is how that claim is watched
    /// rather than asserted.
    pub fn structural_rebuilds(&self) -> u64 {
        self.structural_rebuilds
    }

    /// Bring the cache up to `state` and return the root.
    ///
    /// Drains every journal, so calling this is what makes the next call
    /// incremental — and what a caller that does NOT want the root must still
    /// do, through [`RootCache::discard`], or a state nobody refreshes
    /// accumulates keys it will never spend.
    pub fn refresh(&mut self, state: &mut State) -> Result<[u8; 32], RootError> {
        let patches = self.take_patches(state);
        if self.marker != Some(salt_marker(state)) {
            return self.full_build(state);
        }
        // The window is checked here as well as inside the full build: a
        // patch that ignored a stray bucket would answer where the definition
        // errors.
        check_replay_window(state)?;
        for (section, patch) in Section::ALL.into_iter().zip(patches) {
            // Rebuilt on every refresh: a handful of validator leaves, and a
            // scalar leaf that is never clean.
            if matches!(section, Section::Validators | Section::Ledger) {
                self.rebuild(state, section)?;
                continue;
            }
            match patch {
                Patch::Clean => {}
                Patch::All => self.rebuild(state, section)?,
                Patch::Keys(keys) => {
                    if !self.patch(state, section, &keys)? {
                        self.structural_rebuilds += 1;
                        self.rebuild(state, section)?;
                    }
                }
            }
        }
        self.ledger_value = ledger_leaf(state)?.0;
        self.root = merkle(&self.section_roots(), None).0;
        Ok(self.root)
    }

    /// Drain the journals and forget everything, for a caller that is not
    /// asking for a root. A state whose journals are never drained
    /// accumulates keys; a cache that let them be dropped unseen would serve
    /// a stale root, so the two happen together.
    pub fn discard(&mut self, state: &mut State) {
        let _ = self.take_patches(state);
        self.marker = None;
    }

    /// Prove one record, off the cache. Must equal [`prove`] on every state,
    /// which `a_proof_from_the_cache_is_the_definitions_proof` holds it to.
    pub fn prove(&self, state: &State, section: Section, key: &[u8]) -> Result<Option<InclusionProof>, RootError> {
        if self.marker.is_none() {
            return Err(RootError("the root cache is cold: refresh it before proving from it".into()));
        }
        let tree = &self.sections[section.position()];
        let Ok(index) = tree.leaves.binary_search_by(|(k, _)| k.as_slice().cmp(key)) else {
            return Ok(None);
        };
        let value = match section {
            Section::Ledger => self.ledger_value.clone(),
            keyed => record_value(state, keyed, key)?
                .ok_or_else(|| RootError("a leaf present in the section had no value".into()))?,
        };
        let (_, section_path) = merkle(&self.section_roots(), Some(section.position()));
        Ok(Some(InclusionProof {
            section,
            index: index as u64,
            leaf_count: tree.leaves.len() as u64,
            leaf_salt: leaf_salt(&state.root_salt, salt_marker(state), section, key, &value_digest(&value)),
            key: key.to_vec(),
            value,
            path: tree.path(index),
            section_path,
        }))
    }

    pub fn prove_member(&self, state: &State, id: MemberId) -> Result<Option<InclusionProof>, RootError> {
        self.prove(state, Section::Members, &id_key(id))
    }

    pub fn prove_contract(&self, state: &State, id: ContractId) -> Result<Option<InclusionProof>, RootError> {
        self.prove(state, Section::Contracts, &id_key(id))
    }

    fn section_roots(&self) -> Vec<[u8; 32]> {
        Section::ALL.iter().map(|s| self.sections[s.position()].root).collect()
    }

    /// Every journal's dirty set, drained once, mapped onto the sections that
    /// read it.
    ///
    /// `Stakes` is the one section fed by four journals: an edge, a credit
    /// reservation or a seat reservation is dirty at its CREDITOR's row, and a
    /// new member is a new empty row, so a member key is a stake key too.
    fn take_patches(&self, state: &mut State) -> [Patch; Section::ALL.len()] {
        let members = state.members.take_dirty();
        let contracts = state.contracts.take_dirty();
        let proposals = state.proposals.take_dirty();
        let edges = state.edges.take_dirty();
        let reserved = state.reserved.take_dirty();
        let pooled = state.pool_reserved.take_dirty();
        let seat_reserved = state.seat_reserved.take_dirty();
        let replay = state.applied_by_expiry.take_dirty();
        let corridors = state.corridors.take_dirty();

        let ids = |d: &Dirty<u64>| -> Patch {
            match d {
                Dirty::Clean => Patch::Clean,
                Dirty::All => Patch::All,
                Dirty::Keys(keys) => Patch::Keys(keys.iter().map(|id| id_key(*id).to_vec()).collect()),
            }
        };

        let stakes = {
            let graph = [&edges, &reserved, &pooled, &seat_reserved];
            if matches!(members, Dirty::All) || graph.iter().any(|d| matches!(d, Dirty::All)) {
                Patch::All
            } else {
                let mut keys: BTreeSet<Vec<u8>> = BTreeSet::new();
                if let Dirty::Keys(m) = &members {
                    keys.extend(m.iter().map(|id| id_key(*id).to_vec()));
                }
                for d in graph {
                    if let Dirty::Keys(e) = d {
                        keys.extend(e.iter().map(|&(c, _)| id_key(c as u64).to_vec()));
                    }
                }
                if keys.is_empty() {
                    Patch::Clean
                } else {
                    Patch::Keys(keys)
                }
            }
        };

        // A corridor is journaled by its partner id and hashed by its row: a
        // repointing moves the id and keeps the row, so the leaf is patched
        // in place, and the id it left answers nothing and is skipped.
        let corridor_rows = match &corridors {
            Dirty::Clean => Patch::Clean,
            Dirty::All => Patch::All,
            Dirty::Keys(partners) => {
                let keys: BTreeSet<Vec<u8>> = partners
                    .iter()
                    .filter_map(|p| state.corridors.get(p).map(|c| id_key(c.row).to_vec()))
                    .collect();
                if keys.is_empty() {
                    Patch::Clean
                } else {
                    Patch::Keys(keys)
                }
            }
        };

        let mut out = [const { Patch::Clean }; Section::ALL.len()];
        out[Section::Members.position()] = ids(&members);
        out[Section::Contracts.position()] = ids(&contracts);
        out[Section::Proposals.position()] = ids(&proposals);
        out[Section::Stakes.position()] = stakes;
        out[Section::Replay.position()] = ids(&replay);
        out[Section::Corridors.position()] = corridor_rows;
        // `Validators` and `Ledger` are not journaled: both are rebuilt on
        // every refresh, and a patch for them would be a second answer to a
        // question already settled.
        out
    }

    /// The whole tree, through the definition's own construction. One per
    /// epoch boundary — where the salt marker moves and every leaf's hash
    /// changes anyway — plus one to warm a cold cache.
    fn full_build(&mut self, state: &State) -> Result<[u8; 32], RootError> {
        let built = sections(state)?;
        let mut hashed = 0u64;
        for (position, leaves) in built.leaves.into_iter().enumerate() {
            hashed += leaves.len() as u64;
            self.sections[position] = SectionTree::built(Section::ALL[position], leaves);
        }
        self.ledger_value = built.ledger_value;
        self.leaves_hashed += hashed;
        self.full_builds += 1;
        self.marker = Some(salt_marker(state));
        self.root = merkle(&self.section_roots(), None).0;
        Ok(self.root)
    }

    fn rebuild(&mut self, state: &State, section: Section) -> Result<(), RootError> {
        let leaves = section_leaves(state, section)?;
        self.leaves_hashed += leaves.len() as u64;
        self.sections[section.position()] = SectionTree::built(section, leaves);
        Ok(())
    }

    /// Recompute the named leaves in place. `false` when the section moved
    /// under them — a removal, or an insert that is not at the end — which
    /// §Implementation says cannot happen inside an epoch, and which the
    /// caller answers with a rebuild and a counter rather than a wrong root.
    fn patch(&mut self, state: &State, section: Section, keys: &BTreeSet<Vec<u8>>) -> Result<bool, RootError> {
        let marker = salt_marker(state);
        let mut dirty: BTreeSet<usize> = BTreeSet::new();
        let mut hashed = 0u64;
        let tree = &mut self.sections[section.position()];
        for key in keys {
            let value = record_value(state, section, key)?;
            let at = tree.leaves.binary_search_by(|(k, _)| k.as_slice().cmp(key.as_slice()));
            match (value, at) {
                (Some(bytes), Ok(index)) => {
                    let salt = leaf_salt(&state.root_salt, marker, section, key, &value_digest(&bytes));
                    let hash = leaf_hash(&salt, section, index as u64, key, &bytes);
                    tree.leaves[index].1 = hash;
                    tree.levels[0][index] = hash;
                    dirty.insert(index);
                    hashed += 1;
                }
                (Some(bytes), Err(index)) if index == tree.leaves.len() => {
                    let salt = leaf_salt(&state.root_salt, marker, section, key, &value_digest(&bytes));
                    let hash = leaf_hash(&salt, section, index as u64, key, &bytes);
                    tree.leaves.push((key.clone(), hash));
                    tree.levels[0].push(hash);
                    dirty.insert(index);
                    hashed += 1;
                }
                // A key that was never here and still is not: a journal may
                // over-report, and one leaf not recomputed is the whole cost.
                (None, Err(_)) => {}
                // A removal, or an insert before the end.
                (None, Ok(_)) | (Some(_), Err(_)) => return Ok(false),
            }
        }
        tree.refold(section, dirty);
        self.leaves_hashed += hashed;
        Ok(true)
    }
}
