//! **The cover index**: every account's breadth-first level from the seed
//! members with room, kept beside the ledger, so a cover search finds the
//! routes into its buyer without building the ledger.
//!
//! Two levels an account, each exactly what the whole search's breadth-first
//! pass gives it on one residual:
//!
//! - **forward** (`R1`), the residual the whole search's first phase reads: a
//!   seed arc `source -> s` where `seed - committed > 0`, a stake arc `c -> d`
//!   where `stake - reserved > 0`;
//! - **pooled** (`R2`), the residual its second phase reads once the pool's
//!   reverse arcs are opened (`Network::search_all`): the forward residual
//!   plus `d -> c` wherever the pool carries flow on `(c, d)`.
//!
//! Neither depends on the buyer, for every buyer that declares no seed: the
//! one arc a network leaves out for its target, the target's own seed arc
//! (the credit reading's exclusion), it does not have. So one index serves
//! every pooled reservation and every cover reading of such a buyer; a seed
//! member's own search, which leaves its own seed arc out, stays today's.
//!
//! **A cost and never a rule**, as the ball is ([`Network::ball`]): a guided
//! search answers what the whole search answers, arc for arc, or declines
//! and today's search answers. What it needs that the ball does not is that
//! every level is EXACT, so the index is kept by an exact relabel after every
//! write ([`CoverIndex::apply`]), dropped by its keeper wherever a write was
//! not heard, and held to its local certificate by the audit
//! ([`CoverIndex::certify_whole`], [`CoverIndex::certify_at`]).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};

use super::network::{Graph, Network, UNBOUNDED};
use super::pooled::{may_reroute, restore, withdraw, Shift};
use super::queries::{cut_cannot_carry, value_limit};
use super::{Backers, Committed, Edges, Load, PoolMut, Reservations, SeedMembers};

/// The level of an account no seed member with room reaches.
pub const UNREACHED: u32 = u32::MAX;

/// **What one relabel, or one guided search, may read before it gives up**:
/// a sixteenth of what a pass over the whole residual reads (its stakes and
/// its id space), as the region walk and the ball stop at a sixteenth of the
/// whole build (`network::DENSE_REGION`), and never less than
/// [`RELABEL_FLOOR`]. A relabel that would read more is the index dropped
/// (its keeper rebuilds it later); a guided search that would is declined,
/// and today's search answers: identical results either way, so the bound
/// is a cost and never a rule. What it bounds is the waste on the worst
/// case: an event that flips the reachability of a whole region (the last
/// free route out of an exhausted town, a bridge to a satellite) relabels
/// that region, which measured 9,446 to 9,482 of 9,900 accounts and 75,000
/// to 229,000 arcs per release and per purchase in an exhausted town of
/// 10,000; the ordinary event of a town whose seed room is spread relabels
/// 6 to 25 accounts and reads at most 2,900 arcs, at 100,000 and at a
/// million accounts alike (read on the index's prototype, whose harness the
/// tree does not keep).
pub const RELABEL_SHARE: usize = 16;

/// The least a relabel may read whatever the ledger's size: on a small
/// ledger a sixteenth is a handful of stakes, and no relabel would finish.
/// The same floor the ball's walk has (`network::BALL_FLOOR_READS`).
pub const RELABEL_FLOOR: usize = 4_096;

/// The reads a relabel or a guided search may spend on a ledger of `edges`
/// stakes and `n` ids ([`RELABEL_SHARE`]).
pub fn read_budget(edges: usize, n: usize) -> usize {
    (edges.saturating_add(n) / RELABEL_SHARE).max(RELABEL_FLOOR)
}

/// The maps a level reads, and the graph's debtor-side index, which finds
/// an account's in-arcs.
#[derive(Clone, Copy)]
pub struct Maps<'a> {
    pub edges: &'a Edges,
    pub backers: &'a Backers,
    /// The TOTAL held: every forward reading subtracts it.
    pub reserved: &'a Reservations,
    pub committed: &'a Committed,
    /// The pool's arcs: the reverse residual of `R2`.
    pub pool: &'a Reservations,
    /// The seed members as new cover reads them, ascending.
    pub seeds: &'a SeedMembers,
}

impl<'a> Maps<'a> {
    /// `None` where the graph keeps no debtor-side index, or the seed members
    /// are not in ascending order: no index answers there.
    pub fn new(
        graph: Graph<'a>,
        reserved: &'a Reservations,
        committed: &'a Committed,
        pool: &'a Reservations,
        seeds: &'a SeedMembers,
    ) -> Option<Self> {
        let backers = graph.backers?;
        if !seeds.windows(2).all(|w| w[0].0 < w[1].0) {
            return None;
        }
        Some(Maps { edges: graph.edges, backers, reserved, committed, pool, seeds })
    }

    fn budget(&self, n: usize) -> usize {
        read_budget(self.edges.len(), n)
    }

    #[inline]
    fn fwd(&self, c: usize, d: usize) -> u64 {
        let w = self.edges.get(&(c, d)).copied().unwrap_or(0);
        w.saturating_sub(self.reserved.get(&(c, d)).copied().unwrap_or(0))
    }

    /// Every seed member below `n` and whether its seed arc has room, in
    /// order: one walk of the seeds beside `committed`.
    fn rooms(&self, n: usize) -> Vec<(usize, bool)> {
        let mut out = Vec::with_capacity(self.seeds.len());
        let mut used = self.committed.iter().peekable();
        for &(u, seed) in self.seeds {
            while used.peek().is_some_and(|(&c, _)| c < u) {
                used.next();
            }
            let drawn = match used.peek() {
                Some((&c, &v)) if c == u => v,
                _ => 0,
            };
            if u < n {
                out.push((u, seed > drawn));
            }
        }
        out
    }
}

/// A search's own writes over the maps: each touched stake arc's current
/// `(forward, reverse)` residual, and each touched seed arc's.
#[derive(Default, Clone)]
struct Overlay {
    arcs: BTreeMap<(usize, usize), (u64, u64)>,
    /// `(d, c)` for every key of `arcs`.
    by_head: BTreeSet<(usize, usize)>,
    seed: BTreeMap<usize, u64>,
}

impl Overlay {
    fn set_arc(&mut self, key: (usize, usize), v: (u64, u64)) {
        self.arcs.insert(key, v);
        self.by_head.insert((key.1, key.0));
    }
}

/// The residual a level reads: the maps, the pool's reverse arcs where
/// `reverse` (`R2`), and a search's overlay.
#[derive(Clone, Copy)]
struct Residual<'a> {
    maps: Maps<'a>,
    reverse: bool,
    over: Option<&'a Overlay>,
}

impl<'a> Residual<'a> {
    #[inline]
    fn base_rev(&self, c: usize, d: usize) -> u64 {
        if self.reverse {
            self.maps.pool.get(&(c, d)).copied().unwrap_or(0)
        } else {
            0
        }
    }

    /// `(forward, reverse)` residual of stake `(c, d)`.
    #[inline]
    fn arc(&self, c: usize, d: usize) -> (u64, u64) {
        if let Some(&v) = self.over.and_then(|o| o.arcs.get(&(c, d))) {
            return v;
        }
        (self.maps.fwd(c, d), self.base_rev(c, d))
    }

    /// The seed arc's residual (zero for an account that declares none).
    #[inline]
    fn seed_free(&self, s: usize) -> u64 {
        if let Some(&v) = self.over.and_then(|o| o.seed.get(&s)) {
            return v;
        }
        match self.maps.seeds.binary_search_by_key(&s, |&(u, _)| u) {
            Ok(i) => self.maps.seeds[i]
                .1
                .saturating_sub(self.maps.committed.get(&s).copied().unwrap_or(0)),
            Err(_) => 0,
        }
    }

    /// Every residual arc into `v`: `None` for the source, `Some(x)` for an
    /// account below `n`. A tail may be named twice, which no caller minds.
    fn in_arcs(&self, v: usize, n: usize, reads: &mut usize, mut f: impl FnMut(Option<usize>)) {
        *reads += 1;
        if self.seed_free(v) > 0 {
            f(None);
        }
        if let Some(cs) = self.maps.backers.get(&v) {
            for &c in cs {
                *reads += 1;
                if c != v && c < n && self.arc(c, v).0 > 0 {
                    f(Some(c));
                }
            }
        }
        // Reverse arcs `w -> v` of stakes `(v, w)`.
        if self.reverse {
            for (&(_, w), _) in self.maps.pool.range((v, 0)..=(v, usize::MAX)) {
                *reads += 1;
                if self.over.is_some_and(|o| o.arcs.contains_key(&(v, w))) {
                    continue;
                }
                if w != v && w < n && self.base_rev(v, w) > 0 {
                    f(Some(w));
                }
            }
        }
        if let Some(o) = self.over {
            for (&(_, w), &(_, r)) in o.arcs.range((v, 0)..=(v, usize::MAX)) {
                *reads += 1;
                if r > 0 && w != v && w < n {
                    f(Some(w));
                }
            }
        }
    }

    /// Every residual arc out of `v`, by head.
    fn out_arcs(&self, v: usize, n: usize, reads: &mut usize, mut f: impl FnMut(usize)) {
        *reads += 1;
        let mut held = self.maps.reserved.range((v, 0)..=(v, usize::MAX)).peekable();
        for (&(_, w), &st) in self.maps.edges.range((v, 0)..=(v, usize::MAX)) {
            *reads += 1;
            while held.peek().is_some_and(|(&(_, hw), _)| hw < w) {
                held.next();
            }
            let r = match held.peek() {
                Some((&(_, hw), &r)) if hw == w => r,
                _ => 0,
            };
            let fwd = match self.over.and_then(|o| o.arcs.get(&(v, w))) {
                Some(&(f, _)) => f,
                None => st.saturating_sub(r),
            };
            if fwd > 0 && w != v && w < n {
                f(w);
            }
        }
        // Reverse arcs `v -> c` of stakes `(c, v)`.
        if self.reverse {
            if let Some(cs) = self.maps.backers.get(&v) {
                for &c in cs {
                    *reads += 1;
                    if c != v && c < n && self.arc(c, v).1 > 0 {
                        f(c);
                    }
                }
            }
        } else if let Some(o) = self.over {
            for &(_, c) in o.by_head.range((v, 0)..=(v, usize::MAX)) {
                *reads += 1;
                if c != v && c < n && o.arcs.get(&(c, v)).is_some_and(|&(_, r)| r > 0) {
                    f(c);
                }
            }
        }
    }
}

/// Levels read through a search's own changes, or the index's own.
trait Labels {
    fn at(&self, v: usize) -> u32;
    fn put(&mut self, v: usize, l: u32);
}

impl Labels for Vec<u32> {
    #[inline]
    fn at(&self, v: usize) -> u32 {
        self.as_slice().get(v).copied().unwrap_or(UNREACHED)
    }
    #[inline]
    fn put(&mut self, v: usize, l: u32) {
        if v >= self.len() {
            self.resize(v + 1, UNREACHED);
        }
        self[v] = l;
    }
}

/// An index's levels with a search's relabels on top.
struct Layered<'a> {
    base: &'a [u32],
    top: BTreeMap<usize, u32>,
}

impl Labels for Layered<'_> {
    #[inline]
    fn at(&self, v: usize) -> u32 {
        match self.top.get(&v) {
            Some(&l) => l,
            None => self.base.get(v).copied().unwrap_or(UNREACHED),
        }
    }
    #[inline]
    fn put(&mut self, v: usize, l: u32) {
        self.top.insert(v, l);
    }
}

/// A relabel or a search ran past its budget ([`read_budget`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overflow;

/// **Make `labels` the exact breadth-first levels of `res`**, given that they
/// were exact before the stake arcs `touched` (both directions) and the seed
/// arcs `seeds` changed, spending at most what `budget` has left; the
/// accounts whose level moved go into `moved`.
///
/// 1. **The support pass**, candidates the endpoints of `touched` and
///    `seeds`, taken in increasing OLD level: an account is *affected* when
///    no residual arc reaches it from an unaffected account one level lower
///    (the source, for level 1). An affected account's residual out-neighbours
///    one level higher become candidates.
/// 2. **Tentative levels** for the affected: one more than the least level of
///    an unaffected residual in-neighbour (1 for a seed arc with room), else
///    unreached.
/// 3. **A decrease propagation** by level, seeded with the affected at their
///    tentative levels and with the head of every touched arc that now
///    offers a shorter route; each account taken relaxes its residual out-arcs.
///
/// Every level stays at or above the true distance throughout: an unaffected
/// account keeps a parent one level lower that, by induction on the old
/// level, has a route of its own length; and step 3 only ever lowers a level
/// to one more than a real neighbour's. And none ends above it: on a shortest
/// route to an account left too high, take the first such account; its
/// predecessor is exact, and either it was taken in step 3 (which relaxed the
/// arc), or it kept its old level, in which case the arc is either old (so
/// the old levels already satisfied it, and the account was affected and had
/// a tentative level from it) or touched (so step 3 was seeded with it).
fn relabel<L: Labels>(
    labels: &mut L,
    res: &Residual<'_>,
    n: usize,
    touched: &[(usize, usize)],
    seeds: &[usize],
    budget: &mut usize,
    moved: &mut BTreeSet<usize>,
) -> Result<(), Overflow> {
    let mut reads = 0usize;
    let spend = |reads: &mut usize, budget: &mut usize| -> Result<(), Overflow> {
        if *reads > *budget {
            return Err(Overflow);
        }
        *budget -= *reads;
        *reads = 0;
        Ok(())
    };
    // Support pass, by old level.
    let mut heap: BinaryHeap<Reverse<(u32, usize)>> = BinaryHeap::new();
    let mut decided: BTreeSet<usize> = BTreeSet::new();
    let mut affected: BTreeSet<usize> = BTreeSet::new();
    let candidate = |heap: &mut BinaryHeap<Reverse<(u32, usize)>>, labels: &L, v: usize| {
        let l = labels.at(v);
        if l != UNREACHED && v < n {
            heap.push(Reverse((l, v)));
        }
    };
    for &(c, d) in touched {
        candidate(&mut heap, labels, c);
        candidate(&mut heap, labels, d);
    }
    for &s in seeds {
        candidate(&mut heap, labels, s);
    }
    while let Some(Reverse((l, v))) = heap.pop() {
        if !decided.insert(v) {
            continue;
        }
        let mut supported = false;
        res.in_arcs(v, n, &mut reads, |x| {
            if !supported {
                supported = match x {
                    None => l == 1,
                    Some(x) => labels.at(x) == l - 1 && !affected.contains(&x),
                };
            }
        });
        if !supported {
            affected.insert(v);
            res.out_arcs(v, n, &mut reads, |w| {
                if labels.at(w) == l + 1 && !decided.contains(&w) {
                    heap.push(Reverse((l + 1, w)));
                }
            });
        }
        spend(&mut reads, budget)?;
    }
    // Tentative levels of the affected, from unaffected tails only.
    let mut queue: BinaryHeap<Reverse<(u32, usize)>> = BinaryHeap::new();
    let mut tentative: Vec<(usize, u32)> = Vec::with_capacity(affected.len());
    for &v in &affected {
        let mut best = UNREACHED;
        res.in_arcs(v, n, &mut reads, |x| match x {
            None => best = best.min(1),
            Some(x) if !affected.contains(&x) => {
                let lx = labels.at(x);
                if lx != UNREACHED {
                    best = best.min(lx + 1);
                }
            }
            _ => {}
        });
        tentative.push((v, best));
        spend(&mut reads, budget)?;
    }
    for (v, t) in tentative {
        if labels.at(v) != t {
            moved.insert(v);
            labels.put(v, t);
        }
        if t != UNREACHED {
            queue.push(Reverse((t, v)));
        }
    }
    // The heads of touched arcs that now offer a shorter route.
    let mut offer = |labels: &mut L, queue: &mut BinaryHeap<Reverse<(u32, usize)>>, lx: u32, y: usize| {
        if lx != UNREACHED && y < n && lx + 1 < labels.at(y) {
            moved.insert(y);
            labels.put(y, lx + 1);
            queue.push(Reverse((lx + 1, y)));
        }
    };
    for &(c, d) in touched {
        let (f, r) = res.arc(c, d);
        if f > 0 && c != d && c < n {
            let lc = labels.at(c);
            offer(labels, &mut queue, lc, d);
        }
        if r > 0 && c != d && d < n {
            let ld = labels.at(d);
            offer(labels, &mut queue, ld, c);
        }
    }
    for &s in seeds {
        if res.seed_free(s) > 0 {
            offer(labels, &mut queue, 0, s);
        }
    }
    while let Some(Reverse((l, v))) = queue.pop() {
        if labels.at(v) != l {
            continue;
        }
        let mut lower: Vec<usize> = Vec::new();
        res.out_arcs(v, n, &mut reads, |w| {
            if l + 1 < labels.at(w) {
                lower.push(w);
            }
        });
        for w in lower {
            if l + 1 < labels.at(w) {
                moved.insert(w);
                labels.put(w, l + 1);
                queue.push(Reverse((l + 1, w)));
            }
        }
        spend(&mut reads, budget)?;
    }
    Ok(())
}

/// One residual's levels by a full breadth-first pass: the definition every
/// relabel is held to. `rev_out`, for the pooled residual, names each
/// account's reverse out-arcs (`v -> c` for a pooled `(c, v)`).
fn levels_of(res: &Residual<'_>, n: usize, rev_out: Option<&BTreeMap<usize, Vec<usize>>>) -> Vec<u32> {
    let mut level = vec![UNREACHED; n];
    let mut q = VecDeque::new();
    for &(s, _) in res.maps.seeds {
        if s < n && res.seed_free(s) > 0 && level[s] == UNREACHED {
            level[s] = 1;
            q.push_back(s);
        }
    }
    let forward = Residual { reverse: false, ..*res };
    let mut reads = 0usize;
    while let Some(v) = q.pop_front() {
        let lv = level[v];
        let mut reach = |w: usize| {
            if w < n && level[w] == UNREACHED {
                level[w] = lv + 1;
                q.push_back(w);
            }
        };
        forward.out_arcs(v, n, &mut reads, &mut reach);
        if let Some(rev) = rev_out {
            for &c in rev.get(&v).map(Vec::as_slice).unwrap_or(&[]) {
                if c != v {
                    reach(c);
                }
            }
        }
    }
    level
}

/// What a relabel moved: the accounts whose level changed in either index,
/// and the seed members whose seed arc gained or lost its room.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Moved {
    pub accounts: BTreeSet<usize>,
    pub seeds: BTreeSet<usize>,
}

impl Moved {
    pub fn absorb(&mut self, other: Moved) {
        self.accounts.extend(other.accounts);
        self.seeds.extend(other.seeds);
    }

    pub fn is_empty(&self) -> bool {
        self.accounts.is_empty() && self.seeds.is_empty()
    }
}

/// An account whose level is not the one its residual in-neighbours give it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    /// `"forward"`, `"pooled"`, or `"seed rooms"` for its record of which
    /// seed arcs have room (`account` then `usize::MAX`).
    pub index: &'static str,
    pub account: usize,
    pub level: u32,
    /// What its residual in-neighbours give it.
    pub expected: u32,
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.account == usize::MAX {
            return write!(f, "the cover index's record of which seed arcs have room is not the ledger's");
        }
        let show = |l: u32| if l == UNREACHED { "unreached".to_string() } else { l.to_string() };
        write!(
            f,
            "the cover index's {} level of account {} is {}, its residual in-neighbours give it {}",
            self.index,
            self.account,
            show(self.level),
            show(self.expected)
        )
    }
}

/// An account whose kept levels are not a fresh pass's: `(account, kept,
/// fresh)`, each `(forward, pooled)`.
pub type Difference = (usize, (u32, u32), (u32, u32));

/// What a search moved: `(drawn, each stake arc's signed move, each seed
/// arc's draw)`, in the order a network reads them.
type Moves = (u64, Vec<((usize, usize), i64)>, Vec<(usize, u64)>);

/// **The index**: each account's level over the forward residual and over the
/// pooled one, and which seed arcs had room when the levels were read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CoverIndex {
    forward: Vec<u32>,
    pooled: Vec<u32>,
    rooms: Vec<(usize, bool)>,
}

impl CoverIndex {
    /// Both indices by one full pass each over the maps as they stand, for
    /// ids `0..n`: what a keeper pays to have an index, from nothing.
    pub fn build(maps: &Maps<'_>, n: usize) -> Self {
        let forward = levels_of(&Residual { maps: *maps, reverse: false, over: None }, n, None);
        // The pool's arcs by head, read once: each account's reverse out-arcs.
        let mut rev_out: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (&(c, d), &f) in maps.pool {
            if f > 0 && c < n && d < n {
                rev_out.entry(d).or_default().push(c);
            }
        }
        let pooled = levels_of(&Residual { maps: *maps, reverse: true, over: None }, n, Some(&rev_out));
        CoverIndex { forward, pooled, rooms: maps.rooms(n) }
    }

    /// An account's `(forward, pooled)` levels.
    pub fn levels(&self, v: usize) -> (u32, u32) {
        (self.forward.at(v), self.pooled.at(v))
    }

    /// **The levels after a write**: `arcs` names every stake key whose stake,
    /// reservation or pooled flow may have moved since the levels were last
    /// exact (more is harmless); the seed arcs are compared here. What moved,
    /// or `Overflow` past the budget, which leaves the index unusable: its
    /// keeper drops it.
    pub fn apply(&mut self, maps: &Maps<'_>, n: usize, arcs: &BTreeSet<(usize, usize)>) -> Result<Moved, Overflow> {
        let rooms = maps.rooms(n);
        let mut seeds: BTreeSet<usize> = BTreeSet::new();
        {
            let (mut old, mut new) = (self.rooms.iter().peekable(), rooms.iter().peekable());
            loop {
                match (old.peek(), new.peek()) {
                    (Some(&&(u, a)), Some(&&(v, b))) if u == v => {
                        if a != b {
                            seeds.insert(u);
                        }
                        old.next();
                        new.next();
                    }
                    (Some(&&(u, _)), Some(&&(v, _))) if u < v => {
                        seeds.insert(u);
                        old.next();
                    }
                    (Some(_), Some(&&(v, _))) => {
                        seeds.insert(v);
                        new.next();
                    }
                    (Some(&&(u, _)), None) => {
                        seeds.insert(u);
                        old.next();
                    }
                    (None, Some(&&(v, _))) => {
                        seeds.insert(v);
                        new.next();
                    }
                    (None, None) => break,
                }
            }
        }
        let mut moved = Moved { accounts: BTreeSet::new(), seeds: seeds.clone() };
        if arcs.is_empty() && seeds.is_empty() {
            self.rooms = rooms;
            return Ok(moved);
        }
        let touched: Vec<(usize, usize)> = arcs.iter().copied().collect();
        let seeds: Vec<usize> = seeds.into_iter().collect();
        for (labels, reverse) in [(&mut self.forward, false), (&mut self.pooled, true)] {
            let mut budget = maps.budget(n);
            let res = Residual { maps: *maps, reverse, over: None };
            relabel(labels, &res, n, &touched, &seeds, &mut budget, &mut moved.accounts)?;
        }
        self.rooms = rooms;
        Ok(moved)
    }

    /// Account `v`'s certificate, both levels at once: one read of each of
    /// its residual in-arcs (a stake's residual is the forward and the pooled
    /// residual's alike), its seed arc, and in the pooled residual the
    /// reverse arcs of the pool's flow out of it.
    fn certify_one(&self, maps: &Maps<'_>, n: usize, v: usize) -> Result<(), Fault> {
        let (mut forward, mut pooled) = (UNREACHED, UNREACHED);
        if v < n {
            let res = Residual { maps: *maps, reverse: false, over: None };
            if res.seed_free(v) > 0 {
                (forward, pooled) = (1, 1);
            }
            for &c in maps.backers.get(&v).map(Vec::as_slice).unwrap_or(&[]) {
                if c != v && c < n && maps.fwd(c, v) > 0 {
                    let (f, p) = (self.forward.at(c), self.pooled.at(c));
                    if f != UNREACHED {
                        forward = forward.min(f + 1);
                    }
                    if p != UNREACHED {
                        pooled = pooled.min(p + 1);
                    }
                }
            }
            for (&(_, w), &f) in maps.pool.range((v, 0)..=(v, usize::MAX)) {
                let p = self.pooled.at(w);
                if f > 0 && w != v && w < n && p != UNREACHED {
                    pooled = pooled.min(p + 1);
                }
            }
        }
        Self::compare(v, (self.forward.at(v), self.pooled.at(v)), (forward, pooled))
    }

    fn compare(v: usize, (f, p): (u32, u32), (ef, ep): (u32, u32)) -> Result<(), Fault> {
        if f != ef {
            return Err(Fault { index: "forward", account: v, level: f, expected: ef });
        }
        if p != ep {
            return Err(Fault { index: "pooled", account: v, level: p, expected: ep });
        }
        Ok(())
    }

    /// **The levels' certificate, whole.** Each level is one more than the
    /// least of its residual in-neighbours' (the source's is zero, so a seed
    /// arc with room makes it 1), and unreached where none is reached. A
    /// finite level that satisfies this has a neighbour exactly one lower, so
    /// following those reaches the source in exactly that many arcs: the
    /// level is at least the distance; and along a shortest route the
    /// condition keeps each level at most the distance. So the condition at
    /// every account IS exactness. Read as a rebuild reads: one walk of the
    /// stakes beside their holds, each residual arc offering its tail's levels
    /// to its head, and one of the pool, each pooled arc offering its head's
    /// pooled level to its tail.
    pub fn certify_whole(&self, maps: &Maps<'_>, n: usize) -> Result<(), Fault> {
        let top = n.max(self.forward.len()).max(self.pooled.len());
        let (mut forward, mut pooled) = (vec![UNREACHED; top], vec![UNREACHED; top]);
        let rooms = maps.rooms(n);
        for &(s, room) in &rooms {
            if room {
                (forward[s], pooled[s]) = (1, 1);
            }
        }
        let mut held = maps.reserved.iter().peekable();
        for (&(c, d), &w) in maps.edges {
            while held.peek().is_some_and(|(&k, _)| k < (c, d)) {
                held.next();
            }
            let r = match held.peek() {
                Some((&k, &r)) if k == (c, d) => r,
                _ => 0,
            };
            if w > r && c != d && c < n && d < n {
                let (f, p) = (self.forward.at(c), self.pooled.at(c));
                if f != UNREACHED {
                    forward[d] = forward[d].min(f + 1);
                }
                if p != UNREACHED {
                    pooled[d] = pooled[d].min(p + 1);
                }
            }
        }
        for (&(c, d), &f) in maps.pool {
            let p = self.pooled.at(d);
            if f > 0 && c != d && c < n && d < n && p != UNREACHED {
                pooled[c] = pooled[c].min(p + 1);
            }
        }
        for v in 0..top {
            Self::compare(v, (self.forward.at(v), self.pooled.at(v)), (forward[v], pooled[v]))?;
        }
        if self.rooms != rooms {
            return Err(Fault { index: "seed rooms", account: usize::MAX, level: 0, expected: 0 });
        }
        Ok(())
    }

    /// **The certificate where a block could have broken it**, given the
    /// levels were certified exact before it. An account's condition reads
    /// its own level, the residual of its in-arcs (its seed arc among them)
    /// and its in-neighbours' levels. So it can only change at: an endpoint
    /// of an arc whose stake, reservation or pooled flow moved (`arcs`: a
    /// stake arc's head, and in the pooled residual its tail, whose reverse
    /// in-arc it is); a seed member whose seed arc gained or lost its room;
    /// an account whose level moved; and a residual out-neighbour of one
    /// whose level moved (an arc that stopped being residual is in `arcs`).
    /// Everywhere else every input is the one the last certificate read, so
    /// the condition holds there still, and by the whole check's argument it
    /// holding everywhere is exactness.
    pub fn certify_at(
        &self,
        maps: &Maps<'_>,
        n: usize,
        arcs: &BTreeSet<(usize, usize)>,
        moved: &Moved,
    ) -> Result<(), Fault> {
        let mut at: BTreeSet<usize> = BTreeSet::new();
        for &(c, d) in arcs {
            at.insert(c);
            at.insert(d);
        }
        at.extend(moved.seeds.iter().copied());
        let pooled = Residual { maps: *maps, reverse: true, over: None };
        let mut reads = 0usize;
        for &v in &moved.accounts {
            at.insert(v);
            // The pooled residual's out-arcs include the forward one's.
            pooled.out_arcs(v, n, &mut reads, |w| {
                at.insert(w);
            });
        }
        for v in at {
            self.certify_one(maps, n, v)?;
        }
        if self.rooms != maps.rooms(n) {
            return Err(Fault { index: "seed rooms", account: usize::MAX, level: 0, expected: 0 });
        }
        Ok(())
    }

    /// The first account whose levels differ from a fresh pass: what a probe
    /// holds a kept index to.
    pub fn first_difference(&self, maps: &Maps<'_>, n: usize) -> Option<Difference> {
        let fresh = CoverIndex::build(maps, n);
        let top = n.max(self.forward.len()).max(self.pooled.len());
        (0..top).find_map(|v| {
            let (a, b) = (self.levels(v), fresh.levels(v));
            (a != b).then_some((v, a, b))
        })
    }

    #[doc(hidden)]
    /// For a mutation probe: overwrite one forward level.
    pub fn corrupt_forward(&mut self, v: usize, l: u32) {
        self.forward.put(v, l);
    }
}

/// What a guided search answered: the whole search's answer, or nothing,
/// in which case today's search answers.
#[derive(Debug, PartialEq, Eq)]
pub enum Guided<T> {
    Answered(T),
    /// Past the budget ([`read_budget`]), or a case the index does not
    /// serve. Nothing was written.
    Declined,
}

/// The sink's cut on the current residual: what every arc into `t` carries,
/// as `Network::sink_cut` reads it on the whole network.
fn sink_cut(res: &Residual<'_>, t: usize, n: usize) -> u64 {
    let mut room = 0u64;
    if let Some(cs) = res.maps.backers.get(&t) {
        for &c in cs {
            if c != t && c < n && res.maps.edges.contains_key(&(c, t)) {
                room = room.saturating_add(res.arc(c, t).0);
            }
        }
    }
    for (&(_, d), _) in res.maps.edges.range((t, 0)..=(t, usize::MAX)) {
        if d != t && d < n {
            room = room.saturating_add(res.arc(t, d).1);
        }
    }
    room
}

/// The accounts on a shortest route into `t` at the current levels, found
/// backward from it over residual arcs whose tail is one level lower,
/// ascending. `None` past the budget.
fn routes<L: Labels>(res: &Residual<'_>, labels: &L, t: usize, n: usize, budget: &mut usize) -> Option<Vec<usize>> {
    let mut seen: BTreeSet<usize> = BTreeSet::from([t]);
    let mut stack = vec![t];
    let mut reads = 0usize;
    while let Some(v) = stack.pop() {
        let lv = labels.at(v);
        if lv <= 1 {
            continue;
        }
        let mut add = Vec::new();
        res.in_arcs(v, n, &mut reads, |x| {
            if let Some(x) = x {
                if labels.at(x) == lv - 1 {
                    add.push(x);
                }
            }
        });
        for x in add {
            if seen.insert(x) {
                stack.push(x);
            }
        }
        if reads > *budget {
            return None;
        }
    }
    *budget -= reads;
    Some(seen.into_iter().collect())
}

/// The network over `members` (ascending) at the residual `res` reads, in
/// the whole build's arc order restricted to them: what `Network::assemble`
/// builds, its capacities read through the overlay.
fn assemble(res: &Residual<'_>, members: &[usize], target: usize) -> Network {
    let m = members.len();
    let slot = |id: usize| members.binary_search(&id).ok();
    let mut net = Network::fresh();
    net.src = m;
    net.snk = m + 1;
    for (ci, &c) in members.iter().enumerate() {
        for (&(_, d), _) in res.maps.edges.range((c, 0)..=(c, usize::MAX)) {
            let Some(di) = slot(d) else { continue };
            let (f, r) = res.arc(c, d);
            let arc = net.arc(ci, di, f);
            net.cap[arc ^ 1] = r;
            net.ledger_arc.push(((c, d), arc));
        }
    }
    for &(u, _) in res.maps.seeds {
        if let Some(ui) = slot(u) {
            if u != target {
                let arc = net.arc(net.src, ui, res.seed_free(u));
                net.seed_arc.push((u, arc));
            }
        }
    }
    if let Some(ti) = slot(target) {
        net.arc(ti, net.snk, UNBOUNDED);
    }
    net.index(m + 2);
    net
}

impl Network {
    /// ONE phase of `Network::search`: the breadth-first pass and the
    /// blocking flow, pushing at most `limit`. What it pushed.
    fn one_phase(&mut self, limit: u64) -> u64 {
        let mut total = 0u64;
        let mut level = std::mem::take(&mut self.aux.level);
        let mut queue = std::mem::take(&mut self.aux.queue);
        let mut next_arc = std::mem::take(&mut self.aux.next_arc);
        let mut path = std::mem::take(&mut self.aux.path);
        if limit > 0 && self.levels(&mut level, &mut queue) {
            next_arc.clear();
            next_arc.resize(self.head_start.len() - 1, 0);
            path.clear();
            let mut u = self.src;
            loop {
                if total >= limit {
                    break;
                }
                if u == self.snk {
                    let want = limit - total;
                    let push = path.iter().map(|&a| self.cap[a]).min().unwrap_or(0).min(want);
                    let mut cut = path.len();
                    for (i, &a) in path.iter().enumerate() {
                        self.cap[a] -= push;
                        self.cap[a ^ 1] += push;
                        if self.cap[a] == 0 && i < cut {
                            cut = i;
                        }
                    }
                    total += push;
                    path.truncate(cut);
                    u = if cut == 0 { self.src } else { self.to[path[cut - 1]] };
                    continue;
                }
                let mut advanced = false;
                while next_arc[u] < self.out(u).len() {
                    let a = self.out(u)[next_arc[u]] as usize;
                    let v = self.to[a];
                    if self.cap[a] > 0 && level[v] == level[u] + 1 {
                        path.push(a);
                        u = v;
                        advanced = true;
                        break;
                    }
                    next_arc[u] += 1;
                }
                if advanced {
                    continue;
                }
                if let Some(a) = path.pop() {
                    u = self.to[a ^ 1];
                    next_arc[u] += 1;
                } else {
                    break;
                }
            }
        }
        self.aux.level = level;
        self.aux.queue = queue;
        self.aux.next_arc = next_arc;
        self.aux.path = path;
        total
    }
}

/// The whole search's phases on `labels`' residual, each restricted to the
/// routes into `t`, writing into `over`, up to `limit` (already the whole
/// search's own: the asked amount clamped by the sink's cut). What it
/// carried, or `None` past the budget.
#[allow(clippy::too_many_arguments)]
fn run_phases(
    base: Residual<'_>,
    labels: &mut Layered<'_>,
    over: &mut Overlay,
    t: usize,
    n: usize,
    limit: u64,
    budget: &mut usize,
) -> Option<u64> {
    let mut total = 0u64;
    while total < limit {
        if labels.at(t) == UNREACHED {
            break;
        }
        let res = Residual { over: Some(&*over), ..base };
        let members = routes(&res, labels, t, n, budget)?;
        // The restricted network is the routes' size: count it as read.
        *budget = budget.checked_sub(members.len())?;
        let mut net = assemble(&res, &members, t);
        let before: Vec<(u64, u64)> = net.ledger_arc.iter().map(|&(_, a)| (net.cap[a], net.cap[a ^ 1])).collect();
        let before_seed: Vec<u64> = net.seed_arc.iter().map(|&(_, a)| net.cap[a]).collect();
        let pushed = net.one_phase(limit - total);
        // The restricted pass labels every route account at its index level,
        // the whole pass's, and so reaches the sink: a level the index holds
        // and the residual does not is a stale index.
        debug_assert_eq!(net.aux.level[net.snk], labels.at(t) + 1, "the sink's level is the index's");
        debug_assert!(
            members.iter().enumerate().all(|(i, &v)| net.aux.level[i] == labels.at(v)),
            "every route account at its index level"
        );
        if pushed == 0 {
            // Unreachable on an exact index; declined, never a wrong answer.
            return None;
        }
        total += pushed;
        let mut touched = Vec::new();
        for (i, &(key, a)) in net.ledger_arc.iter().enumerate() {
            let now = (net.cap[a], net.cap[a ^ 1]);
            if now != before[i] {
                over.set_arc(key, now);
                touched.push(key);
            }
        }
        let mut seeds = Vec::new();
        for (i, &(u, a)) in net.seed_arc.iter().enumerate() {
            if net.cap[a] != before_seed[i] {
                over.seed.insert(u, net.cap[a]);
                seeds.push(u);
            }
        }
        if total >= limit {
            break;
        }
        let res = Residual { over: Some(&*over), ..base };
        relabel(labels, &res, n, &touched, &seeds, budget, &mut BTreeSet::new()).ok()?;
    }
    Some(total)
}

/// The search both guided entries share, on the maps as they stand: what
/// `reserve_pooled_inner` would move, as `(drawn, arcs, seeds)`, read off the
/// overlay; `released` names the keys a release has moved since the index was
/// exact, which the levels are relabelled for first. `None` past the budget.
#[allow(clippy::too_many_arguments)]
fn search(
    index: &CoverIndex,
    maps: Maps<'_>,
    t: usize,
    n: usize,
    amount: u64,
    released: (&[(usize, usize)], &[usize]),
    pool_empty: bool,
) -> Option<Moves> {
    let mut budget = maps.budget(n);
    let forward = Residual { maps, reverse: false, over: None };
    let mut labels = Layered { base: &index.forward, top: BTreeMap::new() };
    if !released.0.is_empty() || !released.1.is_empty() {
        relabel(&mut labels, &forward, n, released.0, released.1, &mut budget, &mut BTreeSet::new()).ok()?;
    }
    let mut over = Overlay::default();
    let limit1 = amount.min(sink_cut(&forward, t, n));
    let got = run_phases(forward, &mut labels, &mut over, t, n, limit1, &mut budget)?;
    if got < amount && !pool_empty {
        // The pool's reverse arcs opened on the residual the first phase left:
        // the pooled levels, relabelled for the release and for every arc the
        // first phase wrote; the reverse residual is the pool plus what the
        // first phase pushed.
        let pooled = Residual { maps, reverse: true, over: None };
        let mut over2 = Overlay::default();
        for (&key, &(f, r)) in &over.arcs {
            over2.set_arc(key, (f, r + pooled.base_rev(key.0, key.1)));
        }
        over2.seed = over.seed.clone();
        let mut labels2 = Layered { base: &index.pooled, top: BTreeMap::new() };
        let mut touched: Vec<(usize, usize)> = over2.arcs.keys().copied().collect();
        touched.extend_from_slice(released.0);
        let mut seeds: Vec<usize> = over2.seed.keys().copied().collect();
        seeds.extend_from_slice(released.1);
        if !touched.is_empty() || !seeds.is_empty() {
            let res = Residual { over: Some(&over2), ..pooled };
            relabel(&mut labels2, &res, n, &touched, &seeds, &mut budget, &mut BTreeSet::new()).ok()?;
        }
        let limit2 = (amount - got).min(sink_cut(&Residual { over: Some(&over2), ..pooled }, t, n));
        run_phases(pooled, &mut labels2, &mut over2, t, n, limit2, &mut budget)?;
        over = over2;
    }
    let mut arcs: Vec<((usize, usize), i64)> = Vec::new();
    for (&key, &(f, _)) in &over.arcs {
        let moved = maps.fwd(key.0, key.1) as i128 - f as i128;
        if moved != 0 {
            arcs.push((key, i64::try_from(moved).ok()?));
        }
    }
    let mut seeds: Vec<(usize, u64)> = Vec::new();
    for &(u, _) in maps.seeds {
        if let Some(&now) = over.seed.get(&u) {
            let used = forward.seed_free(u).saturating_sub(now);
            if used > 0 {
                seeds.push((u, used));
            }
        }
    }
    let drawn = seeds.iter().map(|&(_, a)| a).fold(0u64, u64::saturating_add);
    Some((drawn, arcs, seeds))
}

/// **The guided pooled reservation**: what [`reserve_pooled`] (or
/// [`reserve_pooled_up_to`] where `at_least` is 1) answers on the same maps,
/// arc for arc, found by the whole search's phases restricted to the routes
/// `index` advertises, without building the ledger. `index` must be exact for
/// the maps as they stand. Writes the maps as today's does and returns its
/// `Shift`; `Declined` writes nothing.
///
/// Under `debug_assertions`, every answer is held to today's search run on a
/// copy of the same maps, and any difference in the `Shift` or in the four
/// maps panics: every test of every crate is the equality test.
///
/// [`reserve_pooled`]: super::reserve_pooled
/// [`reserve_pooled_up_to`]: super::reserve_pooled_up_to
#[allow(clippy::too_many_arguments)]
pub fn reserve_pooled_guided<'a>(
    index: &CoverIndex,
    graph: Graph<'a>,
    reserved: &mut Reservations,
    committed: &mut Committed,
    pool: PoolMut<'_>,
    seeds: &SeedMembers,
    debtor: usize,
    n: usize,
    amount: u64,
    at_least: u64,
) -> Guided<Option<Shift>> {
    let PoolMut { arcs: pool_arcs, seed: pool_seed } = pool;
    #[cfg(debug_assertions)]
    let before = (reserved.clone(), committed.clone(), pool_arcs.clone(), pool_seed.clone());
    let answer =
        guided_reservation(index, graph, reserved, committed, pool_arcs, pool_seed, seeds, debtor, n, amount, at_least);
    #[cfg(debug_assertions)]
    if let Guided::Answered(got) = &answer {
        let (mut r, mut c, mut pa, mut ps) = before;
        let want = super::pooled::reserve_pooled_inner(
            graph,
            &mut r,
            &mut c,
            PoolMut { arcs: &mut pa, seed: &mut ps },
            seeds,
            debtor,
            n,
            amount,
            at_least,
            false,
        );
        assert_eq!(got, &want, "the guided reservation into {debtor} of {amount} moves what today's moves");
        assert!(
            r == *reserved && c == *committed && pa == *pool_arcs && ps == *pool_seed,
            "the guided reservation into {debtor} of {amount} leaves the maps today's leaves"
        );
    }
    answer
}

#[allow(clippy::too_many_arguments)]
fn guided_reservation(
    index: &CoverIndex,
    graph: Graph<'_>,
    reserved: &mut Reservations,
    committed: &mut Committed,
    pool_arcs: &mut Reservations,
    pool_seed: &mut Committed,
    seeds: &SeedMembers,
    debtor: usize,
    n: usize,
    amount: u64,
    at_least: u64,
) -> Guided<Option<Shift>> {
    if amount == 0 {
        return Guided::Answered(Some(Shift::default()));
    }
    if !may_reroute(seeds, &[debtor], false) {
        return Guided::Answered(None);
    }
    {
        let load = Load { held: reserved, held_seed: committed, pool: pool_arcs, reroute: true };
        if cut_cannot_carry(graph, &load, seeds, debtor, n, false, at_least.max(1)) {
            return Guided::Answered(None);
        }
    }
    if debtor >= n {
        return Guided::Declined;
    }
    let Some(maps) = Maps::new(graph, reserved, committed, pool_arcs, seeds) else { return Guided::Declined };
    let Some((drawn, arcs, seed_used)) = search(index, maps, debtor, n, amount, (&[], &[]), pool_arcs.is_empty())
    else {
        return Guided::Declined;
    };
    if drawn < at_least.max(1) {
        return Guided::Answered(None);
    }
    Guided::Answered(super::pooled::write_shift(reserved, committed, pool_arcs, pool_seed, arcs, seed_used))
}

/// **The guided cover reading**: what `Built::residual_with_release(..,
/// from, release, limit)` answers for a buyer who declares no seed, the
/// figure, found without building the ledger. The release is taken out of
/// the live maps and put back exactly, as the fresh path takes it
/// ([`withdraw`], [`restore`]), and the levels are relabelled for it in a
/// layer of their own. `index` must be exact for the maps as they stand.
/// `Declined` where it passes its budget, or the buyer declares a seed (its
/// reading leaves its own seed arc out), and the maps are then as they were.
///
/// Under `debug_assertions` every figure is held to the fresh path's
/// (`flow::capacity_in` on the maps the release leaves), and a difference
/// panics.
#[allow(clippy::too_many_arguments)]
pub fn cover_figure_guided<'a>(
    index: &CoverIndex,
    graph: Graph<'a>,
    reserved: &mut Reservations,
    committed: &mut Committed,
    pool: PoolMut<'_>,
    seeds: &SeedMembers,
    buyer: usize,
    n: usize,
    from: usize,
    release: u64,
    limit: u64,
) -> Guided<u64> {
    if limit == 0 {
        return Guided::Answered(0);
    }
    if !may_reroute(seeds, &[buyer], false) || buyer >= n {
        return Guided::Declined;
    }
    let PoolMut { arcs: pool_arcs, seed: pool_seed } = pool;
    let taken = if release > 0 {
        withdraw(graph, reserved, committed, PoolMut { arcs: &mut *pool_arcs, seed: &mut *pool_seed }, from, release)
    } else {
        None
    };
    let figure = {
        let load = Load { held: reserved, held_seed: committed, pool: pool_arcs, reroute: true };
        let limit = value_limit(graph, &load, seeds, &[buyer], n, false, limit);
        if limit == 0 {
            Some(0)
        } else {
            let released: (Vec<(usize, usize)>, Vec<usize>) = match &taken {
                Some(w) => (
                    w.held.edges.iter().chain(&w.cancelled).map(|&(k, _)| k).collect(),
                    w.held.seed.iter().map(|&(u, _)| u).collect(),
                ),
                None => (Vec::new(), Vec::new()),
            };
            Maps::new(graph, reserved, committed, pool_arcs, seeds).and_then(|maps| {
                search(index, maps, buyer, n, limit, (&released.0, &released.1), pool_arcs.is_empty())
                    .map(|(drawn, _, _)| drawn.min(limit))
            })
        }
    };
    #[cfg(debug_assertions)]
    if let Some(got) = figure {
        let want = super::capacity_in(graph, (&*reserved, &*committed), &*pool_arcs, seeds, &[buyer], n, limit, false);
        assert_eq!(got, want, "the guided reading into {buyer} after {from} releases {release} reads today's figure");
    }
    if let Some(w) = &taken {
        restore(reserved, committed, PoolMut { arcs: pool_arcs, seed: pool_seed }, w);
    }
    match figure {
        Some(f) => Guided::Answered(f),
        None => Guided::Declined,
    }
}
