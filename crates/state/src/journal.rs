//! A map that records which keys a block touched.
//!
//! The state root is incremental: a block rehashes the rows it wrote and
//! their paths, and leaves every other leaf alone (`crate::root::RootCache`).
//! That needs an answer to "which keys moved", and the answer has to be
//! sound in one direction only — over-reporting costs one leaf hash,
//! under-reporting publishes a root that does not commit to the ledger.
//!
//! **So change tracking is a property of the container, not of the call
//! sites.** A discipline of "remember to record what you wrote" is a
//! discipline every future transition has to keep, and the day one forgets
//! is the day a validator certifies a root for a state it does not hold.
//! Here the only mutable paths are this type's own methods: the point
//! operations record their key, the whole-map operations mark everything,
//! and [`Journal::raw_mut`] — the one door that records nothing — has three
//! callers, all of them in the `state` module, each sitting in the same function as
//! the [`Journal::touch`] calls covering exactly the keys the callee writes.
//! `DerefMut` is what closes the set: there is no `&mut` path to the map
//! that does not pass through a method here.
//!
//! **Two readers, two channels.** The root drains [`Journal::take_dirty`];
//! the invariant audit drains [`Journal::take_delta`], so neither can empty
//! the other's record. A third, closed until a reader opens it, is the cover
//! index's ([`Journal::take_index`]): the three journals the index reads open
//! it when the index is built, and a journal made afresh (off the wire, from a
//! map) has it closed, which its reader reads as a gap. A journal declared with `BEFORE = true` also keeps,
//! per key, the row as it stood before the first write since the audit last
//! drained it — what a two-sided invariant needs to find the rows a removed
//! reference used to name. Such a journal offers no [`Journal::raw_mut`]: a
//! write the journal does not see first cannot be imaged before it lands.
//!
//! The precision is free where it matters, because the per-block paths are
//! all point operations and every whole-map mutation in the tree is either
//! at the epoch boundary — which rebuilds the tree anyway, since the leaf
//! salt binds the epoch — or governed.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Deref, DerefMut};

use edet_chunked::ChunkMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Where `Keys` collapses to `All`.
///
/// A patch of that many leaves is not cheaper than rebuilding the section,
/// and the cap is also what bounds memory in a state nobody drains — a
/// search run with the audit off never calls `take_dirty`, and without a
/// ceiling the set would grow with the run rather than with the block.
pub const JOURNAL_KEYS_CAP: usize = 1 << 16;

/// What a journal knows about the keys written since it was last drained.
///
/// `Keys` is exact-or-larger, never smaller: a key that appears did not
/// necessarily change, and a key that changed always appears.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dirty<K> {
    Clean,
    Keys(BTreeSet<K>),
    All,
}

impl<K> Dirty<K> {
    /// The safe reading of an unknown history — what a journal deserialised
    /// from a snapshot reports, since the cache that meets it is cold.
    pub fn all() -> Self {
        Dirty::All
    }

    pub fn is_clean(&self) -> bool {
        matches!(self, Dirty::Clean)
    }
}

/// What the audit's channel knows about the rows written since the audit
/// last drained it: each key, and — in a `BEFORE` journal — the row as it
/// stood before the first of those writes (`None` for a row that did not
/// exist). In a journal without before-images every value is `None` and
/// means nothing; only the key set is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delta<K, V> {
    Clean,
    Rows(BTreeMap<K, Option<V>>),
    All,
}

/// A drain of the audit's channel: what was recorded, and the token the
/// journal held BEFORE this drain.
///
/// The token is how a reader knows that nobody else drained in between: every
/// drain stamps a fresh one from a process-wide counter, so a record read
/// against a token the reader did not itself leave behind is a record with a
/// gap in it, and the only sound reading of a gap is `All`.
pub struct Drained<K, V> {
    pub delta: Delta<K, V>,
    pub token: u64,
    pub next_token: u64,
}

static NEXT_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_token() -> u64 {
    NEXT_TOKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// The cover index's channel of one journal: the keys written since its reader
/// last drained it, and the token that drain stamped.
#[derive(Clone, Debug)]
struct IndexChannel<K> {
    dirty: Dirty<K>,
    token: u64,
}

/// A drain of the cover index's channel: `None` where the channel is closed,
/// which no reader that opened it can take for a record; else what it
/// recorded, the token it held before this drain, and the one it holds after.
pub type IndexDrain<K> = Option<(Dirty<K>, u64, u64)>;

/// A `BTreeMap` that records the keys of every mutation it can attribute,
/// and marks itself wholly dirty for every mutation it cannot.
#[derive(Debug)]
pub struct Journal<K: Ord, V, const BEFORE: bool = false> {
    map: ChunkMap<K, V>,
    dirty: Dirty<K>,
    delta: Delta<K, V>,
    token: u64,
    index: Option<IndexChannel<K>>,
}

impl<K: Ord, V, const B: bool> Default for Journal<K, V, B> {
    fn default() -> Self {
        Journal { map: ChunkMap::new(), dirty: Dirty::Clean, delta: Delta::Clean, token: 0, index: None }
    }
}

/// **The dirty set is not cloned as `Clean`.** A clone is a second state
/// that a cache may later be refreshed against — the working copy a block
/// applies to, a control aged beside a treatment — and it inherits exactly
/// the pending writes the original had.
impl<K: Ord + Clone, V: Clone, const B: bool> Clone for Journal<K, V, B> {
    fn clone(&self) -> Self {
        Journal {
            map: self.map.clone(),
            dirty: self.dirty.clone(),
            delta: self.delta.clone(),
            token: self.token,
            index: self.index.clone(),
        }
    }
}

/// Two journals are equal when their MAPS are: the dirty set is bookkeeping
/// about how a state was reached, and two ledgers that hold the same rows
/// are the same ledger however each got there.
impl<K: Ord, V: PartialEq, const B: bool> PartialEq for Journal<K, V, B> {
    fn eq(&self, other: &Self) -> bool {
        self.map == other.map
    }
}

impl<K: Ord, V: Eq, const B: bool> Eq for Journal<K, V, B> {}

/// Serialised as the bare map — the journal is not part of the consensus
/// encoding, and a snapshot that carried it would commit to bookkeeping.
impl<K: Ord + Serialize, V: Serialize, const B: bool> Serialize for Journal<K, V, B> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.map.serialize(s)
    }
}

/// Deserialised as `All`, which is the only honest reading: a state read
/// back from a snapshot arrives with no history, and the cache that meets
/// it is cold.
impl<'de, K: Ord + Clone + Deserialize<'de>, V: Clone + Deserialize<'de>, const B: bool> Deserialize<'de>
    for Journal<K, V, B>
{
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Journal { map: ChunkMap::deserialize(d)?, dirty: Dirty::All, delta: Delta::All, token: 0, index: None })
    }
}

impl<K: Ord + Clone, V: Clone, const B: bool> From<BTreeMap<K, V>> for Journal<K, V, B> {
    fn from(map: BTreeMap<K, V>) -> Self {
        Journal { map: map.into(), dirty: Dirty::All, delta: Delta::All, token: 0, index: None }
    }
}

impl<K: Ord, V, const B: bool> From<ChunkMap<K, V>> for Journal<K, V, B> {
    fn from(map: ChunkMap<K, V>) -> Self {
        Journal { map, dirty: Dirty::All, delta: Delta::All, token: 0, index: None }
    }
}

impl<K: Ord + Clone, V: Clone, const B: bool> FromIterator<(K, V)> for Journal<K, V, B> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        Journal { map: iter.into_iter().collect(), dirty: Dirty::All, delta: Delta::All, token: 0, index: None }
    }
}

/// Every READ is the map's own, unchanged: `get`, `len`, `iter`, `range`,
/// indexing, and the coercion that lets `&state.edges` stand where a
/// `&flow::Edges` is expected.
impl<K: Ord, V, const B: bool> Deref for Journal<K, V, B> {
    type Target = ChunkMap<K, V>;
    fn deref(&self) -> &ChunkMap<K, V> {
        &self.map
    }
}

/// **The guarantee.** Any `&mut` to the map that is not one of the methods
/// below arrives through here, and marks everything — so a mutation this
/// type cannot attribute can only ever cost a rebuild, never a stale leaf.
impl<K: Ord + Clone, V: Clone, const B: bool> DerefMut for Journal<K, V, B> {
    fn deref_mut(&mut self) -> &mut ChunkMap<K, V> {
        self.mark_all();
        &mut self.map
    }
}

impl<'a, K: Ord, V, const B: bool> IntoIterator for &'a Journal<K, V, B> {
    type Item = (&'a K, &'a V);
    type IntoIter = edet_chunked::Iter<'a, K, V>;
    fn into_iter(self) -> Self::IntoIter {
        self.map.iter()
    }
}

impl<K: Ord + Clone, V: Clone, const B: bool> IntoIterator for Journal<K, V, B> {
    type Item = (K, V);
    type IntoIter = std::vec::IntoIter<(K, V)>;
    fn into_iter(self) -> Self::IntoIter {
        self.map.into_iter()
    }
}

impl<K: Ord + Clone, V: Clone, const B: bool> Journal<K, V, B> {
    /// Record that `key`'s row may have moved. The only thing a
    /// [`Journal::raw_mut`] caller has to get right, and the probe that
    /// holds the cache to the definition after every transition is what
    /// checks that they did.
    pub fn touch(&mut self, key: &K) {
        self.mark(key.clone());
    }

    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.mark(key.clone());
        self.map.insert(key, value)
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        self.mark(key.clone());
        self.map.remove(key)
    }

    /// Marks whether or not the key is there: a caller that asked for a
    /// mutable reference is assumed to have used it, and a mark for a key
    /// the map does not hold costs the cache nothing at all.
    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.mark(key.clone());
        self.map.get_mut(key)
    }

    /// Marks unconditionally, for the reason `get_mut` does: the entry may
    /// be inserted, replaced or merely read, and only the first two need the
    /// mark. Over-marking is one leaf recomputed.
    pub fn entry(&mut self, key: K) -> edet_chunked::Entry<'_, K, V> {
        self.mark(key.clone());
        self.map.entry(key)
    }

    fn mark(&mut self, key: K) {
        match &mut self.delta {
            Delta::All => {}
            Delta::Clean => {
                let was = if B { self.map.get(&key).cloned() } else { None };
                self.delta = Delta::Rows(BTreeMap::from([(key.clone(), was)]));
            }
            Delta::Rows(rows) => {
                if !rows.contains_key(&key) {
                    let was = if B { self.map.get(&key).cloned() } else { None };
                    rows.insert(key.clone(), was);
                    if rows.len() > JOURNAL_KEYS_CAP {
                        self.delta = Delta::All;
                    }
                }
            }
        }
        if let Some(channel) = &mut self.index {
            channel.dirty.mark(key.clone());
        }
        self.dirty.mark(key);
    }

    /// **Open the cover index's channel**, clean, and stamp it: what its
    /// reader calls when it builds the index from the map as it stands. The
    /// token returned is what its next drain will report.
    pub fn open_index(&mut self) -> u64 {
        let token = next_token();
        self.index = Some(IndexChannel { dirty: Dirty::Clean, token });
        token
    }

    /// Close the cover index's channel: it records nothing until opened again.
    pub fn close_index(&mut self) {
        self.index = None;
    }

    /// Drain the cover index's channel and stamp a fresh token
    /// ([`IndexDrain`]).
    pub fn take_index(&mut self) -> IndexDrain<K> {
        let channel = self.index.as_mut()?;
        let token = channel.token;
        channel.token = next_token();
        Some((std::mem::replace(&mut channel.dirty, Dirty::Clean), token, channel.token))
    }

    /// The cover index's channel, read without draining: what it recorded and
    /// the token its last drain stamped.
    pub fn index_pending(&self) -> Option<(&Dirty<K>, u64)> {
        self.index.as_ref().map(|c| (&c.dirty, c.token))
    }
}

impl<K: Ord> Dirty<K> {
    /// Record one key, collapsing to `All` past the cap.
    fn mark(&mut self, key: K) {
        match self {
            Dirty::All => {}
            Dirty::Clean => {
                *self = Dirty::Keys(BTreeSet::from([key]));
            }
            Dirty::Keys(keys) => {
                keys.insert(key);
                if keys.len() > JOURNAL_KEYS_CAP {
                    *self = Dirty::All;
                }
            }
        }
    }
}

impl<K: Ord, V> Journal<K, V, false> {
    /// The map beneath, with NOTHING recorded.
    ///
    /// Three callers, all in the `state` module, all wrapping a kernel function that
    /// writes a set of keys the caller can name: `flow::stake`,
    /// `flow::reserve` and `flow::release`. Each pairs this with the
    /// [`Journal::touch`] calls covering exactly those keys. Anywhere else,
    /// take `&mut` and let `DerefMut` mark the map. Absent from a `BEFORE`
    /// journal, whose image of a row must be taken before the write lands.
    pub fn raw_mut(&mut self) -> &mut ChunkMap<K, V> {
        &mut self.map
    }
}

impl<K: Ord + Clone, V: Clone, const B: bool> Journal<K, V, B> {
    fn mark_all(&mut self) {
        self.dirty = Dirty::All;
        self.delta = Delta::All;
        if let Some(channel) = &mut self.index {
            channel.dirty = Dirty::All;
        }
    }

    /// Iterate every value mutably — attributable to no key, so everything
    /// is marked.
    pub fn values_mut(&mut self) -> edet_chunked::ValuesMut<'_, K, V> {
        self.mark_all();
        self.map.values_mut()
    }

    pub fn iter_mut(&mut self) -> edet_chunked::IterMut<'_, K, V> {
        self.mark_all();
        self.map.iter_mut()
    }

    pub fn retain<F: FnMut(&K, &mut V) -> bool>(&mut self, f: F) {
        self.mark_all();
        self.map.retain(f);
    }

    /// Write `write` into every row `wants` names: attributable to no key
    /// before the pass, so everything is marked, as `values_mut` marks it.
    /// What it spares is the copy: a chunk with no row to write goes on being
    /// shared with every copy of the ledger that holds it
    /// (`ChunkMap::update_where`), where `values_mut` takes every chunk to
    /// write.
    pub fn update_where(&mut self, wants: impl FnMut(&K, &V) -> bool, write: impl FnMut(&K, &mut V)) {
        self.mark_all();
        self.map.update_where(wants, write);
    }

    pub fn clear(&mut self) {
        self.mark_all();
        self.map.clear();
    }

    /// Drain the audit's record, leaving it clean and stamping a fresh token.
    /// What `invariants::audit_with_cache` calls, once per audit per journal.
    pub fn take_delta(&mut self) -> Drained<K, V> {
        let token = self.token;
        self.token = next_token();
        Drained { delta: std::mem::replace(&mut self.delta, Delta::Clean), token, next_token: self.token }
    }

    /// Drain the record, leaving the journal clean. What a cache refresh
    /// calls, once per block per journal.
    pub fn take_dirty(&mut self) -> Dirty<K> {
        std::mem::replace(&mut self.dirty, Dirty::Clean)
    }

    /// Read the record without draining it.
    pub fn dirty(&self) -> &Dirty<K> {
        &self.dirty
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(d: &Dirty<u64>) -> Vec<u64> {
        match d {
            Dirty::Keys(k) => k.iter().copied().collect(),
            other => panic!("expected Keys, got {other:?}"),
        }
    }

    #[test]
    fn a_fresh_journal_is_clean_and_a_point_write_names_its_key() {
        let mut j: Journal<u64, u64> = Journal::default();
        assert!(j.dirty().is_clean());
        j.insert(7, 1);
        assert_eq!(keys(j.dirty()), vec![7]);
        j.get_mut(&9);
        j.remove(&3);
        j.entry(4).or_insert(0);
        j.touch(&11);
        assert_eq!(keys(j.dirty()), vec![3, 4, 7, 9, 11]);
        assert!(j.take_dirty() != Dirty::Clean);
        assert!(j.dirty().is_clean(), "draining leaves it clean");
    }

    /// **The soundness argument, as a probe.** Every whole-map path marks
    /// everything, and `DerefMut` is what makes that a closed set: a caller
    /// reaching for `&mut` gets `All` whatever it then does.
    ///
    /// Mutation that bites: return `&mut self.map` from `deref_mut` without
    /// setting the flag. The `&mut` case below stays `Clean` while the map
    /// underneath has changed, which is a stale leaf in the state root.
    #[test]
    fn every_unattributable_mutation_marks_the_whole_map() {
        type Mutation = (&'static str, fn(&mut Journal<u64, u64>));
        let build = || -> Journal<u64, u64> { (0..4u64).map(|i| (i, i)).collect::<BTreeMap<_, _>>().into() };
        let cases: [Mutation; 5] = [
            ("values_mut", |j| j.values_mut().for_each(|v| *v += 1)),
            ("iter_mut", |j| j.iter_mut().for_each(|(_, v)| *v += 1)),
            ("retain", |j| j.retain(|k, _| *k > 0)),
            ("clear", |j| j.clear()),
            ("deref_mut", |j| {
                let m: &mut ChunkMap<u64, u64> = j;
                m.insert(99, 99);
            }),
        ];
        for (what, mutate) in cases {
            let mut j = build();
            let _ = j.take_dirty();
            mutate(&mut j);
            assert_eq!(*j.dirty(), Dirty::All, "{what} must mark the whole map");
        }
    }

    /// A patch of more leaves than a rebuild is not a patch. The collapse
    /// also bounds memory in a state nobody drains.
    #[test]
    fn a_key_set_past_the_cap_collapses_to_all() {
        let mut j: Journal<u64, u64> = Journal::default();
        for i in 0..=JOURNAL_KEYS_CAP as u64 {
            j.touch(&i);
        }
        assert_eq!(*j.dirty(), Dirty::All);
    }

    /// A state off a snapshot has no history, and the only honest reading of
    /// no history is that everything moved.
    #[test]
    fn a_journal_off_the_wire_is_wholly_dirty_and_carries_no_bookkeeping() {
        let mut j: Journal<u64, u64> = (0..3u64).map(|i| (i, i * 2)).collect::<BTreeMap<_, _>>().into();
        j.touch(&1);
        let bytes = crate::codec::encode(&j).expect("encode");
        // The bare map encodes to the same bytes: the journal is not part of
        // the consensus encoding.
        assert_eq!(bytes, crate::codec::encode(&*j).expect("encode the map"));
        let back: Journal<u64, u64> = crate::codec::decode(&bytes).expect("decode");
        assert_eq!(back, j, "equality is the map's");
        assert_eq!(*back.dirty(), Dirty::All);
    }

    /// A clone inherits the pending writes rather than starting clean: the
    /// working copy a block applies to is a second state a cache may be
    /// refreshed against.
    #[test]
    fn a_clone_inherits_the_pending_writes() {
        let mut j: Journal<u64, u64> = Journal::default();
        j.insert(5, 1);
        assert_eq!(*j.clone().dirty(), *j.dirty());
    }

    /// **The cover index's channel is closed until opened, and then records
    /// what the other two do**: a point write names its key, a whole-map
    /// write marks it `All`, each drain hands back the token the last one
    /// stamped, a clone inherits it, and a journal made afresh (off the wire,
    /// from a map) has it closed, which its reader takes for a gap.
    ///
    /// Mutation that bites: leave the channel out of `mark_all`; return the
    /// new token rather than the old from `take_index`.
    #[test]
    fn the_index_channel_records_from_its_opening_and_reads_a_gap_otherwise() {
        let mut j: Journal<u64, u64> = Journal::default();
        j.insert(1, 1);
        assert!(j.take_index().is_none(), "closed until opened");
        let token = j.open_index();
        j.insert(7, 1);
        j.touch(&9);
        let (dirty, was, next) = j.take_index().expect("open");
        assert_eq!(keys(&dirty), vec![7, 9], "the keys written since it opened");
        assert_eq!(was, token, "the token the opening stamped");
        let (dirty, was, _) = j.take_index().expect("open");
        assert!(dirty.is_clean() && was == next, "drained, and the next drain names the last one's token");
        j.retain(|_, _| true);
        assert_eq!(j.take_index().expect("open").0, Dirty::All, "a whole-map write marks it whole");
        j.insert(3, 3);
        assert_eq!(j.clone().index_pending().map(|(d, _)| d.clone()), j.index_pending().map(|(d, _)| d.clone()));
        let bytes = crate::codec::encode(&j).expect("encode");
        let back: Journal<u64, u64> = crate::codec::decode(&bytes).expect("decode");
        assert!(back.index_pending().is_none(), "off the wire it is closed");
        let fresh: Journal<u64, u64> = (*j).clone().into();
        assert!(fresh.index_pending().is_none(), "made from a map it is closed");
        j.close_index();
        assert!(j.take_index().is_none(), "and closing closes it");
    }
}

/// The stake graph: the edges journal, and who backs each account.
///
/// **The index lives inside the container so no write can pass it by.** Every
/// point write names its key and the index takes it; every write this type
/// cannot attribute — `&mut` to the map, a whole-map pass that could add a key
/// — marks the index stale, and a stale index is handed to nobody: a query
/// then builds the whole network, which answers the same (`flow::Graph`) at
/// the whole ledger's price. `State::begin_block` rebuilds a stale index, so a
/// snapshot or an epoch boundary costs one pass and the block after it pays
/// the region again.
///
/// Coverage is the property, not equality: a removal leaves its entry behind,
/// and an entry naming no edge is skipped where it is read. The next rebuild
/// drops it.
#[derive(Debug)]
pub struct Stakes {
    journal: Journal<(usize, usize), u64>,
    /// **What each stake carries below its reading**, in millionths of a
    /// minor unit (`flow::Remainders`): what the decay keeps where a floor
    /// would throw it away. Ledger state, hashed into the stake rows
    /// (`root::stake_row`) and carried by a snapshot; written only beside a
    /// write the journal records for the same key, so the root and the audit
    /// see every change of it.
    parts: edet_kernel::flow::Remainders,
    backers: edet_kernel::flow::Backers,
    /// Entries across every debtor's list: what `needs_reindex` compares
    /// against the edges.
    entries: usize,
    fresh: bool,
}

/// Empty, and so exactly indexed.
impl Default for Stakes {
    fn default() -> Self {
        Stakes {
            journal: Journal::default(),
            parts: Default::default(),
            backers: Default::default(),
            entries: 0,
            fresh: true,
        }
    }
}

impl Clone for Stakes {
    fn clone(&self) -> Self {
        Stakes {
            journal: self.journal.clone(),
            parts: self.parts.clone(),
            backers: self.backers.clone(),
            entries: self.entries,
            fresh: self.fresh,
        }
    }
}

impl PartialEq for Stakes {
    fn eq(&self, other: &Self) -> bool {
        self.journal == other.journal && self.parts == other.parts
    }
}
impl Eq for Stakes {}

/// The edges and the parts below them: what a snapshot carries.
impl Serialize for Stakes {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        (&self.journal, &self.parts).serialize(s)
    }
}

/// Off the wire the index is stale, and `begin_block` rebuilds it.
impl<'de> Deserialize<'de> for Stakes {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let (journal, parts) = <(Journal<(usize, usize), u64>, edet_kernel::flow::Remainders)>::deserialize(d)?;
        Ok(Stakes { journal, parts, backers: Default::default(), entries: 0, fresh: false })
    }
}

impl From<BTreeMap<(usize, usize), u64>> for Stakes {
    fn from(map: BTreeMap<(usize, usize), u64>) -> Self {
        let mut s = Stakes {
            journal: map.into(),
            parts: Default::default(),
            backers: Default::default(),
            entries: 0,
            fresh: false,
        };
        s.reindex();
        s
    }
}

impl Deref for Stakes {
    type Target = ChunkMap<(usize, usize), u64>;
    fn deref(&self) -> &ChunkMap<(usize, usize), u64> {
        &self.journal
    }
}

impl DerefMut for Stakes {
    fn deref_mut(&mut self) -> &mut ChunkMap<(usize, usize), u64> {
        self.fresh = false;
        &mut self.journal
    }
}

impl<'a> IntoIterator for &'a Stakes {
    type Item = (&'a (usize, usize), &'a u64);
    type IntoIter = edet_chunked::Iter<'a, (usize, usize), u64>;
    fn into_iter(self) -> Self::IntoIter {
        self.journal.iter()
    }
}

impl Stakes {
    fn back(&mut self, &(c, d): &(usize, usize)) {
        let creditors = self.backers.entry(d).or_default();
        if !creditors.contains(&c) {
            creditors.push(c);
            self.entries += 1;
        }
    }

    pub fn touch(&mut self, key: &(usize, usize)) {
        self.journal.touch(key);
    }

    /// A stake of exactly `value`, nothing below it.
    pub fn insert(&mut self, key: (usize, usize), value: u64) -> Option<u64> {
        self.back(&key);
        self.parts.remove(&key);
        self.journal.insert(key, value)
    }

    pub fn remove(&mut self, key: &(usize, usize)) -> Option<u64> {
        self.parts.remove(key);
        self.journal.remove(key)
    }

    pub fn get_mut(&mut self, key: &(usize, usize)) -> Option<&mut u64> {
        self.journal.get_mut(key)
    }

    /// The stake at `key`, to be written whole: what is below it goes, since
    /// the entry may set any value.
    pub fn entry(&mut self, key: (usize, usize)) -> edet_chunked::Entry<'_, (usize, usize), u64> {
        self.back(&key);
        self.parts.remove(&key);
        self.journal.entry(key)
    }

    /// The map beneath, for a kernel write confined to `key` — which the
    /// index takes before the write, as the journal's `touch` must cover it.
    /// Only a RAISE comes this way (`State::record_stake`), to a whole number
    /// of minor units, so what was below the old stake goes with it.
    pub fn raw_mut_at(&mut self, key: &(usize, usize)) -> &mut ChunkMap<(usize, usize), u64> {
        self.back(key);
        self.parts.remove(key);
        self.journal.touch(key);
        self.journal.raw_mut()
    }

    /// The map beneath and the parts below it, for a pass that only LOWERS
    /// stakes and REMOVES keys — `flow::decay` at the epoch boundary. The
    /// journal records it whole; the index still covers what is left, so it
    /// stays fresh and the boundary does not rebuild it (0.7 s at a million
    /// accounts, measured).
    pub fn shrink_mut(&mut self) -> (&mut ChunkMap<(usize, usize), u64>, &mut edet_kernel::flow::Remainders) {
        (&mut self.journal, &mut self.parts)
    }

    /// What each stake carries below its reading (`flow::Remainders`).
    pub fn parts(&self) -> &edet_kernel::flow::Remainders {
        &self.parts
    }

    /// Rewrite every stake and the part below it, `f(stake, part)` giving the
    /// new pair: a re-denomination. The key set cannot grow, so the index
    /// stays a cover; the journal records it whole.
    pub fn rescale(&mut self, mut f: impl FnMut(u64, u32) -> (u64, u32)) {
        let old = std::mem::take(&mut self.parts);
        let mut kept: Vec<((usize, usize), u32)> = Vec::new();
        for (k, w) in self.journal.iter_mut() {
            let (nw, part) = f(*w, old.get(k).copied().unwrap_or(0));
            *w = nw;
            if nw > 0 && part > 0 {
                kept.push((*k, part));
            }
        }
        self.parts = kept.into_iter().collect();
    }

    pub fn retain<F: FnMut(&(usize, usize), &mut u64) -> bool>(&mut self, f: F) {
        self.journal.retain(f);
        let journal = &self.journal;
        self.parts.retain(|k, _| journal.contains_key(k));
    }

    pub fn clear(&mut self) {
        self.parts.clear();
        self.journal.clear();
    }

    pub fn take_dirty(&mut self) -> Dirty<(usize, usize)> {
        self.journal.take_dirty()
    }

    pub fn dirty(&self) -> &Dirty<(usize, usize)> {
        self.journal.dirty()
    }

    pub fn take_delta(&mut self) -> Drained<(usize, usize), u64> {
        self.journal.take_delta()
    }

    /// The cover index's channel of the stakes ([`Journal::open_index`]).
    pub fn open_index(&mut self) -> u64 {
        self.journal.open_index()
    }

    /// [`Journal::close_index`] of the stakes.
    pub fn close_index(&mut self) {
        self.journal.close_index()
    }

    /// [`Journal::take_index`] of the stakes.
    pub fn take_index(&mut self) -> IndexDrain<(usize, usize)> {
        self.journal.take_index()
    }

    /// [`Journal::index_pending`] of the stakes.
    pub fn index_pending(&self) -> Option<(&Dirty<(usize, usize)>, u64)> {
        self.journal.index_pending()
    }

    /// The graph a query reads: with the index when it covers the edges, and
    /// whole otherwise.
    pub fn graph(&self) -> edet_kernel::flow::Graph<'_> {
        if self.fresh {
            edet_kernel::flow::Graph::with_backers(&self.journal, &self.backers)
        } else {
            edet_kernel::flow::Graph::whole(&self.journal)
        }
    }

    pub fn is_indexed(&self) -> bool {
        self.fresh
    }

    /// Whether the index should be rebuilt: stale, or carrying more entries
    /// for removed edges than for live ones.
    pub fn needs_reindex(&self) -> bool {
        !self.fresh || self.entries > 2 * self.journal.len() + 1024
    }

    /// Rebuild the index from the edges: exact, and fresh, from the pairs
    /// sorted by debtor (`flow::backers_of`).
    pub fn reindex(&mut self) {
        self.backers = edet_kernel::flow::backers_of(self.journal.keys());
        self.entries = self.journal.len();
        self.fresh = true;
    }

    /// Who the index says backs `debtor`: a cover of the edges into it, for a
    /// probe to read.
    pub fn backers_of(&self, debtor: usize) -> &[usize] {
        self.backers.get(&debtor).map_or(&[], |cs| cs.as_slice())
    }

    /// Whether a fresh index covers every edge — the property a query leans
    /// on, for a probe to hold.
    pub fn index_covers(&self) -> bool {
        !self.fresh
            || self
                .journal
                .keys()
                .all(|&(c, d)| self.backers.get(&d).is_some_and(|cs| cs.contains(&c)))
    }
}

/// **A row of the book, shared between copies of the ledger until one
/// writes it** (`crate::shared`).
pub type BookRow = crate::shared::Shared<crate::types::Contract>;

/// The contract book: the contracts journal, the rows each member owes, and
/// the rows that carry an arbitration panel.
///
/// **The index is a cost and never a rule**, as the backers index is: a point
/// write names its row and the index takes it; a pass the container cannot
/// attribute marks it stale; a stale index answers nobody, so `rows_of` returns
/// `None` and the reader walks the whole book, which answers the same.
/// `State::begin_block` rebuilds it. A row's debtor never changes — no
/// transition moves a debt between debtors — so `get_mut` leaves the index
/// exact, and the driver holds that after every transition (`index_covers`).
#[derive(Debug)]
pub struct Book {
    journal: Journal<crate::types::ContractId, BookRow, true>,
    owes: ChunkMap<crate::types::MemberId, BTreeSet<crate::types::ContractId>>,
    /// Rows written with a panel: a panel is fixed when its row is booked and
    /// never added after, so this moves only with the rows themselves.
    panels: BTreeSet<crate::types::ContractId>,
    /// Rows that may name a guarantor: a row takes its guarantor after it is
    /// booked, through `Book::guarantee`, and drops it by a plain write that
    /// leaves this entry behind, so the set holds every row that names one and
    /// a reader checks the row itself.
    guarantors: BTreeSet<crate::types::ContractId>,
    /// Rows booked owed to the community or to the levy: every leg of a
    /// default's pair is one (`loss::substitution_leg` books it so, and the
    /// levy moves it only to the levy), and a pair names its leg while it
    /// stands, so the set holds every row whose debtor holds a pair
    /// (`State::lifted`); a row keeps its entry until it leaves the book, and
    /// a reader checks the row itself.
    community: BTreeSet<crate::types::ContractId>,
    fresh: bool,
}

/// Empty, and so exactly indexed.
impl Default for Book {
    fn default() -> Self {
        Book {
            journal: Journal::default(),
            owes: ChunkMap::new(),
            panels: BTreeSet::new(),
            guarantors: BTreeSet::new(),
            community: BTreeSet::new(),
            fresh: true,
        }
    }
}

impl Clone for Book {
    fn clone(&self) -> Self {
        Book {
            journal: self.journal.clone(),
            owes: self.owes.clone(),
            panels: self.panels.clone(),
            guarantors: self.guarantors.clone(),
            community: self.community.clone(),
            fresh: self.fresh,
        }
    }
}

impl Serialize for Book {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.journal.serialize(s)
    }
}

/// Off the wire the index is stale, and `begin_block` rebuilds it.
impl<'de> Deserialize<'de> for Book {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Book {
            journal: Journal::deserialize(d)?,
            owes: ChunkMap::new(),
            panels: BTreeSet::new(),
            guarantors: BTreeSet::new(),
            community: BTreeSet::new(),
            fresh: false,
        })
    }
}

impl Deref for Book {
    type Target = ChunkMap<crate::types::ContractId, BookRow>;
    fn deref(&self) -> &Self::Target {
        &self.journal
    }
}

impl DerefMut for Book {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.fresh = false;
        &mut self.journal
    }
}

impl<'a> IntoIterator for &'a Book {
    type Item = (&'a crate::types::ContractId, &'a BookRow);
    type IntoIter = edet_chunked::Iter<'a, crate::types::ContractId, BookRow>;
    fn into_iter(self) -> Self::IntoIter {
        self.journal.iter()
    }
}

impl Book {
    pub fn insert(&mut self, key: crate::types::ContractId, value: crate::types::Contract) -> Option<BookRow> {
        let debtor = value.debtor;
        if value.arb.is_some() {
            self.panels.insert(key);
        } else {
            self.panels.remove(&key);
        }
        if value.guarantor.is_some() {
            self.guarantors.insert(key);
        } else {
            self.guarantors.remove(&key);
        }
        if owed_to_the_community(&value) {
            self.community.insert(key);
        }
        let old = self.journal.insert(key, value.into());
        if let Some(o) = old.as_ref().filter(|o| o.debtor != debtor) {
            if let Some(rows) = self.owes.get_mut(&o.debtor) {
                rows.remove(&key);
            }
        }
        self.owes.entry(debtor).or_default().insert(key);
        old
    }

    pub fn remove(&mut self, key: &crate::types::ContractId) -> Option<BookRow> {
        self.panels.remove(key);
        self.guarantors.remove(key);
        self.community.remove(key);
        let old = self.journal.remove(key);
        if let Some(o) = &old {
            if let Some(rows) = self.owes.get_mut(&o.debtor) {
                rows.remove(key);
            }
        }
        old
    }

    pub fn get_mut(&mut self, key: &crate::types::ContractId) -> Option<&mut crate::types::Contract> {
        self.journal.get_mut(key).map(|c| &mut **c)
    }

    /// Name `guarantor` on the booked row `key`: the one door through which a
    /// booked row takes a guarantor, so the index holds every row that names one.
    /// `None` when the row is not kept.
    pub fn guarantee(&mut self, key: &crate::types::ContractId, guarantor: crate::types::MemberId) -> Option<()> {
        self.journal.get_mut(key)?.guarantor = Some(guarantor);
        self.guarantors.insert(*key);
        Some(())
    }

    /// Every row, mutably: a pass that could move a debtor, so the index
    /// goes stale until the next block rebuilds it.
    pub fn values_mut(&mut self) -> edet_chunked::ValuesMut<'_, crate::types::ContractId, BookRow> {
        self.fresh = false;
        self.journal.values_mut()
    }

    /// Drop the rows `f` refuses, and their entries with them. `f` reads each
    /// row and writes none, so a row another copy of the ledger holds stays
    /// shared (`crate::shared`).
    pub fn retain<F: FnMut(&crate::types::ContractId, &crate::types::Contract) -> bool>(&mut self, mut f: F) {
        let (owes, panels, guarantors, community) =
            (&mut self.owes, &mut self.panels, &mut self.guarantors, &mut self.community);
        self.journal.retain(|k, v| {
            let keep = f(k, v);
            if !keep {
                if let Some(rows) = owes.get_mut(&v.debtor) {
                    rows.remove(k);
                }
                panels.remove(k);
                guarantors.remove(k);
                community.remove(k);
            }
            keep
        });
    }

    pub fn touch(&mut self, key: &crate::types::ContractId) {
        self.journal.touch(key);
    }

    pub fn take_dirty(&mut self) -> Dirty<crate::types::ContractId> {
        self.journal.take_dirty()
    }

    pub fn dirty(&self) -> &Dirty<crate::types::ContractId> {
        self.journal.dirty()
    }

    pub fn take_delta(&mut self) -> Drained<crate::types::ContractId, BookRow> {
        self.journal.take_delta()
    }

    /// The rows `debtor` owes or has owed while they are kept, in ascending
    /// id — or `None` while the index is stale, and the reader walks the book.
    pub fn rows_of(
        &self,
        debtor: crate::types::MemberId,
    ) -> Option<impl Iterator<Item = crate::types::ContractId> + '_> {
        self.fresh.then(|| self.owes.get(&debtor).into_iter().flatten().copied())
    }

    /// The rows written with a panel, while they are kept — or `None` while
    /// the index is stale, and the reader walks the book.
    pub fn panel_rows(&self) -> Option<impl Iterator<Item = crate::types::ContractId> + '_> {
        self.fresh.then(|| self.panels.iter().copied())
    }

    /// The rows that may name a guarantor, while they are kept — every row
    /// that does, and the reader checks each row's own field — or `None` while
    /// the index is stale, and the reader walks the book.
    pub fn guarantor_rows(&self) -> Option<impl Iterator<Item = crate::types::ContractId> + '_> {
        self.fresh.then(|| self.guarantors.iter().copied())
    }

    /// The rows booked owed to the community or the levy, while they are
    /// kept — every row a pair's leg can be, and the reader checks each row —
    /// or `None` while the index is stale, and the reader walks the members.
    pub fn community_rows(&self) -> Option<impl Iterator<Item = crate::types::ContractId> + '_> {
        self.fresh.then(|| self.community.iter().copied())
    }

    pub fn is_indexed(&self) -> bool {
        self.fresh
    }

    /// Rebuild the index from the rows: exact, and fresh.
    pub fn reindex(&mut self) {
        self.panels = BTreeSet::new();
        self.guarantors = BTreeSet::new();
        self.community = BTreeSet::new();
        // The rows each member owes, built from pairs sorted by debtor, as the
        // backers index is (`flow::backers_of`).
        let mut owed: Vec<(crate::types::MemberId, crate::types::ContractId)> = Vec::with_capacity(self.journal.len());
        for (&id, c) in self.journal.iter() {
            owed.push((c.debtor, id));
            if c.arb.is_some() {
                self.panels.insert(id);
            }
            if c.guarantor.is_some() {
                self.guarantors.insert(id);
            }
            if owed_to_the_community(c) {
                self.community.insert(id);
            }
        }
        owed.sort_unstable();
        let mut runs: Vec<(crate::types::MemberId, BTreeSet<crate::types::ContractId>)> = Vec::new();
        for (debtor, id) in owed {
            match runs.last_mut() {
                Some((last, ids)) if *last == debtor => {
                    ids.insert(id);
                }
                _ => runs.push((debtor, BTreeSet::from([id]))),
            }
        }
        self.owes = runs.into_iter().collect();
        self.fresh = true;
    }

    /// Whether a fresh index is exactly the book's — the property a reader
    /// leans on, for a probe to hold.
    pub fn index_covers(&self) -> bool {
        if !self.fresh {
            return true;
        }
        let entries: usize = self.owes.values().map(BTreeSet::len).sum();
        let panels: BTreeSet<crate::types::ContractId> = self
            .journal
            .iter()
            .filter(|(_, c)| c.arb.is_some())
            .map(|(&id, _)| id)
            .collect();
        entries == self.journal.len()
            && panels == self.panels
            && self.guarantors.iter().all(|id| self.journal.contains_key(id))
            && self.community.iter().all(|id| self.journal.contains_key(id))
            && self
                .journal
                .iter()
                .all(|(id, c)| !owed_to_the_community(c) || self.community.contains(id))
            && self
                .journal
                .iter()
                .all(|(id, c)| c.guarantor.is_none() || self.guarantors.contains(id))
            && self
                .journal
                .iter()
                .all(|(id, c)| self.owes.get(&c.debtor).is_some_and(|rows| rows.contains(id)))
    }
}

/// A row booked owed to the community or the levy: what a pair's leg is.
fn owed_to_the_community(c: &crate::types::Contract) -> bool {
    matches!(c.owed, crate::types::Owed::Community | crate::types::Owed::Levy)
}

/// **Who may hold a key outside `key_index`**: every key a member registered
/// as its consensus key or a rotation parked for it, with the members that
/// did, so `State::key_claimed` answers in a lookup where it walked every
/// member — once per fresh-key row of a corridor page, under the node lock.
///
/// **The index is a cost and never a rule**, as the book's is: an entry is
/// added where such a key is written (`State::set_consensus_key`,
/// `SetConsensusKey`, `RotateRequest`) and leaves only when the index is
/// rebuilt, so it holds every member that holds the key and the reader checks
/// the member's own fields; a fresh index answers, a stale one answers nobody
/// and the reader walks the members, which answers the same. A state off the
/// wire, or built whole (`State::default`, a shape's converter), starts stale;
/// `State::begin_block` rebuilds it, and again at every epoch boundary so what
/// a veto, a finalize or an exit left behind does not accumulate. **Not in the
/// encoding**, so no root, snapshot or shape moves with it.
#[derive(Clone, Debug, Default)]
pub struct ClaimedKeys {
    holders: BTreeMap<crate::types::Key, BTreeSet<crate::types::MemberId>>,
    fresh: bool,
}

impl ClaimedKeys {
    /// `member` now holds `key` as its consensus key or in its pending
    /// rotation.
    pub fn note(&mut self, key: crate::types::Key, member: crate::types::MemberId) {
        self.holders.entry(key).or_default().insert(member);
    }

    /// The members that may hold `key`, every one that does among them, or
    /// `None` while the index is stale, and the reader walks the members.
    pub fn holders(&self, key: &crate::types::Key) -> Option<impl Iterator<Item = crate::types::MemberId> + '_> {
        self.fresh.then(|| self.holders.get(key).into_iter().flatten().copied())
    }

    pub fn is_indexed(&self) -> bool {
        self.fresh
    }

    /// Rebuild the index from the members: exact, and fresh.
    pub fn reindex<'a>(&mut self, members: impl IntoIterator<Item = &'a crate::types::Member>) {
        self.holders = BTreeMap::new();
        for m in members {
            for k in claimed_by(m) {
                self.holders.entry(k).or_default().insert(m.id);
            }
        }
        self.fresh = true;
    }

    /// Whether a fresh index names every member that holds a key this way —
    /// the property a reader leans on, for a probe to hold.
    pub fn index_covers<'a>(&self, members: impl IntoIterator<Item = &'a crate::types::Member>) -> bool {
        !self.fresh
            || members
                .into_iter()
                .all(|m| claimed_by(m).all(|k| self.holders.get(&k).is_some_and(|ids| ids.contains(&m.id))))
    }
}

/// The keys a member holds outside `key_index`: its consensus key and the
/// keys its pending rotation parked.
pub(crate) fn claimed_by(m: &crate::types::Member) -> impl Iterator<Item = crate::types::Key> + '_ {
    m.consensus_key
        .into_iter()
        .chain(m.pending_rotation.iter().flat_map(|p| p.new_keys.iter().copied()))
}

#[cfg(test)]
mod book_tests {
    use super::*;
    use crate::types::{Contract, ContractStatus, Owed};

    fn row(id: u64, debtor: u64) -> Contract {
        Contract {
            id,
            debtor,
            creditor: 99,
            outstanding: 1,
            original: 1,
            maturity_epoch: 1,
            status: ContractStatus::Active,
            created_epoch: 0,
            accepted_epoch: 0,
            owed: Owed::Creditor,
            covered: false,
            uncovered: 1,
            held: Default::default(),
            pooled: 0,
            sources: Vec::new(),
            arb: None,
            arb_attestations: Default::default(),
            arb_awarded: false,
            arb_award: 0,
            guarantor: None,
            lent: 0,
            send: None,
        }
    }

    fn rows_of(b: &Book, debtor: u64) -> Option<Vec<u64>> {
        b.rows_of(debtor).map(|ids| ids.collect())
    }

    /// **The book's index follows every door, and goes stale where it cannot
    /// follow.** A point write is taken exactly — a row re-inserted under
    /// another debtor moves — a removal and a retain drop exactly what they
    /// drop, a pass over every row leaves the index answering nobody until it
    /// is rebuilt, and the index is not part of the encoding.
    ///
    /// Mutation that bites: leave `owes` alone in `Book::remove`; the removed
    /// row is still named. Leave `community` alone there, or in `Book::retain`,
    /// and the community rows name a row the book no longer keeps.
    #[test]
    fn the_books_index_follows_every_door() {
        let mut b = Book::default();
        assert!(b.is_indexed(), "empty, and so exact");
        b.insert(1, row(1, 7));
        b.insert(2, row(2, 7));
        b.insert(3, row(3, 8));
        assert_eq!(rows_of(&b, 7), Some(vec![1, 2]));
        b.insert(2, row(2, 8));
        assert_eq!((rows_of(&b, 7), rows_of(&b, 8)), (Some(vec![1]), Some(vec![2, 3])), "a row moves with its debtor");
        let mut paneled = row(4, 7);
        paneled.arb = Some(crate::types::ArbTerms {
            arbiters: Default::default(),
            quorum: 1,
            window_epochs: 10,
            award_cap: 1,
            debtor: 7,
            creditor: 99,
            amount: 1,
        });
        b.insert(4, paneled);
        assert_eq!(b.panel_rows().map(|ids| ids.collect::<Vec<_>>()), Some(vec![4]), "a row booked with a panel");
        b.remove(&4);
        assert_eq!(b.panel_rows().map(|ids| ids.count()), Some(0), "leaves with its row");
        b.remove(&1);
        assert_eq!(rows_of(&b, 7), Some(vec![]));
        b.retain(|&k, _| k != 3);
        assert_eq!(rows_of(&b, 8), Some(vec![2]));
        assert!(b.index_covers());

        let mut vouched = row(5, 7);
        vouched.guarantor = Some(11);
        b.insert(5, vouched);
        b.insert(6, row(6, 7));
        assert!(b.guarantee(&6, 12).is_some() && b.guarantee(&60, 12).is_none());
        let guarantors = |b: &Book| b.guarantor_rows().map(|ids| ids.collect::<Vec<_>>());
        assert_eq!(guarantors(&b), Some(vec![5, 6]), "a row booked with a guarantor, and one that takes it after");
        b.get_mut(&5).expect("kept").guarantor = None;
        assert_eq!(guarantors(&b), Some(vec![5, 6]), "a guarantor dropped in place leaves the row to be checked");
        assert!(b.index_covers());
        b.remove(&5);
        b.retain(|&k, _| k != 6);
        assert_eq!(guarantors(&b), Some(vec![]), "leaves with its row");
        assert!(b.index_covers());

        let owed = |id: u64, owed: Owed| Contract { owed, ..row(id, 7) };
        b.insert(7, owed(7, Owed::Community));
        b.insert(8, owed(8, Owed::Levy));
        b.insert(9, owed(9, Owed::Creditor));
        let community = |b: &Book| b.community_rows().map(|ids| ids.collect::<Vec<_>>());
        assert_eq!(community(&b), Some(vec![7, 8]), "a row booked owed to the community or the levy");
        b.get_mut(&7).expect("kept").owed = Owed::Levy;
        b.insert(8, owed(8, Owed::Levy));
        assert_eq!(community(&b), Some(vec![7, 8]), "and kept as the levy takes it");
        assert!(b.index_covers());
        b.remove(&7);
        b.retain(|&k, _| k != 8);
        assert_eq!(community(&b), Some(vec![]), "leaves with its row");
        assert!(b.index_covers());

        b.values_mut().for_each(|c| c.outstanding += 1);
        assert_eq!(guarantors(&b), None, "stale answers nobody");
        assert_eq!(rows_of(&b, 8), None, "a pass it cannot attribute leaves it answering nobody");
        b.reindex();
        assert!(b.index_covers() && rows_of(&b, 8) == Some(vec![2]));

        let bytes = crate::codec::encode(&b).expect("encode");
        assert_eq!(bytes, crate::codec::encode(&*b).expect("encode the map"), "the index is not in the encoding");
        let back: Book = crate::codec::decode(&bytes).expect("decode");
        assert!(!back.is_indexed(), "and off the wire it is stale until a block rebuilds it");
    }
}
