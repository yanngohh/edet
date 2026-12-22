//! **`ChunkMap` is `BTreeMap`, as far as anyone can ask.**
//!
//! Each property drives a sequence of operations into a `ChunkMap` and into a
//! `BTreeMap` side by side and holds every answer equal: what an operation
//! returns, the entries in order both ways, the length, the ends, a range at
//! any bounds (or the same panic, but over an empty map, which answers nothing
//! where a `BTreeMap` that once held entries panics), the bytes either
//! serializes to. A copy
//! taken anywhere along the way is held to the entries it had when it was
//! taken, whatever is written after: the sharing is invisible.
//!
//! The chunk size is 4, so a chunk splits past 8 entries and merges below 2,
//! and a sequence of a few dozen writes crosses both many times; a second
//! property at 32 fills many chunks in batches that cut them, and long runs at
//! 2 and the default size cross them with more entries.
//!
//! Mutations that bite: drop the first-key update in `insert` or `take_at`
//! (lookups miss and the invariants fail), compare `<` for `<=` in `locate`
//! (the chunk after a first key is searched), skip the copy in `unique` by
//! writing through a clone's chunk (a snapshot moves), swap the arms of `seek`
//! (ranges at a held key differ), or answer a range's `last` from its front.

use std::collections::BTreeMap;
use std::ops::Bound;
use std::panic::{catch_unwind, AssertUnwindSafe};

use edet_chunked::ChunkMap;
use proptest::prelude::*;
use proptest::test_runner::RngSeed;

type Small = ChunkMap<u16, u32, 4>;

#[derive(Debug, Clone)]
enum Op {
    Insert(u16, u32),
    Remove(u16),
    GetMut(u16, u32),
    OrInsert(u16, u32),
    AndModify(u16),
    EntryRemove(u16),
    PopFirst,
    PopLast,
    /// Keeps the keys not divisible by the number.
    Retain(u16),
    /// Adds one to the values at keys divisible by the number.
    UpdateWhere(u16),
    /// Adds one to every value.
    ValuesMut,
    /// Takes a copy, to hold to what it holds now.
    Snapshot,
    Clear,
    Extend(Vec<(u16, u32)>),
    Range(Bound<u16>, Bound<u16>),
}

fn bound(keys: u16) -> impl Strategy<Value = Bound<u16>> {
    prop_oneof![Just(Bound::Unbounded), (0..keys).prop_map(Bound::Included), (0..keys).prop_map(Bound::Excluded),]
}

/// An operation on keys below `keys`, an `Extend` carrying up to `batch`.
fn op(keys: u16, batch: usize) -> impl Strategy<Value = Op> {
    let key = 0..keys;
    prop_oneof![
        8 => (key.clone(), any::<u32>()).prop_map(|(k, v)| Op::Insert(k, v)),
        5 => key.clone().prop_map(Op::Remove),
        2 => (key.clone(), any::<u32>()).prop_map(|(k, v)| Op::GetMut(k, v)),
        2 => (key.clone(), any::<u32>()).prop_map(|(k, v)| Op::OrInsert(k, v)),
        2 => key.clone().prop_map(Op::AndModify),
        2 => key.clone().prop_map(Op::EntryRemove),
        1 => Just(Op::PopFirst),
        1 => Just(Op::PopLast),
        1 => (2u16..6).prop_map(Op::Retain),
        1 => (2u16..9).prop_map(Op::UpdateWhere),
        1 => Just(Op::ValuesMut),
        2 => Just(Op::Snapshot),
        1 => Just(Op::Clear),
        1 => prop::collection::vec((key.clone(), any::<u32>()), 0..batch).prop_map(Op::Extend),
        3 => (bound(keys), bound(keys)).prop_map(|(lo, hi)| Op::Range(lo, hi)),
    ]
}

/// Every answer the two maps give about their whole content, held equal.
fn same<const B: usize>(map: &ChunkMap<u16, u32, B>, model: &BTreeMap<u16, u32>) -> Result<(), TestCaseError> {
    map.check_invariants().map_err(TestCaseError::fail)?;
    prop_assert_eq!(map.len(), model.len());
    prop_assert_eq!(map.is_empty(), model.is_empty());
    prop_assert!(map.iter().eq(model.iter()), "forward");
    prop_assert!(map.iter().rev().eq(model.iter().rev()), "backward");
    prop_assert!(map.keys().eq(model.keys()));
    prop_assert!(map.values().eq(model.values()));
    prop_assert_eq!(map.first_key_value(), model.first_key_value());
    prop_assert_eq!(map.last_key_value(), model.last_key_value());
    prop_assert_eq!(map.iter().last(), model.iter().last());
    prop_assert_eq!(map.iter().min(), model.iter().min());
    prop_assert_eq!(map.iter().max(), model.iter().max());
    prop_assert_eq!(map.keys().last(), model.keys().last());
    prop_assert_eq!(map.keys().min(), model.keys().min());
    prop_assert_eq!(map.keys().max(), model.keys().max());
    prop_assert_eq!(map.values().last(), model.values().last());
    prop_assert_eq!(map.clone().values_mut().last().copied(), model.clone().values_mut().last().copied());
    let last_mut = |(k, v): (&u16, &mut u32)| (*k, *v);
    prop_assert_eq!(map.clone().iter_mut().last().map(last_mut), model.clone().iter_mut().last().map(last_mut));
    let past = model.last_key_value().map_or(0, |(k, _)| *k).saturating_add(2);
    for k in 0..past {
        prop_assert_eq!(map.get(&k), model.get(&k), "get {}", k);
    }
    Ok(())
}

/// An entry, owned.
fn own((k, v): (&u16, &u32)) -> (u16, u32) {
    (*k, *v)
}

/// A range at the given bounds: the same entries both ways and the same
/// last, least and greatest, or a panic on both sides.
fn same_range<const B: usize>(
    map: &ChunkMap<u16, u32, B>,
    model: &BTreeMap<u16, u32>,
    lo: Bound<u16>,
    hi: Bound<u16>,
) -> Result<(), TestCaseError> {
    let ours = catch_unwind(AssertUnwindSafe(|| {
        let r = || map.range((lo, hi)).map(|(k, v)| (*k, *v));
        let ends = (map.range((lo, hi)).last(), map.range((lo, hi)).min(), map.range((lo, hi)).max());
        (r().collect::<Vec<_>>(), map.range((lo, hi)).rev().count(), ends.0.map(own), ends.1.map(own), ends.2.map(own))
    }));
    let theirs = catch_unwind(AssertUnwindSafe(|| {
        let r = || model.range((lo, hi)).map(|(k, v)| (*k, *v));
        let ends = (model.range((lo, hi)).last(), model.range((lo, hi)).min(), model.range((lo, hi)).max());
        (
            r().collect::<Vec<_>>(),
            model.range((lo, hi)).rev().count(),
            ends.0.map(own),
            ends.1.map(own),
            ends.2.map(own),
        )
    }));
    match (ours, theirs) {
        (Ok(a), Ok(b)) => prop_assert_eq!(a, b, "range {:?}..{:?}", lo, hi),
        (Err(_), Err(_)) => {}
        // An empty map answers nothing; a `BTreeMap` that held entries and
        // lost them keeps its root and panics (the one difference, by design).
        (Ok(a), Err(_)) if map.is_empty() => prop_assert_eq!(a, (vec![], 0, None, None, None)),
        (a, b) => prop_assert!(false, "range {:?}..{:?}: one side panicked ({} / {})", lo, hi, a.is_ok(), b.is_ok()),
    }
    // Two ends met from both sides.
    let mut r = catch_unwind(AssertUnwindSafe(|| map.range((lo, hi)))).ok();
    let mut m = catch_unwind(AssertUnwindSafe(|| model.range((lo, hi)))).ok();
    if let (Some(r), Some(m)) = (r.as_mut(), m.as_mut()) {
        loop {
            let (a, b) = (r.next(), m.next());
            prop_assert_eq!(a, b);
            let (c, d) = (r.next_back(), m.next_back());
            prop_assert_eq!(c, d);
            if a.is_none() && c.is_none() {
                break;
            }
        }
    }
    Ok(())
}

/// A copy of the map taken along the way, beside the model's at that moment.
type Taken<const B: usize> = (ChunkMap<u16, u32, B>, BTreeMap<u16, u32>);

fn apply<const B: usize>(
    map: &mut ChunkMap<u16, u32, B>,
    model: &mut BTreeMap<u16, u32>,
    copies: &mut Vec<Taken<B>>,
    op: Op,
) -> Result<(), TestCaseError> {
    match op {
        Op::Insert(k, v) => prop_assert_eq!(map.insert(k, v), model.insert(k, v)),
        Op::Remove(k) => prop_assert_eq!(map.remove(&k), model.remove(&k)),
        Op::GetMut(k, v) => {
            let a = map.get_mut(&k).map(|x| std::mem::replace(x, v));
            let b = model.get_mut(&k).map(|x| std::mem::replace(x, v));
            prop_assert_eq!(a, b);
        }
        Op::OrInsert(k, v) => prop_assert_eq!(*map.entry(k).or_insert(v), *model.entry(k).or_insert(v)),
        Op::AndModify(k) => {
            map.entry(k).and_modify(|x| *x = x.wrapping_add(7));
            model.entry(k).and_modify(|x| *x = x.wrapping_add(7));
        }
        Op::EntryRemove(k) => {
            let a = match map.entry(k) {
                edet_chunked::Entry::Occupied(e) => Some(e.remove_entry()),
                edet_chunked::Entry::Vacant(_) => None,
            };
            let b = match model.entry(k) {
                std::collections::btree_map::Entry::Occupied(e) => Some(e.remove_entry()),
                std::collections::btree_map::Entry::Vacant(_) => None,
            };
            prop_assert_eq!(a, b);
        }
        Op::PopFirst => prop_assert_eq!(map.pop_first(), model.pop_first()),
        Op::PopLast => prop_assert_eq!(map.pop_last(), model.pop_last()),
        Op::Retain(n) => {
            map.retain(|k, v| {
                *v = v.wrapping_add(1);
                k % n != 0
            });
            model.retain(|k, v| {
                *v = v.wrapping_add(1);
                k % n != 0
            });
        }
        Op::UpdateWhere(n) => {
            map.update_where(|k, _| k % n == 0, |_, v| *v = v.wrapping_add(1));
            for (k, v) in model.iter_mut() {
                if k % n == 0 {
                    *v = v.wrapping_add(1);
                }
            }
        }
        Op::ValuesMut => {
            for v in map.values_mut() {
                *v = v.wrapping_add(1);
            }
            for v in model.values_mut() {
                *v = v.wrapping_add(1);
            }
        }
        Op::Snapshot => copies.push((map.clone(), model.clone())),
        Op::Clear => {
            map.clear();
            model.clear();
        }
        Op::Extend(es) => {
            map.extend(es.iter().copied());
            model.extend(es.iter().copied());
        }
        Op::Range(lo, hi) => same_range(map, model, lo, hi)?,
    }
    same(map, model)?;
    for (i, (copy, was)) in copies.iter().enumerate() {
        prop_assert!(copy.iter().eq(was.iter()), "copy {} moved under a write to its original", i);
    }
    Ok(())
}

fn run<const B: usize>(ops: Vec<Op>) -> Result<(), TestCaseError> {
    let (mut map, mut model, mut copies) = (ChunkMap::<u16, u32, B>::new(), BTreeMap::new(), Vec::new());
    for op in ops {
        apply(&mut map, &mut model, &mut copies, op)?;
    }
    // And a copy written to leaves its original as it was.
    for (copy, was) in &mut copies {
        copy.insert(1, 1);
        was.insert(1, 1);
        same(copy, was)?;
    }
    same(&map, &model)
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 2048,
        rng_seed: RngSeed::Fixed(0x5EED_C4A1_0000_0001),
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    /// Every operation answers as `BTreeMap`'s does, at a chunk size that
    /// splits and merges at every few writes, and every copy taken along the
    /// way keeps what it held.
    #[test]
    fn every_operation_answers_as_a_btreemap(ops in prop::collection::vec(op(80, 12), 0..120)) {
        run::<4>(ops)?;
    }

    /// The same at chunk size 32, over keys enough to fill many chunks and
    /// in batches that cut them.
    #[test]
    fn every_operation_answers_as_a_btreemap_in_larger_chunks(ops in prop::collection::vec(op(1200, 400), 0..60)) {
        run::<32>(ops)?;
    }

    /// The bytes `BTreeMap` writes, both ways, and a map read from bytes in
    /// any order reads as `BTreeMap` reads it.
    #[test]
    fn it_writes_and_reads_the_bytes_a_btreemap_does(entries in prop::collection::vec((0u16..400, any::<u32>()), 0..300)) {
        let model: BTreeMap<u16, u32> = entries.iter().copied().collect();
        let map: Small = entries.iter().copied().collect();
        same(&map, &model)?;
        let bytes = bincode::serialize(&model).unwrap();
        prop_assert_eq!(&bincode::serialize(&map).unwrap(), &bytes);
        let back: Small = bincode::deserialize(&bytes).unwrap();
        same(&back, &model)?;
        prop_assert_eq!(serde_json::to_string(&map).unwrap(), serde_json::to_string(&model).unwrap());
        // Unsorted entries with repeats, as a hand-written document may hold them.
        let text = format!(
            "{{{}}}",
            entries.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect::<Vec<_>>().join(",")
        );
        let ours: Small = serde_json::from_str(&text).unwrap();
        let theirs: BTreeMap<u16, u32> = serde_json::from_str(&text).unwrap();
        same(&ours, &theirs)?;
    }

    /// Two maps holding the same entries, one built in order and one cut by
    /// splits and merges, are equal.
    #[test]
    fn where_it_is_cut_is_no_part_of_what_it_is(entries in prop::collection::vec((0u16..80, any::<u32>()), 0..200), drop in prop::collection::vec(0u16..80, 0..60)) {
        let mut grown = Small::new();
        for &(k, v) in &entries {
            grown.insert(k, v);
        }
        for k in &drop {
            grown.remove(k);
        }
        let built: Small = grown.iter().map(|(k, v)| (*k, *v)).collect();
        prop_assert_eq!(&grown, &built);
    }
}

/// A copy shares every chunk; a write copies the one chunk it lands in, and
/// the other map keeps the rest.
#[test]
fn a_write_after_a_copy_copies_one_chunk() {
    let map: ChunkMap<u32, u32> = (0..100_000u32).map(|k| (k, k)).collect();
    let mut copy = map.clone();
    assert_eq!(copy.shared_chunks(&map), map.chunk_count(), "a clone shares every chunk");
    *copy.get_mut(&50_000).unwrap() += 1;
    assert_eq!(copy.shared_chunks(&map), map.chunk_count() - 1, "one write copies one chunk");
    copy.insert(50_001, 0);
    assert_eq!(copy.shared_chunks(&map), map.chunk_count() - 1, "a second write to the same chunk copies nothing more");
    assert_eq!(map[&50_000], 50_000, "and the original holds what it held");
    assert_eq!(map[&50_001], 50_001);
}

/// A pass that writes few entries copies only their chunks.
#[test]
fn a_pass_writing_few_entries_shares_the_rest() {
    let mut map: ChunkMap<u32, u32> = (0..100_000u32).map(|k| (k, 0)).collect();
    let copy = map.clone();
    map.update_where(|k, _| *k == 7 || *k == 99_000, |_, v| *v = 1);
    assert_eq!(map.shared_chunks(&copy), copy.chunk_count() - 2);
    assert_eq!((map[&7], map[&99_000], copy[&7]), (1, 1, 0));
}

/// The sequences the properties once shrank a failure to, at both their
/// sizes: inverted bounds over a map empty from the start and over one
/// emptied, a range from a key a batch wrote, and a write at a key after an
/// empty batch and a copy.
#[test]
fn the_sequences_that_once_failed_answer_as_a_btreemap() {
    use Bound::{Included, Unbounded};
    use Op::{Extend, GetMut, Insert, PopFirst, Range, Snapshot};
    for ops in [
        vec![Range(Included(9), Included(0))],
        vec![Insert(0, 0), PopFirst, Range(Included(21), Included(0))],
        vec![Extend(vec![(6, 0)]), Range(Included(6), Unbounded)],
        vec![Extend(vec![(76, 0)]), Extend(vec![]), Insert(0, 0), Snapshot, GetMut(76, 1)],
    ] {
        run::<4>(ops.clone()).unwrap();
        run::<32>(ops).unwrap();
    }
}

/// Long random runs at the default size and at the smallest, against the
/// model, with copies held: a deterministic draw, so a failure repeats.
#[test]
fn long_runs_match_the_model_at_two_sizes() {
    fn run<const B: usize>(seed: u64) {
        let mut s = seed;
        let mut draw = |n: u64| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (s >> 33) % n
        };
        let mut map: ChunkMap<u32, u32, B> = ChunkMap::new();
        let mut model = BTreeMap::new();
        let mut copies: Vec<(ChunkMap<u32, u32, B>, BTreeMap<u32, u32>)> = Vec::new();
        for step in 0..60_000u32 {
            let k = draw(20_000) as u32;
            match draw(10) {
                0..=4 => assert_eq!(map.insert(k, step), model.insert(k, step)),
                5..=7 => assert_eq!(map.remove(&k), model.remove(&k)),
                8 => {
                    let hi = k.saturating_add(draw(500) as u32);
                    assert!(map.range(k..hi).eq(model.range(k..hi)));
                }
                _ => {
                    if copies.len() < 4 {
                        copies.push((map.clone(), model.clone()));
                    } else {
                        copies.remove(0);
                    }
                }
            }
            if step % 4096 == 0 {
                map.check_invariants().unwrap();
                assert!(map.iter().eq(model.iter()));
                for (c, m) in &copies {
                    assert!(c.iter().eq(m.iter()));
                }
            }
        }
        map.check_invariants().unwrap();
        assert!(map.iter().eq(model.iter()));
    }
    run::<2>(1);
    run::<{ edet_chunked::DEFAULT_CHUNK }>(2);
    run::<512>(3);
}
