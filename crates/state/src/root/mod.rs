//! The state root: a Merkle commitment to the whole ledger, from which a
//! single record can be proved to somebody who holds neither the ledger nor
//! any secret.
//!
//! Spec: the paper's §Implementation, deciding the paper
//! §Implementation D6.
//!
//! It is not `sha256(codec::encode(State))`. That hash answers one question —
//! "do we hold the same ledger" between nodes running the same binary — and
//! is unfit as a public commitment three ways: it commits to a serialization
//! rather than to the ledger (so an unrelated field added to `State` moves the
//! hash of an unchanged ledger), verifying it needs the entire state handed
//! over including everything §Standing of the reads spec exists to keep
//! private, and it can prove nothing about any single record.
//!
//! What is here is the same 32 bytes in the same place — `Replica::app_hash`,
//! every block, every vote — so the root a validator set certifies IS the
//! root that gets anchored. Two commitments, one certified and one published,
//! would be two things that can disagree.
//!
//! **The tree is incremental, and the leaf salt is what makes it so.** A
//! salt binds the EPOCH (`salt_marker`), so within an epoch an unchanged
//! record keeps its leaf hash and an ordinary block rehashes only the rows it
//! wrote and their paths ([`RootCache`]); at the boundary every salt changes
//! and the whole tree is rebuilt, on the block that already rewrites every
//! member row and decays every stake. A section's leaf COUNT is bound once,
//! at the section root, rather than inside every leaf, so seating a row does
//! not rehash its section. What that discloses is one bit per epoch about the
//! records adjacent to one's own in id order, to the subject of a proof and
//! to nobody else — [`leaf_salt`] states it exactly.
//!
//! [`state_root`] is the DEFINITION: a pure function of a `State`, consulting
//! no cache. [`RootCache::refresh`] is what a validator runs, and the state
//! harness holds the two equal after every transition in the tree, exactly as
//! `invariants::audit` holds `audit_with_cache`.

mod cache;
mod leaves;
mod proof;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::state::State;

pub use cache::RootCache;
use leaves::{section_roots, sections};
pub use proof::{prove, prove_contract, prove_member, verify, InclusionProof};

/// Salt derivation. Bumping this invalidates every previously published
/// root, which is why it is versioned rather than implicit.
pub const SALT_DOMAIN: &[u8] = b"edet-leaf-salt-v4";

/// Leaf preimage. See the paper's §Implementation: the record
/// encoding inside a leaf is still [`crate::codec`]'s, so this tag is what makes a
/// future encoding change a stateable migration instead of roots that
/// quietly stop matching.
pub const LEAF_DOMAIN: &[u8] = b"edet-leaf-v3";

/// The section root's preimage, which is where a section's leaf COUNT is
/// bound. Its own domain, because it is a third kind of node in the same
/// tree and the RFC 6962 argument that separates a leaf from an inner node
/// separates this from both.
pub const SECTION_DOMAIN: &[u8] = b"edet-section-v1";

/// An empty section still needs a hash, and it must not be a value any real
/// node could take — hence a domain string rather than zeroes.
pub const EMPTY_DOMAIN: &[u8] = b"edet-empty-section-v1";

/// RFC 6962 leaf/inner separation, extended to the section root. Without it
/// an inner node's preimage can be presented as a leaf, which is a known
/// inclusion-proof forgery.
const LEAF_PREFIX: u8 = 0x00;

const INNER_PREFIX: u8 = 0x01;

const SECTION_PREFIX: u8 = 0x02;

/// A record's [`crate::codec`] encoding failed, or the state carries a replay
/// bucket outside the window [`Section::Replay`] is defined over. The first is
/// only reachable for a value that cannot be serialized at all (`f64::NAN`
/// keys and the like are not a case this state machine can produce); the
/// second is made unreachable by `apply` (`ET_TX_EXPIRED`,
/// `ET_TX_WINDOW_TOO_LONG`) and `State::begin_block`'s pruning. Both are
/// propagated rather than papered over: a root that silently skipped a record
/// would be a root that commits to less than the ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootError(pub String);

impl std::fmt::Display for RootError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "state root: {}", self.0)
    }
}

impl std::error::Error for RootError {}

/// The eight trees the top root is built from. The order of `ALL` is part of
/// the format: it fixes each section's position in the top tree, so it may
/// not be reordered without bumping `LEAF_DOMAIN`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Section {
    Members,
    Contracts,
    Proposals,
    Validators,
    /// The stake graph, one leaf per account: that creditor's out-edges with
    /// what outstanding credit reserves out of each. A row of its own rather
    /// than a slice of one blob, so a settlement rehashes one creditor
    /// instead of every stake ever written.
    Stakes,
    /// The replay cache, one leaf per expiry epoch across the whole live
    /// window. A recorded id rehashes the epoch it expires in and nothing
    /// else.
    Replay,
    /// What is left of `State`: scalars, the governed parameters, and the
    /// three `O(U)` maps. One leaf, re-encoded on every block because
    /// `last_begin_secs` moves on every block that did work. See `LedgerLeaf`.
    Ledger,
    /// The corridors, one leaf per corridor keyed by its ROW id
    /// (`Corridor.row`, monotone, so an opening appends and a repointing
    /// patches in place): the partner's recorded set, the window ahead of the
    /// watermark, the runs below it and the index of the sends in flight. A
    /// row of its own rather than a slice of the ledger leaf, so a payment
    /// across one corridor rehashes that corridor and not every corridor the
    /// ledger holds. Appended last, so no section's position moved.
    Corridors,
}

impl Section {
    pub const ALL: [Section; 8] = [
        Section::Members,
        Section::Contracts,
        Section::Proposals,
        Section::Validators,
        Section::Stakes,
        Section::Replay,
        Section::Ledger,
        Section::Corridors,
    ];

    /// The byte that names this section inside every preimage. Assigned
    /// explicitly rather than derived from declaration order, so reordering
    /// the enum cannot silently renumber the sections — and fixed-width, so
    /// no section's identity can bleed into the bytes after it. A
    /// variable-length name would make the preimage's safety rest on no
    /// name being a prefix of another, which is a property of today's
    /// vocabulary rather than of the construction.
    ///
    /// Three tags differ from their position, deliberately: a verifier that
    /// derives one from the other passes every members-section fixture and
    /// fails only here, which is what `proof_fixture` exists to catch.
    pub fn tag(self) -> u8 {
        match self {
            Section::Members => 0,
            Section::Contracts => 1,
            Section::Proposals => 2,
            Section::Validators => 3,
            Section::Stakes => 5,
            Section::Replay => 6,
            Section::Ledger => 4,
            Section::Corridors => 7,
        }
    }

    /// This section's leaf position in the top tree — its index in `ALL`,
    /// never its tag.
    pub fn position(self) -> usize {
        Section::ALL.iter().position(|&x| x == self).expect("every Section is in ALL")
    }
}

fn sha(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

fn encode<T: Serialize>(what: &str, value: &T) -> Result<Vec<u8>, RootError> {
    crate::codec::encode(value).map_err(|e| RootError(format!("encoding {what}: {e}")))
}

/// The length prefix that frames every variable-length preimage component.
/// Framing is what makes the preimages injective: with each of key and value
/// preceded by its length, one byte string parses as exactly one
/// (key, value) pair, so no bytes can slide across the boundary between
/// them. Big-endian, matching `id_key`.
fn be_len(bytes: &[u8]) -> [u8; 8] {
    (bytes.len() as u64).to_be_bytes()
}

/// The block marker every leaf salt binds: the EPOCH.
///
/// One function, because it is the knob. Binding `last_begin_secs` instead
/// would re-salt every leaf on every block that did work, which is a full
/// rebuild per block and exactly what the tree costs without a cache; binding
/// nothing at all would leave an unchanged record recognisable for ever. The
/// epoch is the boundary that already rewrites every member row and decays
/// every stake, so the rebuild it forces costs nothing that block is not
/// already paying, and it bounds the disclosure window to one epoch.
pub fn salt_marker(state: &State) -> u64 {
    state.epoch
}

/// The salt for one leaf, derived from the chain's own `root_salt`.
///
/// Derived rather than used directly so that proving a leaf can disclose
/// THAT leaf's salt — which a verifier needs, since it recomputes the leaf —
/// without disclosing `root_salt`, which would let them brute-force every
/// sibling hash on the path and read the neighbouring records
/// (the paper's §Implementation).
///
/// The derivation binds the record's VALUE and the epoch marker
/// (`salt_marker`), not just its key, so a disclosed salt is the unblinding
/// key for exactly one epoch's value of one record. A salt derived from the
/// key alone would hand whoever once saw a proof for a leaf the means to
/// brute-force that leaf's value inside every later proof carrying it as a
/// sibling — record values live in small spaces, and the key's one permanent
/// salt would already be in their hands. With the value bound in, a changed
/// value has a salt no outsider can derive.
///
/// **What binding the epoch, rather than the block, discloses.** Within one
/// epoch an unchanged record keeps its leaf hash, so a member holding two of
/// their own proofs from that epoch learns, from the sibling hashes, whether
/// the record paired with theirs in id order changed between the two heights,
/// and at each level up whether a block of two, four, eight neighbours did.
/// Across epochs nothing links. A record's proof is served only to its
/// subject or to a validator, who holds the ledger anyway. What this does not
/// bound is resolution inside the window — a member may ask for a proof every
/// block — and a wider window would bound nothing an active prober cannot
/// already learn inside one. What it buys is the tree: an ordinary block
/// hashes the rows it wrote and their paths instead of the whole ledger.
///
/// `root_salt` remains the single per-chain secret, and its boundary is the
/// one the salt exists for: secret from anyone who was never given the ledger.
/// Whoever holds (or once held) the ledger holds `root_salt` and can derive
/// any salt directly — no derivation can defend against them, and none
/// tries.
///
/// The value enters as its DIGEST rather than in full, which binds exactly the
/// same thing under collision resistance — two values with one digest is a
/// SHA-256 collision — and hashes a large value once instead of twice.
///
/// The key is still framed by its length, for the reason `leaf_hash` frames
/// both: the digest is fixed-width and cannot slide, but a key that was not
/// framed could run into it.
pub fn leaf_salt(root_salt: &[u8; 32], marker: u64, section: Section, key: &[u8], value_digest: &[u8; 32]) -> [u8; 32] {
    sha(&[SALT_DOMAIN, root_salt, &marker.to_be_bytes(), &[section.tag()], &be_len(key), key, value_digest])
}

/// The digest `leaf_salt` binds a value by. One place, so a caller cannot
/// derive a salt over a different hash of the same bytes.
pub fn value_digest(value: &[u8]) -> [u8; 32] {
    sha(&[value])
}

/// A leaf's hash, over an injective preimage: every fixed-width component
/// (the RFC 6962 leaf tag, the domain, the salt, the section tag and `index`)
/// sits at a fixed offset, and each variable-length component is preceded by
/// its length. One byte string is one (section, position, key, value) — the
/// key/value boundary cannot slide, and no section can be spelled as the
/// prefix of another.
///
/// `index` is the leaf's position among its section's leaves, committed
/// inside the leaf itself. The section's COUNT is committed once, at the
/// section root (`section_hash`), rather than in every leaf: a leaf that
/// carried the count would be rehashed by every seat in its section, which
/// is the whole cost this tree exists to avoid. Between them they close the
/// promotion alias — the last leaf of a 3-leaf tree folds through the same
/// sibling sequence as leaf 1 of a 2-leaf tree — twice over, at the index
/// here and at the count above.
///
/// The index is also the ground non-membership proofs stand on (spec
/// §Standing): adjacency is a claim about positions, meaningful only if
/// positions are bound. It stays in the leaf rather than being left to the
/// fold because every section is append-only inside an epoch, so no existing
/// index moves between two full builds — see `Sections`.
fn leaf_hash(salt: &[u8; 32], section: Section, index: u64, key: &[u8], value: &[u8]) -> [u8; 32] {
    sha(&[
        &[LEAF_PREFIX],
        LEAF_DOMAIN,
        salt,
        &[section.tag()],
        &index.to_be_bytes(),
        &be_len(key),
        key,
        &be_len(value),
        value,
    ])
}

fn inner_hash(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    sha(&[&[INNER_PREFIX], left, right])
}

/// A section's root: its tag, its leaf COUNT, and the root of its leaves.
///
/// The count is bound here and nowhere else. That is what lets a leaf survive
/// its section growing — the whole of the incremental tree — while still
/// refusing a path replayed against a tree of another size, because the count
/// a verifier folds with is the one it must then hash into this preimage.
fn section_hash(section: Section, count: u64, leaves_root: &[u8; 32]) -> [u8; 32] {
    sha(&[&[SECTION_PREFIX], SECTION_DOMAIN, &[section.tag()], &count.to_be_bytes(), leaves_root])
}

fn empty_section() -> [u8; 32] {
    sha(&[EMPTY_DOMAIN])
}

/// Fold a level of nodes into the next one up, recording the sibling
/// consumed by whichever node is currently on the proof path (`track`, an
/// index into this level, or `None` when no path is being built). Which
/// side that sibling is on is not recorded: it is implied by the tracked
/// position's parity, which is exactly what `fold_path` re-derives on the
/// verifying side — a proof carries hashes, never structure.
///
/// Odd levels PROMOTE the last node rather than duplicating it. Duplicating
/// is Bitcoin's construction and makes two distinct trees share a root
/// (CVE-2012-2459); promotion has no such collision and costs nothing.
fn fold_level(level: &[[u8; 32]], track: Option<usize>) -> (Vec<[u8; 32]>, Option<usize>, Option<[u8; 32]>) {
    let mut up = Vec::with_capacity(level.len().div_ceil(2));
    let mut sibling = None;
    let mut next_track = None;
    for (i, pair) in level.chunks(2).enumerate() {
        match pair {
            [l, r] => {
                up.push(inner_hash(l, r));
                if let Some(t) = track {
                    if t == 2 * i {
                        sibling = Some(*r);
                        next_track = Some(i);
                    } else if t == 2 * i + 1 {
                        sibling = Some(*l);
                        next_track = Some(i);
                    }
                }
            }
            // Promoted: it rises a level with no sibling, so no entry.
            [only] => {
                up.push(*only);
                if track == Some(2 * i) {
                    next_track = Some(i);
                }
            }
            _ => unreachable!("chunks(2) yields 1 or 2 elements"),
        }
    }
    (up, next_track, sibling)
}

/// The root of `leaves`, plus the sibling hashes from `index` if asked for.
fn merkle(leaves: &[[u8; 32]], index: Option<usize>) -> ([u8; 32], Vec<[u8; 32]>) {
    if leaves.is_empty() {
        return (empty_section(), Vec::new());
    }
    let mut level = leaves.to_vec();
    let mut track = index;
    let mut path = Vec::new();
    while level.len() > 1 {
        let (up, next_track, sibling) = fold_level(&level, track);
        if let Some(s) = sibling {
            path.push(s);
        }
        level = up;
        track = next_track;
    }
    (level[0], path)
}

/// Fold one node up a promotion tree of `count` leaves from position
/// `index`, consuming exactly the siblings the tree's shape dictates.
/// `None` when the claimed shape and the supplied siblings disagree: an
/// out-of-range index, a missing sibling, or one left over.
///
/// This is the verifying half of `fold_level`, and it is where the RFC 6962
/// discipline extends from tags to structure: which side each sibling is on
/// and how many there are is DERIVED from `(index, count)`, never read from
/// the proof. A proof that could declare its own structure could relocate a
/// leaf, resize its tree, or move hashes across the boundary between the
/// two folds `verify` performs.
fn fold_path(leaf: [u8; 32], index: u64, count: u64, siblings: &[[u8; 32]]) -> Option<[u8; 32]> {
    if index >= count {
        return None;
    }
    let mut acc = leaf;
    let mut t = index;
    let mut m = count;
    let mut steps = siblings.iter();
    while m > 1 {
        if t.is_multiple_of(2) {
            if t + 1 < m {
                acc = inner_hash(&acc, steps.next()?);
            }
            // else: the last node of an odd level, promoted with no sibling.
        } else {
            acc = inner_hash(steps.next()?, &acc);
        }
        t /= 2;
        m = m.div_ceil(2);
    }
    if steps.next().is_some() {
        return None;
    }
    Some(acc)
}

/// The state root: `Replica::app_hash`, every block's claimed starting state,
/// and the value a pilot would anchor.
///
/// **The definition.** Pure, cache-free, and what every fixture, the proof
/// pair and the swarm driver compare against; [`RootCache::refresh`] is what
/// a validator actually runs, and the two are held equal after every
/// transition in the tree.
pub fn state_root(state: &State) -> Result<[u8; 32], RootError> {
    let built = sections(state)?;
    Ok(merkle(&section_roots(&built), None).0)
}
