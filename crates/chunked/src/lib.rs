//! **An ordered map whose copy shares its chunks until one is written.**
//!
//! [`ChunkMap`] holds its entries in key order, cut into chunks of at most
//! `2 × B` entries, each a sorted slice behind an `Arc`. Cloning the map
//! clones the list of chunks, one pointer and one key per chunk, whatever the
//! chunks hold; the first write to a chunk after a clone copies that chunk
//! alone. Two copies that each go on writing share every chunk neither has
//! written since they parted.
//!
//! **What the map is does not depend on where it is cut.** It answers every
//! question `BTreeMap` answers, in the same order, serializes to the same bytes
//! (a map of `len` entries in key order), and two maps holding the same entries
//! are equal however each was built: a map read back from bytes, one built
//! entry by entry and one that split and merged its way there cut their entries
//! in different places and are indistinguishable but for the time a write
//! takes. It panics where `BTreeMap` panics, and nowhere else: a range whose
//! start is past its end, or whose bounds are equal and both excluded, over a
//! map that holds an entry. (Over an empty map `BTreeMap` panics or not by
//! whether it ever held one; this map does not.)
//!
//! **A chunk is a sorted slice, not a tree.** A lookup is two binary searches,
//! one over the chunks' first keys (kept in a `Vec` of their own, so the search
//! reads contiguous keys and no chunk) and one inside the chunk. A chunk is an
//! `Arc<[(K, V)]>`: its length is in the pointer and its entries follow the
//! reference counts, so a read touches the entries it compares and nothing
//! else. The price is that a slice cannot grow: an insertion or a removal
//! writes the chunk afresh, cloning at most `2 × B` entries, while a write to
//! a value held goes in place. A chunk past `2 × B` entries is cut in two; one
//! below `B / 2` is merged into a neighbour when the two fit in one. The cost
//! of a clone is linear in the number of chunks, about `len / B`; the cost of
//! the first write to a chunk after one is a copy of at most `2 × B` entries.
//!
//! **Determinism.** No hash, no clock, no randomness: every operation is a
//! function of the entries and the order of the calls, and every iteration
//! follows the keys' `Ord`.

use std::borrow::Borrow;
use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::ops::{Bound, Index, RangeBounds};
use std::sync::Arc;

use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The chunk size a map is cut at unless its type names another: a chunk holds
/// between `B / 2` and `2 × B` entries, but the last and a lone one.
pub const DEFAULT_CHUNK: usize = 64;

type Chunk<K, V> = Arc<[(K, V)]>;

/// The entries of `c`, to write: copied first if another map shares them.
fn unique<T: Clone>(c: &mut Arc<[T]>) -> &mut [T] {
    if Arc::get_mut(c).is_none() {
        *c = Arc::from(&c[..]);
    }
    Arc::get_mut(c).expect("a chunk just copied is held once")
}

/// An ordered map from `K` to `V`, cut into shared chunks of about `B`
/// entries. See the crate documentation.
pub struct ChunkMap<K, V, const B: usize = DEFAULT_CHUNK> {
    /// The first key of each chunk, in order: `lows[i] == chunks[i][0].0`.
    lows: Vec<K>,
    /// The chunks, in key order, none empty, none past `2 × B` entries.
    chunks: Vec<Chunk<K, V>>,
    len: usize,
}

impl<K, V, const B: usize> ChunkMap<K, V, B> {
    const MAX: usize = 2 * B;
    const MIN: usize = B / 2;
    const SIZED: () = assert!(B >= 2, "a chunk size below 2 cannot split");

    /// An empty map.
    pub const fn new() -> Self {
        let () = Self::SIZED;
        ChunkMap { lows: Vec::new(), chunks: Vec::new(), len: 0 }
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Removes every entry.
    pub fn clear(&mut self) {
        self.lows.clear();
        self.chunks.clear();
        self.len = 0;
    }

    /// Every entry, in key order.
    pub fn iter(&self) -> Iter<'_, K, V> {
        Iter { range: self.span((0, 0), (self.chunks.len(), 0)), left: self.len }
    }

    pub fn keys(&self) -> Keys<'_, K, V> {
        Keys(self.iter())
    }

    pub fn values(&self) -> Values<'_, K, V> {
        Values(self.iter())
    }

    /// The entries from position `s` to position `e`, exclusive. A position
    /// is `(chunk, entry)`, with `(chunks, 0)` past the last.
    fn span(&self, s: (usize, usize), e: (usize, usize)) -> Range<'_, K, V> {
        let empty: &[(K, V)] = &[];
        let none: &[Chunk<K, V>] = &[];
        if s >= e {
            return Range { front: empty.iter(), mid: none.iter(), back: empty.iter() };
        }
        if s.0 == e.0 {
            return Range { front: self.chunks[s.0][s.1..e.1].iter(), mid: none.iter(), back: empty.iter() };
        }
        let back = if e.0 < self.chunks.len() { &self.chunks[e.0][..e.1] } else { empty };
        Range { front: self.chunks[s.0][s.1..].iter(), mid: self.chunks[s.0 + 1..e.0].iter(), back: back.iter() }
    }

    /// How many chunks the map is cut into.
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// How many of this map's chunks `other` holds too, unwritten by either
    /// since one was cloned from the other: what a clone still shares.
    pub fn shared_chunks(&self, other: &Self) -> usize {
        let theirs: std::collections::BTreeSet<*const u8> =
            other.chunks.iter().map(|c| Arc::as_ptr(c).cast::<u8>()).collect();
        self.chunks
            .iter()
            .filter(|c| theirs.contains(&Arc::as_ptr(c).cast::<u8>()))
            .count()
    }
}

impl<K: Ord, V, const B: usize> ChunkMap<K, V, B> {
    /// The chunk `key` belongs in: the last whose first key is at or below
    /// it, or the first.
    #[inline]
    fn locate<Q>(&self, key: &Q) -> usize
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        // A plain binary search: the directory's upper levels are the same
        // few keys for every search and stay in the cache.
        self.lows.partition_point(|lo| lo.borrow() <= key).saturating_sub(1)
    }

    /// Where `key` is held, if it is.
    #[inline]
    fn find<Q>(&self, key: &Q) -> Option<(usize, usize)>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        if self.chunks.is_empty() {
            return None;
        }
        let i = self.locate(key);
        let c = &self.chunks[i];
        let j = c.partition_point(|(k, _)| k.borrow() < key);
        (j < c.len() && c[j].0.borrow() == key).then_some((i, j))
    }

    /// The position of the first entry above `key` (`past`) or at or above it.
    #[inline]
    fn seek<Q>(&self, key: &Q, past: bool) -> (usize, usize)
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        if self.chunks.is_empty() {
            return (0, 0);
        }
        let i = self.locate(key);
        let c = &self.chunks[i];
        let j = if past {
            c.partition_point(|(k, _)| k.borrow() <= key)
        } else {
            c.partition_point(|(k, _)| k.borrow() < key)
        };
        if j == c.len() {
            (i + 1, 0)
        } else {
            (i, j)
        }
    }

    /// [`seek`](Self::seek), for a key at or past what the position `from`
    /// holds: the end of a range, from its start. A short range ends in the
    /// chunk it starts in, so that chunk is searched first, in steps doubling
    /// from `from` (reading only the entries near the start), and the
    /// directory only if the end lies past it.
    fn seek_from<Q>(&self, from: (usize, usize), key: &Q, past: bool) -> (usize, usize)
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        let beyond = |k: &K| if past { k.borrow() > key } else { k.borrow() >= key };
        let (i, mut lo) = from;
        let Some(c) = self.chunks.get(i) else {
            return self.seek(key, past);
        };
        // Every entry before `lo` is short of the end: each is short of the
        // start, which the end is not short of.
        let n = c.len();
        let (mut hi, mut step) = (lo, 1);
        while hi < n && !beyond(&c[hi].0) {
            lo = hi + 1;
            hi += step;
            step *= 2;
        }
        if hi >= n {
            if lo >= n || !beyond(&c[n - 1].0) {
                return self.seek(key, past);
            }
            hi = n - 1;
        }
        (i, lo + c[lo..=hi].partition_point(|(k, _)| !beyond(k)))
    }

    #[inline]
    pub fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.find(key).map(|(i, j)| &self.chunks[i][j].1)
    }

    pub fn get_key_value<Q>(&self, key: &Q) -> Option<(&K, &V)>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.find(key).map(|(i, j)| {
            let (k, v) = &self.chunks[i][j];
            (k, v)
        })
    }

    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.find(key).is_some()
    }

    pub fn first_key_value(&self) -> Option<(&K, &V)> {
        self.chunks.first().and_then(|c| c.first()).map(|(k, v)| (k, v))
    }

    pub fn last_key_value(&self) -> Option<(&K, &V)> {
        self.chunks.last().and_then(|c| c.last()).map(|(k, v)| (k, v))
    }

    /// The entries whose keys lie in `range`, in key order.
    ///
    /// # Panics
    ///
    /// Where `BTreeMap::range` does: if the map holds an entry and the start
    /// is past the end, or the two are equal and both excluded. An empty map
    /// answers nothing whatever the bounds. `BTreeMap` answers so only if it
    /// never held an entry, and panics if it held some and lost them (it
    /// keeps its root): its answer depends on its history, this map's on its
    /// entries alone.
    pub fn range<Q, R>(&self, range: R) -> Range<'_, K, V>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
        R: RangeBounds<Q>,
    {
        if self.chunks.is_empty() {
            return self.span((0, 0), (0, 0));
        }
        let (lo, hi) = (range.start_bound(), range.end_bound());
        match (lo, hi) {
            (Bound::Excluded(s), Bound::Excluded(e)) if s == e => {
                panic!("range start and end are equal and excluded in ChunkMap")
            }
            (Bound::Included(s) | Bound::Excluded(s), Bound::Included(e) | Bound::Excluded(e)) if s > e => {
                panic!("range start is greater than range end in ChunkMap")
            }
            _ => {}
        }
        let start = match lo {
            Bound::Unbounded => (0, 0),
            Bound::Included(k) => self.seek(k, false),
            Bound::Excluded(k) => self.seek(k, true),
        };
        let end = match hi {
            Bound::Unbounded => (self.chunks.len(), 0),
            Bound::Included(k) => self.seek_from(start, k, true),
            Bound::Excluded(k) => self.seek_from(start, k, false),
        };
        self.span(start, end)
    }

    /// Checks every property the map keeps: the chunks in order and none
    /// empty or past `2 × B`, each first key recorded, the length summed.
    /// For tests; linear in the map.
    #[doc(hidden)]
    pub fn check_invariants(&self) -> Result<(), String> {
        if self.lows.len() != self.chunks.len() {
            return Err(format!("{} first keys for {} chunks", self.lows.len(), self.chunks.len()));
        }
        let mut total = 0;
        let mut prev: Option<&K> = None;
        for (i, c) in self.chunks.iter().enumerate() {
            if c.is_empty() {
                return Err(format!("chunk {i} is empty"));
            }
            if c.len() > Self::MAX {
                return Err(format!("chunk {i} holds {} entries, past {}", c.len(), Self::MAX));
            }
            if self.lows[i] != c[0].0 {
                return Err(format!("chunk {i}'s first key is not the one recorded"));
            }
            for (k, _) in c.iter() {
                if prev.is_some_and(|p| p >= k) {
                    return Err(format!("chunk {i} breaks the order"));
                }
                prev = Some(k);
            }
            total += c.len();
        }
        if total != self.len {
            return Err(format!("{total} entries counted, {} recorded", self.len));
        }
        Ok(())
    }
}

impl<K: Ord + Clone, V: Clone, const B: usize> ChunkMap<K, V, B> {
    /// A map of entries already in strictly increasing key order, cut into
    /// chunks of `B`.
    fn from_sorted(entries: Vec<(K, V)>) -> Self {
        let len = entries.len();
        let mut lows = Vec::with_capacity(len.div_ceil(B));
        let mut chunks = Vec::with_capacity(len.div_ceil(B));
        let mut it = entries.into_iter().peekable();
        while it.peek().is_some() {
            let c: Vec<(K, V)> = it.by_ref().take(B).collect();
            lows.push(c[0].0.clone());
            chunks.push(Arc::from(c));
        }
        ChunkMap { lows, chunks, len }
    }

    /// Inserts `value` at `key`, returning the value it replaces. The key
    /// already held is kept, as `BTreeMap::insert` keeps it.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        if self.chunks.is_empty() {
            self.lows.push(key.clone());
            self.chunks.push(Arc::from(vec![(key, value)]));
            self.len = 1;
            return None;
        }
        let i = self.locate(&key);
        let j = self.chunks[i].partition_point(|(k, _)| *k < key);
        if self.chunks[i].get(j).is_some_and(|(k, _)| *k == key) {
            return Some(std::mem::replace(&mut unique(&mut self.chunks[i])[j].1, value));
        }
        let c = &self.chunks[i];
        let mut v = Vec::with_capacity(c.len() + 1);
        v.extend_from_slice(&c[..j]);
        v.push((key, value));
        v.extend_from_slice(&c[j..]);
        if j == 0 {
            self.lows[i] = v[0].0.clone();
        }
        self.len += 1;
        if v.len() > Self::MAX {
            let right = v.split_off(v.len() / 2);
            self.lows.insert(i + 1, right[0].0.clone());
            self.chunks.insert(i + 1, Arc::from(right));
        }
        self.chunks[i] = Arc::from(v);
        None
    }

    /// Merges chunk `i`, short, into a neighbour, where the two fit in one.
    fn merge(&mut self, i: usize) {
        let (a, b) = if i + 1 < self.chunks.len() {
            (i, i + 1)
        } else if i > 0 {
            (i - 1, i)
        } else {
            return;
        };
        if self.chunks[a].len() + self.chunks[b].len() > Self::MAX {
            return;
        }
        let mut v = Vec::with_capacity(self.chunks[a].len() + self.chunks[b].len());
        v.extend_from_slice(&self.chunks[a]);
        v.extend_from_slice(&self.chunks[b]);
        self.lows.remove(b);
        self.chunks.remove(b);
        self.chunks[a] = Arc::from(v);
    }

    /// Takes the entry at `(i, j)` out of the map.
    fn take_at(&mut self, i: usize, j: usize) -> (K, V) {
        let c = &self.chunks[i];
        let entry = c[j].clone();
        self.len -= 1;
        if c.len() == 1 {
            self.chunks.remove(i);
            self.lows.remove(i);
            return entry;
        }
        let mut v = Vec::with_capacity(c.len() - 1);
        v.extend_from_slice(&c[..j]);
        v.extend_from_slice(&c[j + 1..]);
        if j == 0 {
            self.lows[i] = v[0].0.clone();
        }
        let short = v.len() < Self::MIN;
        self.chunks[i] = Arc::from(v);
        if short {
            self.merge(i);
        }
        entry
    }

    pub fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.remove_entry(key).map(|(_, v)| v)
    }

    pub fn remove_entry<Q>(&mut self, key: &Q) -> Option<(K, V)>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        let (i, j) = self.find(key)?;
        Some(self.take_at(i, j))
    }

    pub fn pop_first(&mut self) -> Option<(K, V)> {
        if self.chunks.is_empty() {
            return None;
        }
        Some(self.take_at(0, 0))
    }

    pub fn pop_last(&mut self) -> Option<(K, V)> {
        let i = self.chunks.len().checked_sub(1)?;
        let j = self.chunks[i].len() - 1;
        Some(self.take_at(i, j))
    }

    /// The value at `key`, to write: its chunk is copied first if another
    /// map shares it.
    pub fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        let (i, j) = self.find(key)?;
        Some(&mut unique(&mut self.chunks[i])[j].1)
    }

    pub fn entry(&mut self, key: K) -> Entry<'_, K, V, B> {
        match self.find(&key) {
            Some((chunk, at)) => Entry::Occupied(OccupiedEntry { map: self, chunk, at }),
            None => Entry::Vacant(VacantEntry { map: self, key }),
        }
    }

    /// Every entry, its value to write. **Every chunk the iteration reaches
    /// is copied if shared**, written or not: a pass that writes few entries
    /// takes [`update_where`](Self::update_where), which copies only the
    /// chunks it writes.
    pub fn iter_mut(&mut self) -> IterMut<'_, K, V> {
        let empty: &mut [(K, V)] = &mut [];
        let empty_back: &mut [(K, V)] = &mut [];
        IterMut { front: empty.iter_mut(), mid: self.chunks.iter_mut(), back: empty_back.iter_mut(), left: self.len }
    }

    /// Every value, to write; see [`iter_mut`](Self::iter_mut).
    pub fn values_mut(&mut self) -> ValuesMut<'_, K, V> {
        ValuesMut(self.iter_mut())
    }

    /// Writes `write` into every entry `wants` names, in key order, copying
    /// only the chunks that hold one: a pass over every entry that leaves
    /// most of them as they stand goes on sharing what it did not write.
    /// `wants` is asked of an entry before and again as it is written, and
    /// must answer the same.
    pub fn update_where(&mut self, mut wants: impl FnMut(&K, &V) -> bool, mut write: impl FnMut(&K, &mut V)) {
        for c in &mut self.chunks {
            if !c.iter().any(|(k, v)| wants(k, v)) {
                continue;
            }
            for (k, v) in unique(c).iter_mut() {
                if wants(k, v) {
                    write(k, v);
                }
            }
        }
    }

    /// Keeps the entries `keep` answers true for, in key order, each value
    /// to write as `BTreeMap::retain` hands it. A whole pass: every chunk is
    /// copied if shared, and the map is cut again.
    pub fn retain<F: FnMut(&K, &mut V) -> bool>(&mut self, mut keep: F) {
        // Each chunk filtered: `keep` may write the value, so every chunk is
        // taken to write, which copies one still shared; a chunk that keeps
        // every entry stays as it is, and one that loses some is written
        // afresh. The empty ones are dropped, and a small one joined to the
        // one before it where the two fit in one.
        let old = std::mem::take(&mut self.chunks);
        self.lows.clear();
        self.len = 0;
        for mut c in old {
            let marks: Vec<bool> = unique(&mut c).iter_mut().map(|(k, v)| keep(k, v)).collect();
            let kept = marks.iter().filter(|&&m| m).count();
            if kept == 0 {
                continue;
            }
            if kept < c.len() {
                c = c.iter().zip(&marks).filter(|(_, &m)| m).map(|(e, _)| e.clone()).collect();
            }
            self.len += kept;
            if let Some(last) = self.chunks.last_mut() {
                if (last.len() < Self::MIN || c.len() < Self::MIN) && last.len() + c.len() <= Self::MAX {
                    let mut v = Vec::with_capacity(last.len() + c.len());
                    v.extend_from_slice(last);
                    v.extend_from_slice(&c);
                    *last = Arc::from(v);
                    continue;
                }
            }
            self.lows.push(c[0].0.clone());
            self.chunks.push(c);
        }
    }
}

impl<K, V, const B: usize> Default for ChunkMap<K, V, B> {
    fn default() -> Self {
        Self::new()
    }
}

/// A pointer per chunk: the entries are shared until one side writes them.
impl<K: Clone, V, const B: usize> Clone for ChunkMap<K, V, B> {
    fn clone(&self) -> Self {
        ChunkMap { lows: self.lows.clone(), chunks: self.chunks.clone(), len: self.len }
    }
}

/// Equal when they hold the same entries, wherever each is cut.
impl<K: PartialEq, V: PartialEq, const B: usize> PartialEq for ChunkMap<K, V, B> {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.iter().eq(other.iter())
    }
}

impl<K: Eq, V: Eq, const B: usize> Eq for ChunkMap<K, V, B> {}

impl<K: fmt::Debug, V: fmt::Debug, const B: usize> fmt::Debug for ChunkMap<K, V, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl<K, Q, V, const B: usize> Index<&Q> for ChunkMap<K, V, B>
where
    K: Ord + Borrow<Q>,
    Q: Ord + ?Sized,
{
    type Output = V;

    /// # Panics
    ///
    /// If the key is not in the map, as `BTreeMap`'s index does.
    fn index(&self, key: &Q) -> &V {
        self.get(key).expect("no entry found for key")
    }
}

/// Equal keys keep the last value, as `BTreeMap`'s does.
impl<K: Ord + Clone, V: Clone, const B: usize> FromIterator<(K, V)> for ChunkMap<K, V, B> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let mut entries: Vec<(K, V)> = iter.into_iter().collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let mut out: Vec<(K, V)> = Vec::with_capacity(entries.len());
        for e in entries {
            match out.last_mut() {
                Some(last) if last.0 == e.0 => *last = e,
                _ => out.push(e),
            }
        }
        Self::from_sorted(out)
    }
}

impl<K: Ord + Clone, V: Clone, const B: usize> Extend<(K, V)> for ChunkMap<K, V, B> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
}

impl<K: Ord + Clone, V: Clone, const B: usize> From<std::collections::BTreeMap<K, V>> for ChunkMap<K, V, B> {
    fn from(map: std::collections::BTreeMap<K, V>) -> Self {
        Self::from_sorted(map.into_iter().collect())
    }
}

impl<K: Ord + Clone, V: Clone, const B: usize, const N: usize> From<[(K, V); N]> for ChunkMap<K, V, B> {
    fn from(entries: [(K, V); N]) -> Self {
        entries.into_iter().collect()
    }
}

impl<'a, K, V, const B: usize> IntoIterator for &'a ChunkMap<K, V, B> {
    type Item = (&'a K, &'a V);
    type IntoIter = Iter<'a, K, V>;
    fn into_iter(self) -> Iter<'a, K, V> {
        self.iter()
    }
}

impl<'a, K: Ord + Clone, V: Clone, const B: usize> IntoIterator for &'a mut ChunkMap<K, V, B> {
    type Item = (&'a K, &'a mut V);
    type IntoIter = IterMut<'a, K, V>;
    fn into_iter(self) -> IterMut<'a, K, V> {
        self.iter_mut()
    }
}

/// The entries, in key order, cloned out of their chunks.
impl<K: Clone, V: Clone, const B: usize> IntoIterator for ChunkMap<K, V, B> {
    type Item = (K, V);
    type IntoIter = std::vec::IntoIter<(K, V)>;
    fn into_iter(self) -> Self::IntoIter {
        let mut all = Vec::with_capacity(self.len);
        for c in &self.chunks {
            all.extend_from_slice(c);
        }
        all.into_iter()
    }
}

/// A map of `len` entries in key order: the bytes `BTreeMap` writes.
impl<K: Serialize, V: Serialize, const B: usize> Serialize for ChunkMap<K, V, B> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.len))?;
        for c in &self.chunks {
            for (k, v) in c.iter() {
                map.serialize_entry(k, v)?;
            }
        }
        map.end()
    }
}

/// Reads what `BTreeMap` reads: entries in any order, equal keys keeping the
/// last value. Entries in strictly increasing order, as every map this type
/// or `BTreeMap` wrote, are cut without a sort.
impl<'de, K, V, const B: usize> Deserialize<'de> for ChunkMap<K, V, B>
where
    K: Ord + Clone + Deserialize<'de>,
    V: Clone + Deserialize<'de>,
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Read<K, V, const B: usize>(PhantomData<(K, V)>);
        impl<'de, K, V, const B: usize> Visitor<'de> for Read<K, V, B>
        where
            K: Ord + Clone + Deserialize<'de>,
            V: Clone + Deserialize<'de>,
        {
            type Value = ChunkMap<K, V, B>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a map")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
                // A length the bytes claim is not believed past a bound: the
                // entries themselves are.
                let mut entries: Vec<(K, V)> = Vec::with_capacity(access.size_hint().unwrap_or(0).min(4096));
                let mut sorted = true;
                while let Some((k, v)) = access.next_entry::<K, V>()? {
                    if entries.last().is_some_and(|(last, _)| *last >= k) {
                        sorted = false;
                    }
                    entries.push((k, v));
                }
                Ok(if sorted { ChunkMap::from_sorted(entries) } else { entries.into_iter().collect() })
            }
        }
        deserializer.deserialize_map(Read::<K, V, B>(PhantomData))
    }
}

/// The entries of a span of the map, in key order; see [`ChunkMap::range`].
pub struct Range<'a, K, V> {
    front: std::slice::Iter<'a, (K, V)>,
    mid: std::slice::Iter<'a, Chunk<K, V>>,
    back: std::slice::Iter<'a, (K, V)>,
}

impl<K, V> Clone for Range<'_, K, V> {
    fn clone(&self) -> Self {
        Range { front: self.front.clone(), mid: self.mid.clone(), back: self.back.clone() }
    }
}

impl<'a, K, V> Iterator for Range<'a, K, V> {
    type Item = (&'a K, &'a V);

    fn last(mut self) -> Option<Self::Item> {
        self.next_back()
    }

    fn min(mut self) -> Option<Self::Item>
    where
        Self::Item: Ord,
    {
        self.next()
    }

    fn max(mut self) -> Option<Self::Item>
    where
        Self::Item: Ord,
    {
        self.next_back()
    }

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some((k, v)) = self.front.next() {
                return Some((k, v));
            }
            match self.mid.next() {
                Some(c) => self.front = c.iter(),
                None => return self.back.next().map(|(k, v)| (k, v)),
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let ends = self.front.len() + self.back.len();
        if self.mid.len() == 0 {
            (ends, Some(ends))
        } else {
            (ends, None)
        }
    }
}

impl<K, V> DoubleEndedIterator for Range<'_, K, V> {
    fn next_back(&mut self) -> Option<Self::Item> {
        loop {
            if let Some((k, v)) = self.back.next_back() {
                return Some((k, v));
            }
            match self.mid.next_back() {
                Some(c) => self.back = c.iter(),
                None => return self.front.next_back().map(|(k, v)| (k, v)),
            }
        }
    }
}

impl<K, V> FusedIterator for Range<'_, K, V> {}

/// Every entry of the map, in key order; see [`ChunkMap::iter`].
pub struct Iter<'a, K, V> {
    range: Range<'a, K, V>,
    left: usize,
}

impl<K, V> Clone for Iter<'_, K, V> {
    fn clone(&self) -> Self {
        Iter { range: self.range.clone(), left: self.left }
    }
}

impl<'a, K, V> Iterator for Iter<'a, K, V> {
    type Item = (&'a K, &'a V);

    fn last(mut self) -> Option<Self::Item> {
        self.next_back()
    }

    fn min(mut self) -> Option<Self::Item>
    where
        Self::Item: Ord,
    {
        self.next()
    }

    fn max(mut self) -> Option<Self::Item>
    where
        Self::Item: Ord,
    {
        self.next_back()
    }

    fn next(&mut self) -> Option<Self::Item> {
        let e = self.range.next()?;
        self.left -= 1;
        Some(e)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl<K, V> DoubleEndedIterator for Iter<'_, K, V> {
    fn next_back(&mut self) -> Option<Self::Item> {
        let e = self.range.next_back()?;
        self.left -= 1;
        Some(e)
    }
}

impl<K, V> ExactSizeIterator for Iter<'_, K, V> {}
impl<K, V> FusedIterator for Iter<'_, K, V> {}

/// The keys of the map, in order.
pub struct Keys<'a, K, V>(Iter<'a, K, V>);

impl<K, V> Clone for Keys<'_, K, V> {
    fn clone(&self) -> Self {
        Keys(self.0.clone())
    }
}

impl<'a, K, V> Iterator for Keys<'a, K, V> {
    type Item = &'a K;

    fn last(mut self) -> Option<Self::Item> {
        self.next_back()
    }

    fn min(mut self) -> Option<Self::Item>
    where
        Self::Item: Ord,
    {
        self.next()
    }

    fn max(mut self) -> Option<Self::Item>
    where
        Self::Item: Ord,
    {
        self.next_back()
    }
    fn next(&mut self) -> Option<&'a K> {
        self.0.next().map(|(k, _)| k)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl<K, V> DoubleEndedIterator for Keys<'_, K, V> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.0.next_back().map(|(k, _)| k)
    }
}

impl<K, V> ExactSizeIterator for Keys<'_, K, V> {}
impl<K, V> FusedIterator for Keys<'_, K, V> {}

/// The values of the map, in key order.
pub struct Values<'a, K, V>(Iter<'a, K, V>);

impl<K, V> Clone for Values<'_, K, V> {
    fn clone(&self) -> Self {
        Values(self.0.clone())
    }
}

impl<'a, K, V> Iterator for Values<'a, K, V> {
    type Item = &'a V;

    fn last(mut self) -> Option<Self::Item> {
        self.next_back()
    }
    fn next(&mut self) -> Option<&'a V> {
        self.0.next().map(|(_, v)| v)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl<K, V> DoubleEndedIterator for Values<'_, K, V> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.0.next_back().map(|(_, v)| v)
    }
}

impl<K, V> ExactSizeIterator for Values<'_, K, V> {}
impl<K, V> FusedIterator for Values<'_, K, V> {}

/// Every entry, its value to write; see [`ChunkMap::iter_mut`].
pub struct IterMut<'a, K, V> {
    front: std::slice::IterMut<'a, (K, V)>,
    mid: std::slice::IterMut<'a, Chunk<K, V>>,
    back: std::slice::IterMut<'a, (K, V)>,
    left: usize,
}

impl<'a, K: Clone, V: Clone> Iterator for IterMut<'a, K, V> {
    type Item = (&'a K, &'a mut V);

    fn last(mut self) -> Option<Self::Item> {
        self.next_back()
    }

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some((k, v)) = self.front.next() {
                self.left -= 1;
                return Some((&*k, v));
            }
            match self.mid.next() {
                Some(c) => self.front = unique(c).iter_mut(),
                None => {
                    let (k, v) = self.back.next()?;
                    self.left -= 1;
                    return Some((&*k, v));
                }
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl<K: Clone, V: Clone> DoubleEndedIterator for IterMut<'_, K, V> {
    fn next_back(&mut self) -> Option<Self::Item> {
        loop {
            if let Some((k, v)) = self.back.next_back() {
                self.left -= 1;
                return Some((&*k, v));
            }
            match self.mid.next_back() {
                Some(c) => self.back = unique(c).iter_mut(),
                None => {
                    let (k, v) = self.front.next_back()?;
                    self.left -= 1;
                    return Some((&*k, v));
                }
            }
        }
    }
}

impl<K: Clone, V: Clone> ExactSizeIterator for IterMut<'_, K, V> {}
impl<K: Clone, V: Clone> FusedIterator for IterMut<'_, K, V> {}

/// Every value, to write; see [`ChunkMap::values_mut`].
pub struct ValuesMut<'a, K, V>(IterMut<'a, K, V>);

impl<'a, K: Clone, V: Clone> Iterator for ValuesMut<'a, K, V> {
    type Item = &'a mut V;

    fn last(mut self) -> Option<Self::Item> {
        self.next_back()
    }
    fn next(&mut self) -> Option<&'a mut V> {
        self.0.next().map(|(_, v)| v)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl<K: Clone, V: Clone> DoubleEndedIterator for ValuesMut<'_, K, V> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.0.next_back().map(|(_, v)| v)
    }
}

impl<K: Clone, V: Clone> ExactSizeIterator for ValuesMut<'_, K, V> {}
impl<K: Clone, V: Clone> FusedIterator for ValuesMut<'_, K, V> {}

/// A place in the map for one key, held or not; see [`ChunkMap::entry`].
pub enum Entry<'a, K, V, const B: usize = DEFAULT_CHUNK> {
    Vacant(VacantEntry<'a, K, V, B>),
    Occupied(OccupiedEntry<'a, K, V, B>),
}

/// A key the map does not hold.
pub struct VacantEntry<'a, K, V, const B: usize = DEFAULT_CHUNK> {
    map: &'a mut ChunkMap<K, V, B>,
    key: K,
}

/// A key the map holds, at a known place.
pub struct OccupiedEntry<'a, K, V, const B: usize = DEFAULT_CHUNK> {
    map: &'a mut ChunkMap<K, V, B>,
    chunk: usize,
    at: usize,
}

impl<'a, K: Ord + Clone, V: Clone, const B: usize> Entry<'a, K, V, B> {
    pub fn key(&self) -> &K {
        match self {
            Entry::Vacant(e) => e.key(),
            Entry::Occupied(e) => e.key(),
        }
    }

    pub fn or_insert(self, default: V) -> &'a mut V {
        match self {
            Entry::Vacant(e) => e.insert(default),
            Entry::Occupied(e) => e.into_mut(),
        }
    }

    pub fn or_insert_with<F: FnOnce() -> V>(self, default: F) -> &'a mut V {
        match self {
            Entry::Vacant(e) => e.insert(default()),
            Entry::Occupied(e) => e.into_mut(),
        }
    }

    pub fn or_insert_with_key<F: FnOnce(&K) -> V>(self, default: F) -> &'a mut V {
        match self {
            Entry::Vacant(e) => {
                let v = default(&e.key);
                e.insert(v)
            }
            Entry::Occupied(e) => e.into_mut(),
        }
    }

    pub fn and_modify<F: FnOnce(&mut V)>(self, f: F) -> Self {
        match self {
            Entry::Occupied(mut e) => {
                f(e.get_mut());
                Entry::Occupied(e)
            }
            vacant => vacant,
        }
    }
}

impl<'a, K: Ord + Clone, V: Clone + Default, const B: usize> Entry<'a, K, V, B> {
    pub fn or_default(self) -> &'a mut V {
        self.or_insert_with(V::default)
    }
}

impl<'a, K: Ord + Clone, V: Clone, const B: usize> VacantEntry<'a, K, V, B> {
    pub fn key(&self) -> &K {
        &self.key
    }

    pub fn into_key(self) -> K {
        self.key
    }

    /// Inserts `value` at the entry's key and hands it back to write.
    pub fn insert(self, value: V) -> &'a mut V {
        let key = self.key.clone();
        self.map.insert(self.key, value);
        self.map.get_mut(&key).expect("an entry just inserted is held")
    }
}

impl<'a, K: Ord + Clone, V: Clone, const B: usize> OccupiedEntry<'a, K, V, B> {
    pub fn key(&self) -> &K {
        &self.map.chunks[self.chunk][self.at].0
    }

    pub fn get(&self) -> &V {
        &self.map.chunks[self.chunk][self.at].1
    }

    /// The value, to write: its chunk is copied first if shared.
    pub fn get_mut(&mut self) -> &mut V {
        &mut unique(&mut self.map.chunks[self.chunk])[self.at].1
    }

    pub fn into_mut(self) -> &'a mut V {
        &mut unique(&mut self.map.chunks[self.chunk])[self.at].1
    }

    pub fn insert(&mut self, value: V) -> V {
        std::mem::replace(self.get_mut(), value)
    }

    pub fn remove(self) -> V {
        self.remove_entry().1
    }

    pub fn remove_entry(self) -> (K, V) {
        self.map.take_at(self.chunk, self.at)
    }
}

/// What an iterator has left to read, as `BTreeMap`'s iterators show it.
impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for Range<'_, K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for Iter<'_, K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

impl<K: fmt::Debug, V> fmt::Debug for Keys<'_, K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

impl<K, V: fmt::Debug> fmt::Debug for Values<'_, K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}
