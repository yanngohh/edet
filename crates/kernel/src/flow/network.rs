//! The residual flow network a query builds, and the search that runs on it: [`Graph`] is
//! the stake graph as a query reads it. [`Network`] is built over the whole graph, over the
//! region that reaches the targets, or over a ball around the target, and answers with
//! Dinic's search; the per-thread scratch the region and ball builds share lives here with
//! it.

use std::collections::{BTreeSet, VecDeque};

use super::pool::{Pooled, POOL, POOL_KEEP_ARCS};
use super::{Backers, Edges, Load, ReservedCursor, SeedMembers, NO_ARCS};

/// Stand-in for an unbounded arc — used for sink arcs only, never for seed.
/// Not `u64::MAX`: arcs are summed during augmentation, and a true maximum
/// would overflow the moment two of them meet.
pub(super) const UNBOUNDED: u64 = u64::MAX / 4;

/// The stake graph as a query reads it: the edges, and — when the caller keeps
/// one that covers them — who backs each account.
///
/// **With backers, a query builds only the accounts that can reach its
/// targets, and answers exactly what the whole build answers**, flow for flow
/// and arc for arc, so the choice is one of cost and never of consensus.
/// Every account left out has no arc with free capacity into the kept set (or
/// it would be kept), so no augmenting path ever crosses it; Dinic's search
/// can enter one only to find a dead end and retreat, having pushed nothing,
/// and a node's breadth-first level is its shortest path from the source,
/// every step of which can reach the targets too, so the kept accounts keep
/// their levels. Arcs are created in the whole build's order restricted to the
/// kept set, so the search takes the same arcs in the same order.
///
/// What it buys is a query priced by its REGION rather than by the ledger:
/// one ledger carries as many communities as its members form, and without
/// this a trade inside one of them paid for every other.
///
/// **The region is DIRECTED, and the walk that finds it is what decides.** A
/// weakly connected component is no measure of it: a stake from a community
/// out to a clique puts the clique in the community's component, yet nothing
/// in the clique can reach the community's accounts. A clique of 500 keys
/// staking each other, joined to a community of 200 by one stake from inside
/// it, made every account's component the whole ledger, so every trade in the
/// community was built whole over the clique's 250,000 edges — 0.11 ms became
/// 24.7 ms, measured in one sitting (`edet-state`'s `cost.rs`), for 500 seats
/// and free repayments in kind. The walk from a community's target never
/// enters the clique: the same trade reads 0.32 ms.
#[derive(Clone, Copy)]
pub struct Graph<'a> {
    pub(super) edges: &'a Edges,
    pub(super) backers: Option<&'a Backers>,
}

impl<'a> Graph<'a> {
    /// The graph with its debtor-side index. The caller vouches that
    /// `backers` covers every key of `edges`.
    pub fn with_backers(edges: &'a Edges, backers: &'a Backers) -> Self {
        Graph { edges, backers: Some(backers) }
    }

    /// The edges alone, built whole on every query.
    pub fn whole(edges: &'a Edges) -> Self {
        Graph { edges, backers: None }
    }

    pub fn edges(&self) -> &'a Edges {
        self.edges
    }
}

impl<'a> From<&'a Edges> for Graph<'a> {
    fn from(edges: &'a Edges) -> Self {
        Graph::whole(edges)
    }
}

/// Residual flow network. Built fresh per query — or once for the readings of
/// one search, [`Built`] — and it holds no state that outlives them, so
/// nothing here can drift from the ledger.
///
/// Its nodes are the accounts that actually TAKE PART, not every account the
/// ledger has ever issued an id to, and the difference is a liveness property
/// rather than a tidiness one: an account with no incident stake, no declared
/// seed and no place in the measured set cannot lie on any augmenting path —
/// it has no arcs — so it contributes nothing to any cut. Sizing the graph by
/// `next_member` nonetheless makes every dead account cost a node in every
/// query on every validator, permanently, and account creation is unbillable by
/// construction. A community carrying 10⁵ abandoned rows would pay for them on
/// every acceptance for the rest of its life.
///
/// The compact index is rebuilt per query in ascending ledger-id order, so it
/// is a function of state and not of history — the same discipline the arc
/// order already follows, and the reason two replicas still build
/// byte-identical networks. What it costs is the old "ids ARE indices, so no
/// side table can drift out of step" property; what replaces it is a table
/// that cannot drift because it does not outlive the answer.
///
/// **The BUILD is what an ACCEPTANCE costs**, not the search: measured at
/// 100,000 accounts and 800k edges, 25 ms of a 34 ms early-exit query, and the
/// share grows with the graph — two thirds at 1,000 accounts, nine tenths at
/// 100,000 — because an early exit stops long before the search has seen the
/// network the build had to write. A full cut is different: the same probe
/// puts the build at a third of a maximum flow, and a full cut is what the
/// audit, `seed_reach`, `conferrable` and every served capacity compute.
///
/// Keeping the adjacency BESIDE the edge map instead of rebuilding it is not
/// taken, and not for determinism: held in ascending key order, the order a
/// fresh build produces, a patched adjacency and a rebuilt one are the same
/// bytes, and a probe can hold them equal. It is a second structure that every
/// write to the edge map has to keep equal to the first, and what it would buy
/// is the build's share of an early-exit query on a term that bounds nothing:
/// an acceptance is paid per transaction, and a block carries at most
/// `MAX_TXS_PER_BLOCK` of them, where the state root is paid on every block
/// whatever it held and is linear in the ledger; the full cuts, which gain a
/// third at most, are the ones the memo already keeps off the block. What is
/// taken is the constant factors that need no second structure: the CSR
/// adjacency and the mark-and-rank index below, a 3x on the same term, and
/// [`ReservedCursor`], which reads the reservation map in the edge walk's own
/// order rather than once per edge — without it the build grows with how much
/// of the graph is reserved, an axis the kernel cost table holds at zero and
/// the probe beside it varies.
/// A region whose walk has read `1 / DENSE_REGION` of what the whole build
/// reads — the ledger's stakes and its id space — stops walking and is built
/// whole, so the walk never costs more than a sixteenth of the build it falls
/// back to. Measured A/B on one state of a million connected accounts, eight
/// stakes each: walking the whole region added 0.6 s to a limited query of
/// 0.74 s, and stopping at a sixteenth pays a sixteenth of that walk.
///
/// **Counted in what the walk READS, never in accounts.** A region of two
/// hundred accounts beside a clique of five hundred is two sevenths of the
/// accounts and one hundred-and-fiftieth of the stakes: counted in accounts,
/// it went whole and paid the clique's edges on every query.
const DENSE_REGION: usize = 16;

/// The first ball [`Network::ball`] tries, in stakes from its target: the
/// target's own backers, then each doubling. A cost, never a rule: every ball
/// answers what the whole search answers.
const BALL_FIRST_RADIUS: u32 = 1;

/// What a ball walk reads before a sixteenth of the whole build may stop it
/// ([`Network::ball`]): on a small ledger a sixteenth is a handful of stakes,
/// and no ball would ever be tried.
pub(super) const BALL_FLOOR_READS: usize = 4_096;

/// Per-thread scratch for [`Network::build_region`]: which ids the current
/// query has reached, and their slots.
///
/// A stamp per id rather than a set per query, so membership is one index and
/// a query allocates nothing sized by the ledger: the arrays grow to the id
/// space once and are reused, and a query that reaches fifty accounts touches
/// fifty entries. What it holds between queries is garbage behind a stamp no
/// query will ask for again, so it answers nothing on its own.
#[derive(Default)]
pub(super) struct Scratch {
    pub(super) stamp: Vec<u32>,
    slot: Vec<u32>,
    pub(super) nodes: Vec<usize>,
    mark: u32,
}

impl Scratch {
    /// A fresh stamp over an id space of at least `n`.
    pub(super) fn begin(&mut self, n: usize) -> u32 {
        if self.stamp.len() < n {
            self.stamp.resize(n, 0);
            self.slot.resize(n, 0);
        }
        self.mark = self.mark.wrapping_add(1);
        if self.mark == 0 {
            self.stamp.iter_mut().for_each(|s| *s = 0);
            self.mark = 1;
        }
        self.mark
    }
}

impl Scratch {
    /// Give back what a query over an id space past `keep` ids grew, so the
    /// arrays a thread holds between queries never exceed it. A stamp cut off
    /// reads as unvisited when it grows again, and the mark is never zero.
    pub(super) fn trim(&mut self, keep: usize) {
        if self.stamp.capacity() > keep {
            self.stamp.truncate(keep);
            self.slot.truncate(keep);
            self.stamp.shrink_to(keep);
            self.slot.shrink_to(keep);
        }
        if self.nodes.capacity() > keep {
            self.nodes.clear();
            self.nodes.shrink_to(keep);
        }
    }

    /// The most ids any array here has room for.
    pub(super) fn room(&self) -> usize {
        self.stamp.capacity().max(self.slot.capacity()).max(self.nodes.capacity())
    }
}

thread_local! {
    pub(super) static REGION: std::cell::RefCell<Scratch> = std::cell::RefCell::new(Scratch::default());
}

/// Per-thread scratch for [`Network::ball`]: [`Scratch`]'s stamp and slot,
/// plus each id's place in the walk (`pos`: the ball of a radius is a prefix
/// of the walk).
#[derive(Default)]
pub(super) struct BallScratch {
    stamp: Vec<u32>,
    pos: Vec<u32>,
    slot: Vec<u32>,
    nodes: Vec<usize>,
    members: Vec<usize>,
    mark: u32,
}

impl BallScratch {
    fn begin(&mut self, n: usize) -> u32 {
        if self.stamp.len() < n {
            self.stamp.resize(n, 0);
            self.pos.resize(n, 0);
            self.slot.resize(n, 0);
        }
        self.mark = self.mark.wrapping_add(1);
        if self.mark == 0 {
            self.stamp.iter_mut().for_each(|s| *s = 0);
            self.mark = 1;
        }
        self.mark
    }

    fn trim(&mut self, keep: usize) {
        if self.stamp.capacity() > keep {
            for v in [&mut self.stamp, &mut self.pos, &mut self.slot] {
                v.truncate(keep);
                v.shrink_to(keep);
            }
        }
        for v in [&mut self.nodes, &mut self.members] {
            if v.capacity() > keep {
                v.clear();
                v.shrink_to(keep);
            }
        }
    }

    pub(super) fn room(&self) -> usize {
        [
            self.stamp.capacity(),
            self.pos.capacity(),
            self.slot.capacity(),
            self.nodes.capacity(),
            self.members.capacity(),
        ]
        .into_iter()
        .max()
        .unwrap_or(0)
    }
}

thread_local! {
    pub(super) static BALL: std::cell::RefCell<BallScratch> = std::cell::RefCell::new(BallScratch::default());
}

#[cfg(test)]
thread_local! {
    /// How many networks this thread has built: what a probe reads to say a
    /// query answered without one.
    pub(super) static BUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many balls carried what they were asked ([`Network::ball`]).
    pub(super) static BALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Set, no ball is tried: the whole search, which a probe holds every
    /// ball's answer to.
    pub(super) static NO_BALLS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How many networks this thread has built for the whole search, over a
    /// region or the ledger, balls not counted.
    pub(super) static WHOLE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many balls' searches ran out with the sink's side shut
    /// ([`Network::sink_side_closed`]).
    pub(super) static SHUT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub(super) struct Network {
    pub(super) to: Vec<usize>,
    pub(super) cap: Vec<u64>,
    /// The tail of each arc, in arc-id order — the input to the CSR fill
    /// below, and dropped once `head_start`/`head_arcs` exist.
    pub(super) tail: Vec<u32>,
    /// **Adjacency in CSR form**: `head_arcs[head_start[u]..head_start[u+1]]`
    /// is the arc list of node `u`, in the order the arcs were created.
    ///
    /// The order is load-bearing — `flow`'s `next_arc` walks it, so it chooses
    /// the augmenting paths — and a counting sort by tail is stable, so it is
    /// exactly the order a `Vec` per node would have held. What it removes is
    /// one heap allocation per NODE per query, plus every regrowth. Measured
    /// A/B on one quiet box, three runs each, with the mark-and-rank slot pass
    /// below — the two together are what these figures cover, since neither
    /// changes what the search does:
    ///
    /// | | build | one acceptance |
    /// |---|---|---|
    /// | 20,000 accounts, before | 16.5 ms | 20.1 ms |
    /// | 20,000 accounts, after | 4.7 ms | 6.2 ms |
    /// | 100,000 accounts, before | 117.4 ms | 128.8 ms |
    /// | 100,000 accounts, after | 25.4 ms | 34.4 ms |
    ///
    /// Read them as ratios. The same probe on the same tree read 81.7 ms for a
    /// full 20,000-account query while the machine was busy and 25.2 ms while
    /// it was not, which is why every figure here is a pair.
    pub(super) head_start: Vec<u32>,
    pub(super) head_arcs: Vec<u32>,
    /// Arc id of the forward direction of each ledger edge, in `Edges` order.
    /// Used to read back which edges an augmentation consumed.
    pub(super) ledger_arc: Vec<((usize, usize), usize)>,
    /// Arc id of each seed member's seed arc, in seed member order. Read
    /// back exactly as `ledger_arc` is.
    pub(super) seed_arc: Vec<(usize, usize)>,
    /// `(forward arc, pooled flow)` for every arc the pool carries, when the
    /// query may reroute it: the reverse capacity the second phase hands out.
    pub(super) rev: Vec<(usize, u64)>,
    pub(super) aux: Aux,
    pub(super) src: usize,
    pub(super) snk: usize,
    /// The longest augmenting path any phase of a search on this network has
    /// used, in arcs (the sink's level): what says whether a ball's search is
    /// the whole search's ([`Network::ball`]).
    pub(super) deepest: u32,
}

/// The working arrays a build and a search need beside the network itself.
#[derive(Default)]
pub(super) struct Aux {
    pub(super) mark: Vec<bool>,
    pub(super) slot_of: Vec<u32>,
    pub(super) cursor: Vec<u32>,
    pub(super) level: Vec<u32>,
    pub(super) next_arc: Vec<usize>,
    pub(super) queue: VecDeque<usize>,
    pub(super) path: Vec<usize>,
    /// `(arc, capacity before)` for every write a [`Built`] reading makes to
    /// `cap`, in the order made: undone in reverse, it is the network as built.
    pub(super) undo: Vec<(usize, u64)>,
    /// `(index into rev, pooled flow before)`, likewise.
    pub(super) rev_undo: Vec<(usize, u64)>,
}

#[cfg(test)]
thread_local! {
    /// Searches that opened the pool's reverse arcs: the forward residual fell
    /// short of the limit and a pool was there to move (`Network::search_all`).
    pub(super) static PHASE_TWO: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

impl Drop for Network {
    fn drop(&mut self) {
        let spent = Pooled {
            to: std::mem::take(&mut self.to),
            cap: std::mem::take(&mut self.cap),
            tail: std::mem::take(&mut self.tail),
            head_start: std::mem::take(&mut self.head_start),
            head_arcs: std::mem::take(&mut self.head_arcs),
            ledger_arc: std::mem::take(&mut self.ledger_arc),
            seed_arc: std::mem::take(&mut self.seed_arc),
            rev: std::mem::take(&mut self.rev),
            aux: std::mem::take(&mut self.aux),
        };
        let _ = POOL.try_with(|pool| spent.retire(&mut pool.borrow_mut(), POOL_KEEP_ARCS));
    }
}

impl Network {
    /// An empty network over pooled vectors; `src` and `snk` are set once the
    /// build knows the node count.
    pub(super) fn fresh() -> Self {
        let mut p = POOL.try_with(|pool| pool.borrow_mut().pop()).ok().flatten().unwrap_or_default();
        p.to.clear();
        p.cap.clear();
        p.tail.clear();
        p.head_start.clear();
        p.head_arcs.clear();
        p.ledger_arc.clear();
        p.seed_arc.clear();
        p.rev.clear();
        Network {
            to: p.to,
            cap: p.cap,
            tail: p.tail,
            head_start: p.head_start,
            head_arcs: p.head_arcs,
            ledger_arc: p.ledger_arc,
            seed_arc: p.seed_arc,
            rev: p.rev,
            aux: p.aux,
            src: 0,
            snk: 0,
            deepest: 0,
        }
    }

    /// `n` bounds which ledger ids are valid; it no longer sizes the graph.
    ///
    /// Arcs are added in `Edges` order, then seed arcs in seed member order,
    /// then target arcs in `targets` order — fixed, and over a node index
    /// built in ascending id order, so two replicas build byte-identical
    /// networks from equal state.
    ///
    /// `own_seed` says whether a target's OWN seed arc takes part. `false`
    /// is the credit reading: the exclusion below is the no-self-seeding
    /// rule. `true` is the write layer's, where a member's own declaration is
    /// already part of what they may spend.
    pub(super) fn build(
        graph: Graph<'_>,
        load: Load<'_>,
        seeds: &SeedMembers,
        targets: &[usize],
        n: usize,
        own_seed: bool,
    ) -> Self {
        #[cfg(test)]
        BUILDS.with(|b| b.set(b.get() + 1));
        #[cfg(test)]
        WHOLE.with(|b| b.set(b.get() + 1));
        match graph.backers {
            Some(backers) => Self::build_region(graph.edges, backers, load, seeds, targets, n, own_seed),
            None => Self::build_whole(graph.edges, load, seeds, targets, n, own_seed),
        }
    }

    /// [`Network::build_whole`] restricted to the accounts that can reach the
    /// targets along a stake, found by walking backers outward from them: the
    /// same arcs in the same order, minus every arc into or out of an account
    /// with no path to the targets. See [`Graph`] for why the answer is the
    /// same.
    ///
    /// The region is read over every stake, free or fully reserved. A tighter
    /// one — only arcs with free capacity — answers the same, since the extra
    /// accounts are dead ends too, but asking costs two tree lookups per
    /// backer and saves nothing the search would have spent.
    #[allow(clippy::too_many_arguments)]
    fn build_region(
        edges: &Edges,
        backers: &Backers,
        load: Load<'_>,
        seeds: &SeedMembers,
        targets: &[usize],
        n: usize,
        own_seed: bool,
    ) -> Self {
        let built = REGION.with(|scratch| {
            let mut scratch = scratch.borrow_mut();
            let mark = scratch.begin(n);
            let Scratch { stamp, slot, nodes, .. } = &mut *scratch;
            nodes.clear();
            for &t in targets {
                if t < n && stamp[t] != mark {
                    stamp[t] = mark;
                    nodes.push(t);
                }
            }
            let mut head = 0;
            // What the whole build reads: every stake, and the id space its
            // index is sized by. What the walk has read so far is counted in
            // the same coin.
            let whole = edges.len().saturating_add(n);
            let mut read = 0usize;
            while head < nodes.len() {
                // A sixteenth of what the whole build reads: the rest of the
                // walk would cost more than it saves, and the whole build
                // answers the same (it is the largest region).
                if read.saturating_mul(DENSE_REGION) >= whole {
                    return None;
                }
                let d = nodes[head];
                head += 1;
                let creditors = backers.get(&d).map(Vec::as_slice).unwrap_or(&[]);
                read = read.saturating_add(1 + creditors.len());
                for &c in creditors {
                    if c < n && stamp[c] != mark {
                        stamp[c] = mark;
                        nodes.push(c);
                    }
                }
                // A reverse arc runs from a debtor back to its creditor, so
                // the debtors `d`'s pooled flow reaches can reach `d`.
                if load.reroute {
                    for (&(_, w), &f) in load.pool.range((d, 0)..=(d, usize::MAX)) {
                        read = read.saturating_add(1);
                        if f > 0 && w < n && stamp[w] != mark {
                            stamp[w] = mark;
                            nodes.push(w);
                        }
                    }
                }
            }
            nodes.sort_unstable();
            for (i, &id) in nodes.iter().enumerate() {
                slot[id] = i as u32;
            }
            let slot_of = |id: usize| (id < n && stamp[id] == mark).then(|| slot[id] as usize);
            Some(Network::assemble(nodes, slot_of, edges, load, seeds, targets, own_seed))
        });
        let _ = REGION.try_with(|scratch| scratch.borrow_mut().trim(POOL_KEEP_ARCS));
        built.unwrap_or_else(|| Self::build_whole(edges, load, seeds, targets, n, own_seed))
    }

    /// **The network over `members`** (ascending ledger ids, `slot_of` naming
    /// each one's slot and nothing else): every stake between two members,
    /// the seed arc of every member that is a seed member, and the targets'
    /// sink arcs, in the order the whole build creates them restricted to the
    /// members, so the search takes the same arcs in the same order. What a
    /// region build and a ball build share.
    #[allow(clippy::too_many_arguments)]
    fn assemble(
        members: &[usize],
        slot_of: impl Fn(usize) -> Option<usize>,
        edges: &Edges,
        load: Load<'_>,
        seeds: &SeedMembers,
        targets: &[usize],
        own_seed: bool,
    ) -> Self {
        let m = members.len();
        let mut net = Network::fresh();
        net.src = m;
        net.snk = m + 1;
        // Ascending creditor, then ascending debtor: the edge map's own
        // order, with the reservations read by one cursor per creditor.
        for (ci, &c) in members.iter().enumerate() {
            let mut held = load.held.range((c, 0)..=(c, usize::MAX)).peekable();
            let mut pooled = load.pool.range((c, 0)..=(c, usize::MAX)).peekable();
            let at = |it: &mut std::iter::Peekable<std::collections::btree_map::Range<'_, (usize, usize), u64>>,
                      d: usize| {
                while it.peek().is_some_and(|(&(_, hd), _)| hd < d) {
                    it.next();
                }
                match it.peek() {
                    Some((&(_, hd), &r)) if hd == d => r,
                    _ => 0,
                }
            };
            for (&(_, d), &w) in edges.range((c, 0)..=(c, usize::MAX)) {
                let (r, p) = (at(&mut held, d), at(&mut pooled, d));
                let Some(di) = slot_of(d) else { continue };
                let arc = net.arc(ci, di, w.saturating_sub(r));
                net.ledger_arc.push(((c, d), arc));
                if load.reroute && p > 0 {
                    net.rev.push((arc, p));
                }
            }
        }
        let tset: BTreeSet<usize> = targets.iter().copied().collect();
        for &(u, seed) in seeds {
            if let (Some(ui), false) = (slot_of(u), !own_seed && tset.contains(&u)) {
                let free = seed.saturating_sub(load.seed_used(u));
                let arc = net.arc(net.src, ui, free);
                net.seed_arc.push((u, arc));
            }
        }
        for &t in targets {
            if let Some(ti) = slot_of(t) {
                net.arc(ti, net.snk, UNBOUNDED);
            }
        }
        net.index(m + 2);
        net
    }

    /// **A search priced by the neighbourhood that carries it, answering what
    /// the whole search answers, arc for arc.** A query into one target tries
    /// the target's BALL first: the accounts within `r` stakes of it, read
    /// backward over the index, for `r` = [`BALL_FIRST_RADIUS`] and each
    /// doubling. Each ball is built as a region is ([`Network::assemble`]),
    /// forward only, and handed to `carries` with its radius and its members
    /// (ascending ledger ids, a member's slot its place among them); the first
    /// that `carries` accepts is returned as `carries` left it. `None` where no
    /// ball short of the target's whole region was accepted, or the walk
    /// reached its stop first: the caller then runs the whole search.
    ///
    /// **Why a ball can stand for the whole search.** Every augmenting path the
    /// whole search takes into the target, of `k` stakes, runs through accounts
    /// within `k` stakes of it: forward along stakes, or back along an arc an
    /// earlier path of the same search pushed, whose ends are inside already.
    /// So while every phase's paths are no longer than the ball's radius, the
    /// ball holds every path of that phase, each account on one at the level
    /// the whole search gives it, and the arcs in the whole build's order: the
    /// same blocking flows, the same augmentations, stopping at the same unit.
    /// A reservation's ball is accepted only where the deepest phase its search
    /// ran (`Network::deepest`, the sink's level, the path's stakes plus its two
    /// end arcs) fits its radius; past it the next ball is tried, never a part
    /// kept. The proof needs the ball to hold every account within its radius,
    /// never only those: an index carrying stale or repeated entries walks to a
    /// larger ball and answers the same.
    ///
    /// A ball is tried only where its seed members' free seed covers what is
    /// asked, which no smaller seed carries, and the walk stops trying once it
    /// has read [`BALL_FLOOR_READS`] or a sixteenth of what the whole build reads
    /// ([`DENSE_REGION`]), whichever is more: the sixteenth bounds what the
    /// balls of a query past capacity cost, a geometric run of them summing to
    /// at most twice the largest. A graph that keeps no index builds none for a
    /// ball and runs the whole search.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn ball(
        graph: Graph<'_>,
        load: Load<'_>,
        seeds: &SeedMembers,
        target: usize,
        n: usize,
        own_seed: bool,
        need: u64,
        mut carries: impl FnMut(&mut Network, u32, &[usize]) -> bool,
    ) -> Option<Self> {
        let backers = graph.backers?;
        if target >= n || need == 0 {
            return None;
        }
        #[cfg(test)]
        if NO_BALLS.with(|b| b.get()) {
            return None;
        }
        let edges = graph.edges;
        // Forward only: a ball moves nobody's pooled flow, so a request the
        // whole forward residual cannot carry is the whole search's.
        let load = Load { pool: &NO_ARCS, reroute: false, ..load };
        let found = BALL.with(|scratch| {
            let mut scratch = scratch.borrow_mut();
            let mark = scratch.begin(n);
            let BallScratch { stamp, pos, slot, nodes, members, .. } = &mut *scratch;
            nodes.clear();
            stamp[target] = mark;
            pos[target] = 0;
            nodes.push(target);
            let stop = (edges.len().saturating_add(n) / DENSE_REGION).max(BALL_FLOOR_READS);
            let mut read = 0usize;
            let mut head = 0usize;
            let mut radius = 0u32;
            let mut next_try = BALL_FIRST_RADIUS;
            loop {
                // Read every account of layer `radius`, finding layer
                // `radius + 1`; the ball of `radius` is then `nodes[..end]`.
                let end = nodes.len();
                while head < end {
                    if read >= stop {
                        return None;
                    }
                    let d = nodes[head];
                    head += 1;
                    let creditors = backers.get(&d).map(Vec::as_slice).unwrap_or(&[]);
                    read = read.saturating_add(1 + creditors.len());
                    for &c in creditors {
                        if c < n && stamp[c] != mark {
                            stamp[c] = mark;
                            pos[c] = nodes.len() as u32;
                            nodes.push(c);
                        }
                    }
                }
                if nodes.len() == end {
                    // The ball is the whole region: the whole search.
                    return None;
                }
                if radius >= next_try {
                    next_try = next_try.saturating_mul(2);
                    let inside = |id: usize| id < n && stamp[id] == mark && (pos[id] as usize) < end;
                    let free = seeds
                        .iter()
                        .filter(|&&(u, _)| inside(u) && (own_seed || u != target))
                        .map(|&(u, seed)| seed.saturating_sub(load.seed_used(u)))
                        .fold(0u64, u64::saturating_add);
                    if free >= need {
                        members.clear();
                        members.extend_from_slice(&nodes[..end]);
                        members.sort_unstable();
                        for (i, &id) in members.iter().enumerate() {
                            slot[id] = i as u32;
                        }
                        let slot_of = |id: usize| inside(id).then(|| slot[id] as usize);
                        #[cfg(test)]
                        BUILDS.with(|b| b.set(b.get() + 1));
                        let mut net = Network::assemble(members, slot_of, edges, load, seeds, &[target], own_seed);
                        if carries(&mut net, radius, members) {
                            #[cfg(test)]
                            BALLS.with(|b| b.set(b.get() + 1));
                            return Some(net);
                        }
                    }
                }
                radius += 1;
            }
        });
        let _ = BALL.try_with(|scratch| scratch.borrow_mut().trim(POOL_KEEP_ARCS));
        found
    }

    /// Whether this network's search, run to `amount` on a ball of `radius`,
    /// carried all of it by paths the ball holds whole: the reservation the
    /// whole search makes ([`Network::ball`]).
    pub(super) fn carried_within(&mut self, amount: u64, radius: u32) -> bool {
        self.deepest = 0;
        self.flow(amount) >= amount && self.deepest <= radius.saturating_add(2)
    }

    /// **Whether this ball's search, run out short of its limit, found the
    /// whole network's maximum flow.** On the residual it left, the members
    /// that can still reach the sink are the sink's side `T`, the smallest a
    /// maximum flow leaves: no residual arc enters it, so every arc into `T`
    /// from the rest of the ball is spent and every arc out of it carries
    /// nothing, and the cut around `T` carries exactly what the ball's flow
    /// carried. In the whole network the same cut also carries every stake
    /// into `T` from an account outside the ball, at its free capacity, and,
    /// where the pool may move, every pooled flow on a stake out of `T` (a
    /// reverse arc in). When there is neither, no network carries more into
    /// the target than the ball did, and the ball's forward residual is part
    /// of the whole residual, so no network carries less: the ball's flow is
    /// the figure. A member deep inside the ball has every backer inside it,
    /// so only a member of the ball's last layer can open `T` to the rest of
    /// the ledger; the smallest side is the one that touches it least.
    ///
    /// `members` are the ball's ledger ids in slot order ([`Network::ball`]);
    /// `load` is the reading's own, the pool and its reroute included, and
    /// `held` read as the stakes' holds stand. The residual is read, never
    /// written.
    pub(super) fn sink_side_closed(&mut self, members: &[usize], graph: Graph<'_>, load: &Load<'_>, n: usize) -> bool {
        let Some(backers) = graph.backers else { return false };
        // Backward from the sink over residual arcs: `side[v]` once `v` can
        // reach it. The reverse of an arc out of `w` is the arc into `w`.
        let mut side = std::mem::take(&mut self.aux.level);
        let mut queue = std::mem::take(&mut self.aux.queue);
        side.clear();
        side.resize(self.head_start.len() - 1, u32::MAX);
        side[self.snk] = 0;
        queue.clear();
        queue.push_back(self.snk);
        while let Some(w) = queue.pop_front() {
            for &a in self.out(w) {
                let a = a as usize;
                let v = self.to[a];
                if self.cap[a ^ 1] > 0 && side[v] == u32::MAX {
                    side[v] = 0;
                    queue.push_back(v);
                }
            }
        }
        // A source that reaches the sink is a search that did not run out.
        let mut closed = side[self.src] == u32::MAX;
        let sink_side = |id: usize| members.binary_search(&id).is_ok_and(|i| side[i] == 0);
        'side: for (i, &v) in members.iter().enumerate() {
            if !closed {
                break;
            }
            if side[i] != 0 {
                continue;
            }
            for &c in backers.get(&v).map(Vec::as_slice).unwrap_or(&[]) {
                if c == v || c >= n || members.binary_search(&c).is_ok() {
                    continue;
                }
                let stake = graph.edges.get(&(c, v)).copied().unwrap_or(0);
                if stake > load.held.get(&(c, v)).copied().unwrap_or(0) {
                    closed = false;
                    continue 'side;
                }
            }
            if load.reroute {
                for (&(_, w), &p) in load.pool.range((v, 0)..=(v, usize::MAX)) {
                    if p > 0 && w != v && w < n && !sink_side(w) {
                        closed = false;
                        continue 'side;
                    }
                }
            }
        }
        self.aux.level = side;
        self.aux.queue = queue;
        #[cfg(test)]
        SHUT.with(|c| c.set(c.get() + closed as u64));
        closed
    }

    /// Every arc's capacity as built, stake arcs then seed arcs: what a
    /// reservation reads back what its search took against.
    pub(super) fn caps(&self) -> (Vec<u64>, Vec<u64>) {
        (
            self.ledger_arc.iter().map(|&(_, a)| self.cap[a]).collect(),
            self.seed_arc.iter().map(|&(_, a)| self.cap[a]).collect(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build_whole(
        edges: &Edges,
        load: Load<'_>,
        seeds: &SeedMembers,
        targets: &[usize],
        n: usize,
        own_seed: bool,
    ) -> Self {
        // Exactly the accounts that will receive an arc below, marked under
        // exactly the conditions those loops apply. An account absent here has
        // no arcs, so no path crosses it and no cut is changed by leaving it
        // out — which is what makes this a compaction rather than a heuristic.
        //
        // **Counted, not sorted.** The slots are ranks in ascending ledger-id
        // order either way, so the mapping is still a function of WHICH
        // accounts take part and never of insertion history — but a
        // mark-and-rank pass is O(n + E) where collecting `2E` ids and sorting
        // them is O(E log E), and E is the term that grows.
        //
        // What it costs is one `u32` per ledger id per query, which is the
        // allocation proportional to the ID SPACE the compaction removed from
        // the SEARCH. It is not back in the search: `m` is still the
        // participant count, so the level array, the arc cursors and the
        // adjacency are all sized by who takes part. A community carrying 10^5
        // abandoned rows pays 400 KB and a memset here, and nothing per query
        // anywhere else.
        let mut net = Network::fresh();
        let mut mark = std::mem::take(&mut net.aux.mark);
        mark.clear();
        mark.resize(n, false);
        for &(c, d) in edges.keys() {
            if c < n && d < n {
                mark[c] = true;
                mark[d] = true;
            }
        }
        for &(u, _) in seeds {
            if u < n {
                mark[u] = true;
            }
        }
        for &t in targets {
            if t < n {
                mark[t] = true;
            }
        }
        let mut slot_of = std::mem::take(&mut net.aux.slot_of);
        slot_of.clear();
        slot_of.resize(n, u32::MAX);
        let mut m = 0usize;
        for (id, &here) in mark.iter().enumerate() {
            if here {
                slot_of[id] = m as u32;
                m += 1;
            }
        }
        let slot = |id: usize| (id < n && slot_of[id] != u32::MAX).then(|| slot_of[id] as usize);

        let arcs = 2 * (edges.len() + seeds.len() + targets.len());
        net.to.reserve(arcs);
        net.cap.reserve(arcs);
        net.tail.reserve(arcs);
        net.ledger_arc.reserve(edges.len());
        net.src = m;
        net.snk = m + 1;
        let mut held = ReservedCursor::new(load.held);
        let mut pooled = ReservedCursor::new(load.pool);
        for (&(c, d), &w) in edges {
            let (Some(ci), Some(di)) = (slot(c), slot(d)) else {
                continue;
            };
            // Free capacity only, and one arc only: standing flows from the
            // creditor toward the debtor they back, never the other way. The
            // residual reverse arc `arc` creates carries zero capacity, so it
            // can only ever undo flow this search itself pushed — until the
            // rerouting phase hands it the pool's flow (`Network::flow_all`).
            let (r, p) = (held.at((c, d)), pooled.at((c, d)));
            let free = w.saturating_sub(r);
            let arc = net.arc(ci, di, free);
            if load.reroute && p > 0 {
                net.rev.push((arc, p));
            }
            // Keyed by LEDGER id, not by slot: `reserve` hands these back to
            // the caller, who knows nothing about this query's index.
            net.ledger_arc.push(((c, d), arc));
        }
        let tset: std::collections::BTreeSet<usize> = targets.iter().copied().collect();
        for &(u, seed) in seeds {
            // Seed members INSIDE the measured set seed it nothing. This one
            // clause is what stops a coalition seeding itself: appointing
            // your own accomplices adds nothing to what your coalition can
            // borrow, because the measurement excludes them along with it.
            //
            // It is a CREDIT rule, and `own_seed` is the one reading that
            // does not want it: the write layer already counts a member's own
            // declaration in their floor, and a founding seed member holds
            // seed and no in-stakes, so excluding it would leave the first
            // members of a community with nobody able to bring them in.
            if let (Some(ui), false) = (slot(u), !own_seed && tset.contains(&u)) {
                // Uncommitted seed only — the arc is shared by every debtor
                // this seed member backs, and each of them has already drawn
                // through it.
                let free = seed.saturating_sub(load.seed_used(u));
                let arc = net.arc(net.src, ui, free);
                net.seed_arc.push((u, arc));
            }
        }
        for &t in targets {
            if let Some(ti) = slot(t) {
                net.arc(ti, net.snk, UNBOUNDED);
            }
        }
        net.index(m + 2);
        net.aux.mark = mark;
        net.aux.slot_of = slot_of;
        net
    }

    pub(super) fn arc(&mut self, u: usize, v: usize, c: u64) -> usize {
        let id = self.to.len();
        self.to.push(v);
        self.cap.push(c);
        self.tail.push(u as u32);
        self.to.push(u);
        self.cap.push(0);
        self.tail.push(v as u32);
        id
    }

    /// Turn `tail` into the CSR adjacency, by a stable counting sort.
    ///
    /// Stable is the whole requirement: `flow` walks `head_arcs` in order and
    /// that choice decides which augmenting paths it takes, so this has to
    /// reproduce the order a `Vec` per node would have been pushed in, arc for
    /// arc, or two replicas holding equal state take different paths.
    pub(super) fn index(&mut self, nodes: usize) {
        let start = &mut self.head_start;
        start.clear();
        start.resize(nodes + 1, 0);
        for &t in &self.tail {
            start[t as usize + 1] += 1;
        }
        for i in 0..nodes {
            start[i + 1] += start[i];
        }
        let cursor = &mut self.aux.cursor;
        cursor.clear();
        cursor.extend_from_slice(start);
        let arcs = &mut self.head_arcs;
        arcs.clear();
        arcs.resize(self.tail.len(), 0);
        for (id, &t) in self.tail.iter().enumerate() {
            arcs[cursor[t as usize] as usize] = id as u32;
            cursor[t as usize] += 1;
        }
    }

    /// The arcs leaving `u`, in creation order.
    #[inline]
    pub(super) fn out(&self, u: usize) -> &[u32] {
        &self.head_arcs[self.head_start[u] as usize..self.head_start[u + 1] as usize]
    }

    /// Level graph by breadth-first search over arcs with residual capacity,
    /// **stopping the moment the sink is labelled**.
    ///
    /// Written into `level`, which the caller hands over and takes back.
    ///
    /// Breadth-first, every node of level `L - 1` and below is labelled, at
    /// its own level, by the time the sink is labelled at `L`; what the stop
    /// leaves unlabelled is part of level `L` and everything past it. A path
    /// of the phase is `L` arcs, one level a step, so it ends on no node of
    /// level `L` but the sink: such a node is a dead end the search enters
    /// and retreats from, pushing nothing, and one left unlabelled fails the
    /// level test where it would have been entered, `next_arc` stepping past
    /// it either way. The phase pushes the same paths in the same order, so
    /// the arcs a search writes, and the log of them, are the full pass's,
    /// held so against a frozen copy of it
    /// (`the_search_pushes_what_the_frozen_search_pushes`).
    pub(super) fn levels(&self, level: &mut Vec<u32>, q: &mut VecDeque<usize>) -> bool {
        let nodes = self.head_start.len() - 1;
        level.clear();
        level.resize(nodes, u32::MAX);
        level[self.src] = 0;
        q.clear();
        q.push_back(self.src);
        while let Some(u) = q.pop_front() {
            for &a in self.out(u) {
                let a = a as usize;
                let v = self.to[a];
                if self.cap[a] > 0 && level[v] == u32::MAX {
                    level[v] = level[u] + 1;
                    if v == self.snk {
                        return true;
                    }
                    q.push_back(v);
                }
            }
        }
        false
    }

    /// **What the residual carries into the sink's side**: every arc into a
    /// target from a node that is neither a target nor the sink, at its
    /// residual capacity as the network stands — free stake and free seed
    /// in, and back along the target's own out-arcs whatever their reverse
    /// arcs carry. Every augmenting path crosses into that side by one of
    /// these arcs, and a push lowers what it crossed by what it carried, so
    /// no search on this residual pushes more than this.
    pub(super) fn sink_cut(&self) -> u64 {
        let snk = self.snk;
        // The sink's own arcs are the reverses of the targets' sink arcs.
        let ends = self.out(snk);
        let mut room = 0u64;
        if let &[one] = ends {
            let t = self.to[one as usize];
            for &a in self.out(t) {
                let a = a as usize;
                let w = self.to[a];
                if w != snk && w != t {
                    room = room.saturating_add(self.cap[a ^ 1]);
                }
            }
            return room;
        }
        let mut targets: Vec<usize> = ends.iter().map(|&a| self.to[a as usize]).collect();
        targets.sort_unstable();
        targets.dedup();
        for &t in &targets {
            for &a in self.out(t) {
                let a = a as usize;
                let w = self.to[a];
                if w != snk && targets.binary_search(&w).is_err() {
                    room = room.saturating_add(self.cap[a ^ 1]);
                }
            }
        }
        room
    }

    /// Dinic, stopping as soon as `limit` units are found.
    ///
    /// The inner search is **iterative**. A recursive augmenting-path walk is
    /// bounded only by the level-graph depth, which is bounded only by the
    /// account count — so a large community could overflow the stack, and a
    /// stack overflow inside block validation is a liveness fault.
    #[inline]
    pub(super) fn flow(&mut self, limit: u64) -> u64 {
        self.search::<false>(limit)
    }

    /// [`Network::flow`], with every write to `cap` logged into `aux.undo`
    /// when `LOG` holds: ONE search, compiled twice, so a [`Built`] reading
    /// takes exactly the augmenting paths a fresh query takes. With `LOG`
    /// false the branch is a constant and the search is the one every other
    /// query has always run.
    ///
    /// **A limit above the sink's cut is the cut** ([`Network::sink_cut`]):
    /// the search cannot push past it, and every push takes the least of its
    /// path's bottleneck and what is left of the limit, which no bottleneck
    /// reaches while the limit is at or above the maximum flow. So the same
    /// pushes are made either way, and a search whose flow fills the cut
    /// stops right after its last push, where it would have run one more
    /// breadth-first pass over everything to learn that no path is left.
    pub(super) fn search<const LOG: bool>(&mut self, limit: u64) -> u64 {
        let limit = limit.min(self.sink_cut());
        let mut total = 0u64;
        let mut level = std::mem::take(&mut self.aux.level);
        let mut queue = std::mem::take(&mut self.aux.queue);
        let mut next_arc = std::mem::take(&mut self.aux.next_arc);
        let mut path = std::mem::take(&mut self.aux.path);
        while total < limit {
            if !self.levels(&mut level, &mut queue) {
                break;
            }
            self.deepest = self.deepest.max(level[self.snk]);
            next_arc.clear();
            next_arc.resize(self.head_start.len() - 1, 0);
            path.clear();
            let mut u = self.src;
            loop {
                if total >= limit {
                    break;
                }
                if u == self.snk {
                    // Augment by the bottleneck, then retreat to the first
                    // arc this saturated so the walk resumes there.
                    let want = limit - total;
                    let push = path.iter().map(|&a| self.cap[a]).min().unwrap_or(0).min(want);
                    let mut cut = path.len();
                    for (i, &a) in path.iter().enumerate() {
                        if LOG {
                            self.aux.undo.push((a, self.cap[a]));
                            self.aux.undo.push((a ^ 1, self.cap[a ^ 1]));
                        }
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
                // Advance along the next usable arc out of `u`.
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
                // Dead end: this node cannot reach the sink in this level
                // graph. Retreat, and never try the arc that led here again.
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

    /// The search in two phases: the forward residual first, exactly as a
    /// query that may move nothing, and only if that falls short the pool's
    /// reverse arcs, continuing from where the first phase stopped.
    ///
    /// The second phase is a maximum flow over the textbook residual of the
    /// pool plus the first phase, so the two together find what one search
    /// over that residual finds. What the order buys is that a request the
    /// forward residual can carry moves nobody's flow: the pool is rearranged
    /// only when nothing else would fit.
    #[inline]
    pub(super) fn flow_all(&mut self, limit: u64) -> u64 {
        self.search_all::<false>(limit)
    }

    /// [`Network::flow_all`], logging as [`Network::search`] does. Each phase
    /// takes the sink's cut as its residual then stands, the second with the
    /// pool's reverse arcs opened.
    pub(super) fn search_all<const LOG: bool>(&mut self, limit: u64) -> u64 {
        let mut got = self.search::<LOG>(limit);
        if got < limit && !self.rev.is_empty() {
            #[cfg(test)]
            PHASE_TWO.with(|c| c.set(c.get() + 1));
            for i in 0..self.rev.len() {
                let (a, r) = self.rev[i];
                if LOG {
                    self.aux.undo.push((a ^ 1, self.cap[a ^ 1]));
                }
                self.cap[a ^ 1] += r;
            }
            got += self.search::<LOG>(limit - got);
        }
        got
    }
}
