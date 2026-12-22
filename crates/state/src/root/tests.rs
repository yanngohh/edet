//! Tests of the state root: its determinism, its sections, and the inclusion proofs read
//! off them.

use std::collections::BTreeSet;

use edet_kernel::constants as k;

use crate::state::State;
use crate::types::{Key, MemberStatus};

use super::cache::SectionTree;
use super::leaves::{id_key, replay_window, section_leaves, stake_keys, StakeRow};
use super::*;

fn founded(n: u8) -> State {
    let mut st = State::default();
    for i in 0..n {
        st.add_seed_member(vec![[i + 1; 32]], 2500.0).expect("founding seed member");
    }
    st
}

/// The leaf a proof claims, recomputed the way `verify` does.
fn claimed_leaf(p: &InclusionProof) -> [u8; 32] {
    leaf_hash(&p.leaf_salt, p.section, p.index, &p.key, &p.value)
}

#[test]
fn the_root_is_deterministic_and_moves_with_the_ledger() {
    let a = founded(4);
    let b = founded(4);
    assert_eq!(state_root(&a).unwrap(), state_root(&b).unwrap(), "same ledger, same root");

    let mut c = founded(4);
    c.members.get_mut(&0).unwrap().debt_out += 100;
    assert_ne!(state_root(&a).unwrap(), state_root(&c).unwrap(), "a changed record must move the root");
}

/// The three sections outside the record maps are what make this a
/// commitment to the STATE rather than to its interesting parts. Without
/// them a validator could move a credit limit, a reservation, a governed
/// parameter or the replay cache with the root unmoved.
#[test]
fn state_outside_the_record_sections_is_committed_too() {
    let base = founded(3);
    let root = state_root(&base).unwrap();
    let moved = |what: &str, st: &State| {
        assert_ne!(root, state_root(st).unwrap(), "{what} must move the root");
    };

    let mut params_changed = base.clone();
    params_changed.params.dust += 0.5;
    moved("params", &params_changed);

    let mut epoch_changed = base.clone();
    epoch_changed.epoch += 1;
    moved("epoch", &epoch_changed);

    let mut staked = base.clone();
    staked.edges.insert((0, 1), 500);
    moved("a stake edge", &staked);

    let mut reserved = staked.clone();
    reserved.reserved.insert((0, 1), 100);
    assert_ne!(state_root(&staked).unwrap(), state_root(&reserved).unwrap(), "a reservation must move the root");

    let mut committed = base.clone();
    committed.committed.insert(0, 250);
    moved("committed flow", &committed);

    let mut seed = base.clone();
    seed.seed_members.insert(0, 1);
    moved("a declared seed", &seed);

    let mut replay = base.clone();
    replay.applied_by_expiry.entry(base.epoch + 2).or_default().insert([7u8; 32]);
    moved("a replay id", &replay);

    let mut forfeit = base.clone();
    forfeit.forfeit_reserve.insert(0, 100);
    moved("the forfeit reserve", &forfeit);
}

/// The `Replay` section is defined over the WINDOW, so an absent bucket
/// and an empty one commit to the same leaf: the root commits to the
/// ledger rather than to a serialisation of it. A bucket outside the
/// window has no position to take, and is refused rather than dropped.
#[test]
fn the_replay_section_is_the_window_and_refuses_a_bucket_outside_it() {
    let base = founded(3);
    let mut empty_bucket = base.clone();
    empty_bucket.applied_by_expiry.insert(base.epoch + 2, BTreeSet::new());
    assert_eq!(
        state_root(&base).unwrap(),
        state_root(&empty_bucket).unwrap(),
        "an absent bucket and an empty one are one leaf"
    );

    let mut stray = base.clone();
    stray
        .applied_by_expiry
        .insert(base.epoch + k::MAX_TX_LIFETIME_EPOCHS + 1, BTreeSet::from([[1u8; 32]]));
    assert!(
        state_root(&stray).is_err(),
        "a bucket the section has no position for must be an error, never a silent drop"
    );
}

/// Two ledgers differing ONLY in `root_salt` must not share a root. The
/// salt is never a leaf value (an inclusion proof for it would hand over
/// the secret protecting every other leaf), so this is what shows it is
/// still committed to — transitively, through every leaf's salt.
#[test]
fn the_root_salt_is_committed_transitively() {
    let a = founded(3);
    let mut b = founded(3);
    b.root_salt = [42u8; 32];
    assert_ne!(state_root(&a).unwrap(), state_root(&b).unwrap());
}

#[test]
fn a_member_proof_verifies_against_the_root() {
    let st = founded(5);
    let root = state_root(&st).unwrap();
    for id in 0..5u64 {
        let proof = prove_member(&st, id).unwrap().expect("member is present");
        assert!(verify(&root, &proof), "member {id}'s proof must verify");
    }
    assert!(prove_member(&st, 99).unwrap().is_none(), "absent member has no inclusion proof");
}

/// A stake row is proved like any other record: one leaf per account,
/// carrying that creditor's out-edges and BOTH reservation layers — what
/// outstanding credit holds on each arc and what the seats do.
#[test]
fn a_stake_row_is_provable_and_carries_both_reservations() {
    let mut st = founded(3);
    st.edges.insert((0, 1), 500);
    st.edges.insert((0, 2), 300);
    st.reserved.insert((0, 2), 120);
    st.seat_reserved.insert((0, 1), 40);
    let root = state_root(&st).unwrap();
    let proof = prove(&st, Section::Stakes, &id_key(0)).unwrap().expect("account 0 has a row");
    assert!(verify(&root, &proof));
    let row: Vec<StakeRow> = crate::codec::decode(&proof.value).expect("the row decodes");
    assert_eq!(
        row,
        vec![(1, 500, 0, 0, 0, 40), (2, 300, 0, 120, 0, 0)],
        "debtor ascending, stake and both holds together"
    );

    let empty = prove(&st, Section::Stakes, &id_key(2))
        .unwrap()
        .expect("every account has a row");
    assert!(verify(&root, &empty));
    assert_eq!(crate::codec::decode::<Vec<StakeRow>>(&empty.value).unwrap(), Vec::new());
}

/// A seat outlives the stake it was taken on, so the `Stakes` section must
/// hold a leaf for a creditor the edge map no longer names — otherwise the
/// root commits to less than the ledger holds.
#[test]
fn a_seat_arc_keeps_its_stake_row_after_the_edge_decays_away() {
    let mut st = founded(3);
    st.seat_reserved.insert((7, 1), 2_000);
    assert!(stake_keys(&st).contains(&7), "the seat map names the row");
    let root = state_root(&st).unwrap();
    let proof = prove(&st, Section::Stakes, &id_key(7))
        .unwrap()
        .expect("the seat's creditor has a row");
    assert!(verify(&root, &proof));
    assert_eq!(
        crate::codec::decode::<Vec<StakeRow>>(&proof.value).unwrap(),
        vec![(1, 0, 0, 0, 0, 2_000)],
        "a stake of nothing, and the seat still held"
    );
}

/// Every section must be provable, including the one-leaf `Ledger`
/// section, the fixed-width `Replay` one and an empty section's
/// neighbours — odd counts at several levels are where a Merkle path
/// implementation usually goes wrong.
#[test]
fn every_section_is_provable_at_awkward_sizes() {
    for n in [1u8, 2, 3, 5, 9, 17, 32, 33] {
        let st = founded(n);
        let root = state_root(&st).unwrap();
        for id in 0..n as u64 {
            let proof = prove_member(&st, id).unwrap().expect("present");
            assert!(verify(&root, &proof), "n={n}, member {id}");
            let row = prove(&st, Section::Stakes, &id_key(id)).unwrap().expect("present");
            assert!(verify(&root, &row), "n={n}, stake row {id}");
        }
        for e in replay_window(st.epoch) {
            let bucket = prove(&st, Section::Replay, &id_key(e))
                .unwrap()
                .expect("the window is always full");
            assert!(verify(&root, &bucket), "n={n}, replay bucket {e}");
        }
        let ledger = prove(&st, Section::Ledger, &[])
            .unwrap()
            .expect("the ledger leaf is always present");
        assert!(verify(&root, &ledger), "n={n}, ledger leaf");
    }
}

#[test]
fn a_tampered_proof_does_not_verify() {
    let st = founded(6);
    let root = state_root(&st).unwrap();
    let good = prove_member(&st, 2).unwrap().expect("present");

    let mut wrong_value = good.clone();
    wrong_value.value.push(0);
    assert!(!verify(&root, &wrong_value), "a changed record must not verify");

    let mut wrong_salt = good.clone();
    wrong_salt.leaf_salt = [0u8; 32];
    assert!(!verify(&root, &wrong_salt), "a made-up salt must not verify");

    let mut wrong_key = good.clone();
    wrong_key.key = id_key(3).to_vec();
    assert!(!verify(&root, &wrong_key), "the same record under another key must not verify");

    let mut short_path = good.clone();
    short_path.path.pop();
    assert!(!verify(&root, &short_path), "a dropped sibling must not verify");

    let mut long_path = good.clone();
    long_path.path.push([9u8; 32]);
    assert!(!verify(&root, &long_path), "an appended sibling must not verify");

    let mut wrong_section = good.clone();
    wrong_section.section = Section::Contracts;
    assert!(!verify(&root, &wrong_section), "a leaf reassigned to another section must not verify");

    assert!(!verify(&[0u8; 32], &good), "a valid proof against the wrong root must not verify");
}

/// The leaf preimage is injective: length framing means the committed
/// byte string `key ‖ value` has exactly ONE split that hashes to the
/// committed leaf, even for a verifier handed the honest salt. An
/// unframed preimage lets every split verify, which forges records that
/// were never on the ledger and breaks the key ordering non-membership
/// proofs rest on.
#[test]
fn the_key_value_boundary_inside_a_leaf_cannot_slide() {
    let st = founded(4);
    let root = state_root(&st).unwrap();

    let good = prove_member(&st, 2).unwrap().expect("present");
    assert!(verify(&root, &good), "fixture: the honest split must verify");
    let joined: Vec<u8> = [good.key.clone(), good.value.clone()].concat();
    for cut in 0..=joined.len() {
        if cut == good.key.len() {
            continue;
        }
        let mut slid = good.clone();
        slid.key = joined[..cut].to_vec();
        slid.value = joined[cut..].to_vec();
        assert!(!verify(&root, &slid), "the boundary slid to {cut} must not verify");
    }

    // The ledger leaf is the extreme case: its committed key is EMPTY,
    // so an unframed preimage would let it verify under any key that
    // prefixes its value.
    let ledger = prove(&st, Section::Ledger, &[]).unwrap().expect("present");
    let mut forged = ledger.clone();
    forged.key = ledger.value[..16].to_vec();
    forged.value = ledger.value[16..].to_vec();
    assert!(!verify(&root, &forged), "the ledger leaf must not verify under a key carved from its value");
}

/// A leaf commits to its position, so a path cannot be replayed at
/// another index. The load-bearing case is the promotion alias: the last
/// leaf of a 3-leaf tree folds through the identical sibling sequence as
/// leaf 1 of a 2-leaf tree, so only what the hashes commit to tells the
/// two claims apart.
#[test]
fn a_proof_verifies_only_at_its_committed_position_and_tree_size() {
    let st = founded(3);
    let root = state_root(&st).unwrap();
    let good = prove_member(&st, 2).unwrap().expect("present");
    assert_eq!((good.index, good.leaf_count, good.path.len()), (2, 3, 1), "fixture: the promoted leaf");
    assert!(verify(&root, &good));

    let mut alias = good.clone();
    alias.index = 1;
    alias.leaf_count = 2;
    assert!(!verify(&root, &alias), "the promotion alias — same siblings, smaller claimed tree — must not verify");

    let mut wrong_index = good.clone();
    wrong_index.index = 0;
    assert!(!verify(&root, &wrong_index), "another index must not verify");

    let mut wrong_count = good.clone();
    wrong_count.leaf_count = 4;
    assert!(!verify(&root, &wrong_count), "another tree size must not verify");

    let mut out_of_range = good.clone();
    out_of_range.index = 3;
    assert!(!verify(&root, &out_of_range), "an index outside the tree must not verify");
}

/// **The section's leaf count is bound at the section root, and it has to
/// be.** Which side each sibling sits on is a function of the INDEX
/// alone, and the presence pattern for index 0 is identical at three
/// leaves and at four — so a proof for leaf 0 of a 3-leaf section folds,
/// byte for byte, to the leaves root of a 4-leaf claim. The leaf hash
/// cannot separate them: it no longer carries the count, which is exactly
/// what lets a leaf survive its section growing. The section root
/// separates them.
///
/// Mutation that bites: drop `count` from `section_hash`. The resized
/// claim below then verifies, and a section's shape becomes something a
/// proof declares rather than something the root signed.
///
/// The promotion alias fails twice over — at the leaf's index and at the
/// section's count — which is the second assertion.
#[test]
fn a_leaf_count_is_bound_at_the_section_root() {
    let st = founded(3);
    let root = state_root(&st).unwrap();

    let good = prove_member(&st, 0).unwrap().expect("present");
    assert_eq!((good.index, good.leaf_count, good.path.len()), (0, 3, 2), "fixture: index 0 of three leaves");
    assert!(verify(&root, &good));

    let mut resized = good.clone();
    resized.leaf_count = 4;
    assert_eq!(
        fold_path(claimed_leaf(&good), good.index, good.leaf_count, &good.path),
        fold_path(claimed_leaf(&resized), resized.index, resized.leaf_count, &resized.path),
        "fixture: the two claims fold to the SAME leaves root, so only the section's count can separate them"
    );
    assert!(!verify(&root, &resized), "a section resized under an unchanged leaf must not verify");

    let promoted = prove_member(&st, 2).unwrap().expect("present");
    let mut alias = promoted.clone();
    alias.index = 1;
    alias.leaf_count = 2;
    assert_ne!(claimed_leaf(&alias), claimed_leaf(&promoted), "the index is committed in the leaf");
    assert!(!verify(&root, &alias), "and the promotion alias fails at the count as well");
}

/// The property the salt exists for: sibling hashes on a path must not be
/// brute-forceable from the record space. An attacker who knows the shape
/// of a `Member` and tries every plausible one cannot match a sibling
/// without `root_salt`, which is exactly what salting buys — so a proof
/// discloses its own leaf and nobody else's.
#[test]
fn a_sibling_hash_cannot_be_reconstructed_without_the_chain_salt() {
    let st = founded(4);
    let victim = st.members.get(&1).expect("member 1").clone();
    let victim_key = id_key(1).to_vec();
    let victim_bytes = encode("member", &victim).unwrap();

    // The attacker holds a proof for member 0, so they hold member 1's
    // leaf hash as a sibling, and they have guessed member 1's record
    // exactly. Without the chain salt they still cannot confirm it.
    let proof = prove_member(&st, 0).unwrap().expect("present");
    let real_leaf = leaf_hash(
        &leaf_salt(&st.root_salt, salt_marker(&st), Section::Members, &victim_key, &value_digest(&victim_bytes)),
        Section::Members,
        1,
        &victim_key,
        &victim_bytes,
    );
    assert!(proof.path.contains(&real_leaf), "fixture must actually put the victim's leaf on the path as a sibling");

    let guessed_salt =
        leaf_salt(&[0u8; 32], salt_marker(&st), Section::Members, &victim_key, &value_digest(&victim_bytes));
    let guessed = leaf_hash(&guessed_salt, Section::Members, 1, &victim_key, &victim_bytes);
    assert_ne!(guessed, real_leaf, "a correct guess of the record must not reproduce the sibling hash");
}

/// A disclosed salt unblinds one epoch's value of one record, nothing
/// more. The salt binds the VALUE, so the attacker below — who holds
/// member 1's key, old value and old salt from a proof member 1 once
/// handed them, has guessed the NEW value exactly, and holds a fresh
/// proof of member 0's carrying the new leaf as a sibling — still cannot
/// confirm the guess: the new value's salt derives from the new value,
/// which only `root_salt` holders can compute.
#[test]
fn a_disclosed_salt_does_not_unblind_the_same_keys_later_value() {
    let before = founded(4);
    let disclosed = prove_member(&before, 1).unwrap().expect("present");

    let mut after = before.clone();
    after.members.get_mut(&1).unwrap().debt_out += 13_750;
    let root_after = state_root(&after).unwrap();
    let neighbour = prove_member(&after, 0).unwrap().expect("present");
    assert!(verify(&root_after, &neighbour));

    let guessed_value = encode("member", &after.members.get(&1).unwrap()).unwrap();
    let confirmed = leaf_hash(&disclosed.leaf_salt, Section::Members, 1, &disclosed.key, &guessed_value);
    assert!(!neighbour.path.contains(&confirmed), "the old salt must not confirm a guess of the leaf's later value");

    // Fixture control: the guess IS right — with the real salt the
    // leaf sits on the neighbour's path exactly where the attacker
    // looked.
    let real_salt = leaf_salt(
        &after.root_salt,
        salt_marker(&after),
        Section::Members,
        &disclosed.key,
        &value_digest(&guessed_value),
    );
    let real_leaf = leaf_hash(&real_salt, Section::Members, 1, &disclosed.key, &guessed_value);
    assert!(
        neighbour.path.contains(&real_leaf),
        "fixture: the victim's new leaf must be a sibling on the neighbour's path"
    );
}

/// **The salt binds the value through its digest**, which binds the same
/// thing under collision resistance: two values deriving one salt is a
/// SHA-256 collision. What it buys is that a large value is hashed once
/// here instead of in full, twice.
///
/// Mutation that bites: derive the salt from the key alone. Whoever once
/// saw a proof for a leaf then holds that leaf's permanent salt, and can
/// brute-force its value inside every later proof carrying it as a
/// sibling — record values live in small spaces.
#[test]
fn the_salt_binds_the_value_through_its_digest() {
    let salt = |value: &[u8]| leaf_salt(&[7u8; 32], 1_000, Section::Members, b"k", &value_digest(value));
    let base = vec![1u8, 2, 3, 4];
    let mut moved = base.clone();
    moved[2] ^= 1;
    assert_ne!(salt(&base), salt(&moved), "one byte of the value moves the salt");
    assert_eq!(salt(&base), salt(&base.clone()), "and the same value derives the same salt");
    // And the digest is the binding, not a second input beside the value:
    // a caller cannot reach a salt without one.
    assert_eq!(salt(&base), leaf_salt(&[7u8; 32], 1_000, Section::Members, b"k", &value_digest(&base)));
}

/// **The root is the same on one thread and on the pool.** A leaf commits
/// its own index and the tree folds the leaves in position, so the
/// collect's ORDER is part of the format: a machine with a different core
/// count computing a different root is a consensus fault.
///
/// Mutation that bites: `par_bridge()` in place of `par_iter()`, which is
/// an UNINDEXED parallel iterator and yields in completion order. The two
/// roots differ, and so would two honest validators' with different core
/// counts. A merely reordered but still deterministic collect does not
/// bite this probe and does not need to: it would be a format change, and
/// `proof-fixture-check` fails on one.
#[test]
fn the_root_is_the_same_serially_and_in_parallel() {
    let mut st = State::default();
    for i in 0..64u8 {
        st.add_seed_member(vec![[i + 1; 32]], 100.0 + i as f64).expect("member");
    }
    let parallel = state_root(&st).expect("root");
    let serial = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .expect("a one-thread pool")
        .install(|| state_root(&st))
        .expect("root");
    assert_eq!(parallel, serial);
}

/// **What makes the tree incremental.** The salt binds the epoch, so a
/// record nobody touched keeps its leaf hash for the whole epoch, and a
/// block rehashes the rows it wrote and their paths rather than the
/// ledger. The block marker still moves — `last_begin_secs` sits in the
/// scalar leaf and the root moves with it — but no record leaf does.
///
/// Mutation that bites: bind `last_begin_secs` in `salt_marker`. Every
/// leaf's salt then changes on every block that did work, the sibling
/// below moves, and the cache has nothing left to keep.
#[test]
fn an_unchanged_record_keeps_its_leaf_hash_within_an_epoch() {
    let early = founded(4);
    let before = prove_member(&early, 0).unwrap().expect("present");

    let mut later = early.clone();
    later.last_begin_secs += 3_600;
    assert_eq!(salt_marker(&later), salt_marker(&early), "fixture: the block moved, the epoch did not");
    let after = prove_member(&later, 0).unwrap().expect("present");

    assert_eq!(after.path, before.path, "an untouched record must keep its leaf hash inside its epoch");
    assert_ne!(
        state_root(&later).unwrap(),
        state_root(&early).unwrap(),
        "fixture: the block marker still moves the root, through the scalar leaf"
    );
}

/// The disclosure the epoch marker bounds: across an epoch boundary every
/// salt changes, so someone holding a proof from one epoch learns nothing
/// from a later epoch's siblings — not the neighbouring value, and not
/// even "it is still the same".
#[test]
fn an_unchanged_record_is_not_recognisable_across_epochs() {
    let early = founded(4);
    let disclosed = prove_member(&early, 1).unwrap().expect("present");

    let mut later = early.clone();
    later.epoch += 1;
    let root_later = state_root(&later).unwrap();
    let neighbour = prove_member(&later, 0).unwrap().expect("present");
    assert!(verify(&root_later, &neighbour));

    let stale = leaf_hash(&disclosed.leaf_salt, Section::Members, 1, &disclosed.key, &disclosed.value);
    assert!(
        !neighbour.path.contains(&stale),
        "an unchanged record must not present the same leaf hash in a later epoch"
    );
}

/// The split between the record path and the section path is part of
/// the tree's committed structure, not the proof's to declare: each
/// fold consumes exactly the siblings its shape dictates, so a hash
/// moved across the declared boundary — in either direction, or all of
/// them at once — must fail.
#[test]
fn a_sibling_cannot_cross_the_section_boundary() {
    let st = founded(5);
    let root = state_root(&st).unwrap();
    let good = prove_member(&st, 0).unwrap().expect("present");
    assert!(verify(&root, &good));
    assert!(!good.path.is_empty() && !good.section_path.is_empty(), "fixture: both halves populated");

    let mut shifted = good.clone();
    let s = shifted.section_path.remove(0);
    shifted.path.push(s);
    assert!(!verify(&root, &shifted), "a top-tree sibling relabelled into the record path must not verify");

    let mut lifted = good.clone();
    let s = lifted.path.pop().expect("populated");
    lifted.section_path.insert(0, s);
    assert!(!verify(&root, &lifted), "a record-path sibling relabelled into the top tree must not verify");

    let mut flattened = good.clone();
    let rest = std::mem::take(&mut flattened.section_path);
    flattened.path.extend(rest);
    assert!(!verify(&root, &flattened), "a proof with no declared section boundary at all must not verify");
}

/// Promotion, not duplication, for odd levels (CVE-2012-2459): two
/// different leaf lists must never produce the same section root.
#[test]
fn an_odd_level_promotes_rather_than_duplicating() {
    let a = [[1u8; 32], [2u8; 32], [3u8; 32]];
    let duplicated = [[1u8; 32], [2u8; 32], [3u8; 32], [3u8; 32]];
    assert_ne!(
        merkle(&a, None).0,
        merkle(&duplicated, None).0,
        "duplicating the last leaf must not reproduce the odd-length root"
    );
}

#[test]
fn an_empty_section_has_a_domain_separated_root() {
    assert_eq!(merkle(&[], None).0, empty_section());
    assert_ne!(empty_section(), [0u8; 32], "an empty section must not hash to a value a real node could take");
}

// ------------------------------------------------ the incremental root ----

/// A scene driver for the cache probes: a small community, an id
/// counter, and the pair check after every step.
struct Scene {
    st: State,
    cache: RootCache,
    next_id: u64,
}

impl Scene {
    /// `k` founding seed members and `m` ordinary accounts, member `i`
    /// holding key `[i + 1; 32]`.
    fn new(k: u8, m: u8) -> Scene {
        let mut st = State::default();
        for i in 0..k {
            st.add_seed_member(vec![[i + 1; 32]], 2500.0).expect("founding seed member");
        }
        for i in k..k + m {
            st.new_account(vec![[i + 1; 32]]);
        }
        Scene { st, cache: RootCache::default(), next_id: 0 }
    }

    fn id(&mut self) -> [u8; 32] {
        self.next_id += 1;
        let mut id = [0u8; 32];
        id[..8].copy_from_slice(&self.next_id.to_be_bytes());
        id
    }

    fn apply(&mut self, tx: crate::tx::Tx, signers: &[Key]) -> crate::errors::Res<()> {
        let id = self.id();
        let (not_after, now) = (self.st.epoch + 5, self.st.last_begin_secs);
        crate::apply(&mut self.st, tx, id, not_after, signers, now)
    }

    fn ok(&mut self, tx: crate::tx::Tx, signers: &[Key]) {
        self.apply(tx, signers).expect("the transition should have been accepted");
    }

    /// To `epoch`, a block a day, as a chain that runs: a block more than
    /// a day after a caught-up one is an outage (`State::pauses`).
    fn goto(&mut self, epoch: u64) {
        if self.st.last_begin_secs == 0 {
            self.st.begin_block(self.st.epoch_start(epoch));
        }
        while self.st.epoch < epoch {
            let next = self.st.epoch + 1;
            self.st.begin_block(self.st.epoch_start(next));
        }
    }

    /// The definition and the cache, held equal. Returns the root so a
    /// caller can compare two steps.
    fn agree(&mut self, when: &str) -> [u8; 32] {
        let definition = state_root(&self.st);
        let cached = self.cache.refresh(&mut self.st);
        assert_eq!(definition, cached, "the cached root left the definition {when}");
        definition.expect("the scene stays inside the replay window")
    }
}

fn key(i: u8) -> Key {
    [i + 1; 32]
}

/// **The cache is the definition, over a scene that touches every
/// journal.** Seating, settlement, a covered acceptance, a partial
/// discharge, an epoch crank, the retirement sweep, and a round trip
/// through `codec` into a cold cache.
///
/// This is the scripted half. The driven half is `Driver::check`, which
/// holds the same pair after every transition in the tree — which is
/// where a mutation actually gets caught: remove the `touch` beside
/// `flow::stake` and the two diverge on the first settlement.
#[test]
fn the_cached_root_is_the_definition() {
    use crate::tx::Tx;
    use crate::types::Party;

    let mut s = Scene::new(2, 1);
    s.agree("on a cold cache");

    // A seat: a key nobody has seen becomes a row, appending to `Members`
    // and to `Stakes`.
    let newcomer = key(9);
    s.ok(
        Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Key(newcomer),
            amount: 40.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        &[key(0), newcomer],
    );
    s.agree("after a seat");

    // Repaid in full: a stake edge, so the row now has standing.
    s.ok(
        Tx::Sale {
            seller: Party::Key(newcomer),
            buyer: Party::Member(0),
            amount: 40.0,
            maturity_epochs: 0,
            arb: None,
            offline: None,
        },
        &[key(0), newcomer],
    );
    s.agree("after a repayment");

    // A covered acceptance against that standing — this is what writes
    // `reserved`, and so the creditor's `Stakes` row.
    let debtor = s.st.member_of_key(&newcomer).expect("the seat took");
    let covered = s.st.next_contract;
    s.ok(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(debtor),
            amount: 20.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        &[key(1), newcomer],
    );
    assert!(s.st.contracts[&covered].covered, "fixture: the acceptance must actually reserve flow");
    s.agree("after a covered acceptance");

    // A partial discharge releases the hold where it was taken.
    s.ok(Tx::repayment(debtor, 1, 5.0), &[key(1), newcomer]);
    s.agree("after a partial discharge");

    // The boundary: every salt changes, every stake decays, and the whole
    // tree is rebuilt.
    let builds = s.cache.full_builds();
    s.goto(1);
    s.agree("after an epoch crank");
    assert_eq!(s.cache.full_builds(), builds + 1, "an epoch boundary is exactly one full build");

    // The retirement sweep, which is the one place rows are REMOVED. What
    // is left of the row is read off it, whatever the boundary did.
    let left = State::from_minor(s.st.contracts[&covered].outstanding);
    s.ok(Tx::repayment(debtor, 1, left), &[key(1), newcomer]);
    s.agree("after closing the row");
    s.goto(2 + k::CLOSED_RETENTION_EPOCHS);
    assert!(!s.st.contracts.contains_key(&covered), "fixture: the sweep must actually retire the row");
    s.agree("after the retirement sweep");

    // A state off the wire meets a cold cache, and the two still agree.
    let bytes = crate::codec::encode(&s.st).expect("encode");
    let mut restored: State = crate::codec::decode(&bytes).expect("decode");
    let mut cold = RootCache::default();
    assert_eq!(state_root(&restored).unwrap(), cold.refresh(&mut restored).unwrap(), "on a state off the wire");
    assert_eq!(state_root(&restored).unwrap(), state_root(&s.st).unwrap(), "and it is the same ledger");
}

/// **An ordinary block hashes what it touched.** One acceptance and one
/// repayment in a community of a thousand rehash a handful of leaves —
/// `Validators` and the scalar leaf are rebuilt and counted on every
/// refresh, and the rest is what the block wrote. The epoch crank beside
/// it rehashes the ledger.
///
/// Mutation that bites: a `values_mut()` on a per-block path, or a
/// `DerefMut` where a point operation belongs. The count goes from a
/// constant to the row count.
#[test]
fn an_ordinary_block_hashes_what_it_touched() {
    use crate::tx::Tx;
    use crate::types::Party;

    let mut s = Scene::new(2, 0);
    for i in 2..1_000u64 {
        let mut k = [0u8; 32];
        k[..8].copy_from_slice(&(i + 1).to_be_bytes());
        s.st.new_account(vec![k]);
    }
    s.agree("on a cold cache");
    assert!(s.st.members.len() >= 1_000, "fixture: a community worth measuring");

    let before = s.cache.leaves_hashed();
    s.ok(
        Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Member(2),
            amount: 40.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        &[key(0), s.st.members[&2].keys[0]],
    );
    s.agree("after an acceptance");
    s.ok(Tx::repayment(2, 0, 40.0), &[key(0), s.st.members[&2].keys[0]]);
    s.agree("after a repayment");
    let block = s.cache.leaves_hashed() - before;
    assert!(block <= 16, "two transitions in a community of 1,000 rehashed {block} leaves");

    let before = s.cache.leaves_hashed();
    s.goto(1);
    s.agree("after an epoch crank");
    let boundary = s.cache.leaves_hashed() - before;
    assert!(
        boundary >= s.st.members.len() as u64,
        "the boundary rebuilds the ledger: {boundary} leaves against {} rows",
        s.st.members.len()
    );
}

/// **No section moves inside an epoch.** Every removal a transition can
/// make is at the boundary, and every insert is at the end, so a patch
/// never finds the section reshaped under it. The counter is how that is
/// WATCHED rather than asserted: a rebuild is still correct, so nothing
/// else would notice.
///
/// Mutation that bites: a `contracts.remove` outside the sweep.
#[test]
fn no_section_moves_inside_an_epoch() {
    use crate::tx::Tx;
    use crate::types::Party;

    let mut s = Scene::new(3, 2);
    s.agree("on a cold cache");
    s.goto(1);
    s.agree("at the boundary the scene starts from");

    // A seat, a repayment, a covered acceptance, a partial discharge, a
    // governance proposal, a seed reduction and a replay id, all inside
    // one epoch.
    let newcomer = key(9);
    let seat = s.st.next_contract;
    s.ok(
        Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Key(newcomer),
            amount: 60.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        &[key(0), newcomer],
    );
    s.agree("after a seat");
    s.ok(
        Tx::Sale {
            seller: Party::Key(newcomer),
            buyer: Party::Member(0),
            amount: 60.0,
            maturity_epochs: 0,
            arb: None,
            offline: None,
        },
        &[key(0), newcomer],
    );
    s.agree("after a repayment");

    let debtor = s.st.member_of_key(&newcomer).expect("the seat took");
    s.ok(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(debtor),
            amount: 20.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        &[key(1), newcomer],
    );
    s.agree("after a covered acceptance");
    s.ok(Tx::repayment(debtor, 1, 7.0), &[key(1), newcomer]);
    s.agree("after a partial discharge");
    s.ok(Tx::DeclareSeed { member: 2, seed: 1_000.0 }, &[key(2)]);
    s.agree("after a seed reduction");
    // A refused transition still spends its id, which is a `Replay` write.
    let _ = s.apply(Tx::Extend { contract: 999, new_maturity_epoch: 100 }, &[key(0)]);
    s.agree("after a refusal");

    assert_eq!(s.cache.structural_rebuilds(), 0, "no section may be reshaped between two epoch boundaries");
    assert_eq!(s.cache.full_builds(), 2, "the cold warm-up and the one boundary, and nothing else");

    // Fixture control: the counter is not stuck at zero. A row removed
    // mid-epoch — which is what the mutation above amounts to — is
    // exactly what it is watching for, and the root stays right because
    // the answer to a reshaped section is a rebuild.
    s.st.contracts.remove(&seat);
    s.agree("after a removal no transition can make");
    assert_eq!(s.cache.structural_rebuilds(), 1, "a row removed inside an epoch reshapes its section");
}

/// A proof off the cache is the definition's proof, at every leaf of
/// every section and at the sizes where a promotion tree goes wrong.
#[test]
fn a_proof_from_the_cache_is_the_definitions_proof() {
    for n in [1u8, 2, 3, 5, 9, 17, 32, 33] {
        let mut st = founded(n);
        st.edges.insert((0, 1.min(n as usize - 1)), 500);
        let mut cache = RootCache::default();
        let root = cache.refresh(&mut st).expect("root");
        assert_eq!(root, state_root(&st).unwrap(), "n={n}");
        for section in Section::ALL {
            let keys: Vec<Vec<u8>> = match section {
                Section::Replay => replay_window(st.epoch).map(|e| id_key(e).to_vec()).collect(),
                Section::Ledger => vec![Vec::new()],
                _ => (0..n as u64).map(|id| id_key(id).to_vec()).collect(),
            };
            for key in keys {
                let mine = cache.prove(&st, section, &key).expect("prove");
                let theirs = prove(&st, section, &key).expect("prove");
                assert_eq!(mine, theirs, "n={n}, {section:?}, key {key:?}");
                if let Some(p) = mine {
                    assert!(verify(&root, &p), "n={n}, {section:?}");
                }
            }
        }
    }
}

/// **A read computes no root.** `Replica::state_hash` answers from the
/// cached value, so an unauthenticated `/head` cannot buy a full build —
/// which is what it did when the root was recomputed per request, bounded
/// only by the per-IP read limiter.
#[test]
fn a_head_read_computes_no_root() {
    let mut st = founded(8);
    let mut cache = RootCache::default();
    let root = cache.refresh(&mut st).expect("root");
    let (builds, hashed) = (cache.full_builds(), cache.leaves_hashed());
    for _ in 0..100 {
        assert_eq!(cache.refresh(&mut st).expect("root"), root, "a state nothing wrote keeps its root");
    }
    assert_eq!(cache.full_builds(), builds, "a hundred reads must not rebuild the tree");
    assert!(
        cache.leaves_hashed() - hashed <= 100 * (st.validators.len() as u64 + 1),
        "a read costs the scalar leaf and the validator set, and nothing else"
    );
}

/// The incremental fold must arrive at the same LEVELS a rebuild does,
/// not merely the same root — a proof is read off those levels, so a
/// level that folded to the right value by the wrong shape would serve
/// paths nobody could verify.
#[test]
fn a_patched_tree_has_the_shape_a_rebuilt_one_has() {
    for n in 1..40u64 {
        let mut st = State::default();
        let mut cache = RootCache::default();
        for i in 0..n {
            let mut k = [0u8; 32];
            k[..8].copy_from_slice(&(i + 1).to_be_bytes());
            st.new_account(vec![k]);
            cache.refresh(&mut st).expect("root");
        }
        let patched = &cache.sections[Section::Members.position()];
        let rebuilt = SectionTree::built(Section::Members, section_leaves(&st, Section::Members).unwrap());
        assert_eq!(patched.levels, rebuilt.levels, "n={n}: the patched levels must be the rebuilt ones");
        assert_eq!(patched.root, rebuilt.root, "n={n}");
    }
}

/// A journal that over-reports costs a leaf hash and never a wrong root:
/// a key touched but not written recomputes to the value it already had.
#[test]
fn an_over_marked_key_costs_a_leaf_and_changes_nothing() {
    let mut st = founded(4);
    let mut cache = RootCache::default();
    let root = cache.refresh(&mut st).expect("root");
    st.members.touch(&2);
    st.members.touch(&99);
    st.edges.touch(&(1, 2));
    assert_eq!(cache.refresh(&mut st).expect("root"), root, "touching a key writes nothing");
    assert_eq!(cache.structural_rebuilds(), 0, "a key that was never there is not a removal");
}

/// A proof is a wire object: it travels from the member who produced it
/// to whoever checks it.
#[test]
fn a_proof_round_trips_through_serde() {
    let mut st = founded(3);
    st.members.get_mut(&0).unwrap().status = MemberStatus::Suspended;
    let root = state_root(&st).unwrap();
    let proof = prove_member(&st, 0).unwrap().expect("present");
    let bytes = crate::codec::encode(&proof).expect("serialize");
    let back: InclusionProof = crate::codec::decode(&bytes).expect("deserialize");
    assert_eq!(back, proof);
    assert!(verify(&root, &back));
}
