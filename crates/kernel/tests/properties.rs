//! **Properties of the flow kernel, over graphs that shrink.**
//!
//! `flow.rs`'s own tests run three hundred rounds of a fixed generator, which
//! is the right size for a regression and too narrow for a claim: every graph
//! in them has accounts numbered from zero with the seed members first, weights
//! of one to two thousand, and an id space either the accounts' own or sixty-four
//! times it. These draw what those do not: an id space the region walk sits on
//! either side of (`DENSE_REGION`, where a region goes to the whole build),
//! several targets, a target's own seed counted and not, arcs of weight zero
//! and of the largest amount the ledger admits, seed members as debtors and
//! seed members anywhere in the ids, and a backers index that is exact and one
//! that is larger. A failing case shrinks to the smallest graph that fails.
//!
//! The seed is fixed and nothing is persisted, so the run is the same run
//! everywhere; `PROPTEST_CASES` raises the count (`just props`).
//!
//! **What each property holds the kernel to**, and a mutation that bites it:
//!
//! - *Capacity is the maximum flow*, as an independent search finds it,
//!   forward and on the pool. Read an arc's capacity modulo a power of two in
//!   `Network::arc`.
//! - *A region answers what the whole build answers* (capacity, write reach and
//!   the exact hold of a reservation, forward and on the pool). Follow only
//!   the first backer of each account in the region walk.
//! - *Reservations released in any order return both maps to where they
//!   started.* Skip the seed side of `release`, or leave its zero entry.
//! - *`withdraw` then `restore` is the identity on the pool and the total.*
//!   Restore the routes and not the circulations it cancelled, or the pool's
//!   seed side.
//! - *A limited query answers the least of its limit and the full answer.* Let
//!   an augmentation pass what is left of the limit.
//! - *A reservation on the pool leaves exactly what it did not take*: the
//!   textbook residual, the most the debtor could still draw, is the most it
//!   could draw less what it drew. Leave the reverse arcs of the pool out of
//!   `capacity_in`.
//! - *Raising an arc never lowers a capacity.* Have the search give up after
//!   three phases.

use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

use edet_kernel::constants::MAX_AMOUNT_MINOR;
use edet_kernel::flow::{
    capacity, capacity_in, capacity_with_own_seed, release, reserve, reserve_pooled, reserve_pooled_up_to,
    reserve_with_own_seed, restore, withdraw, Backers, Committed, Edges, Flow, Graph, Reservations,
};

/// Cases a property runs: `PROPTEST_CASES`, else enough to keep the file under
/// half a minute in a debug build.
fn cases() -> u32 {
    std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1024)
}

fn config() -> Config {
    Config {
        cases: cases(),
        rng_seed: RngSeed::Fixed(0x9E37_79B9_7F4A_7C15),
        failure_persistence: None,
        ..Config::default()
    }
}

// ------------------------------------------------------------- the draw --

/// A stake or a seed: mostly the sizes the existing tests draw, some zero, and
/// the largest amount an envelope may carry, so the sums a search takes run
/// over arcs that nearly fill a `u64` between them.
fn weight() -> impl Strategy<Value = u64> {
    prop_oneof![
        10 => 1u64..2_000,
        3 => 1u64..=10,
        2 => 2_000u64..1_000_000,
        1 => Just(0u64),
        1 => Just(MAX_AMOUNT_MINOR),
    ]
}

fn amount() -> impl Strategy<Value = u64> {
    prop_oneof![
        10 => 1u64..800,
        2 => 1u64..=10,
        1 => Just(MAX_AMOUNT_MINOR),
    ]
}

/// One request: whose debt, how much, and whether the debtor's own seed counts.
#[derive(Clone, Debug)]
struct Ask {
    debtor: usize,
    amount: u64,
    own: bool,
}

fn ask() -> impl Strategy<Value = Ask> {
    (0usize..64, amount(), any::<bool>()).prop_map(|(debtor, amount, own)| Ask { debtor, amount, own })
}

/// A graph and the requests made of it, before the ids are folded onto the
/// accounts: every id is drawn from `0..64` and taken modulo `n`, so a case
/// shrinks by changing numbers and not by redrawing a graph.
#[derive(Clone, Debug)]
struct Scene {
    n: usize,
    seeds: Vec<(usize, u64)>,
    arcs: Vec<(usize, usize, u64)>,
    /// How many times the accounts' own count the id space is.
    sparse: usize,
    /// Backers named that no arc backs: a keeper may hold a larger index.
    stale: Vec<(usize, usize)>,
    asks: Vec<Ask>,
    /// Targets of the queries, as ids.
    targets: Vec<usize>,
    /// A limit for the queries, as a fraction of an unlimited answer to take.
    limit: u64,
    /// Sort keys of a release order.
    order: Vec<u32>,
}

/// Graphs of the sizes the existing tests draw, and of weights from one to the
/// largest amount, with the id space on either side of the dense cut-off.
fn wide() -> impl Strategy<Value = Scene> {
    (
        4usize..=36,
        prop::collection::vec((0usize..64, weight()), 1..=4),
        prop::collection::vec((0usize..64, 0usize..64, weight()), 0..=96),
        prop_oneof![3 => Just(1usize), 2 => Just(2usize), 2 => Just(4usize), 2 => Just(16usize), 4 => Just(64usize)],
        prop::collection::vec((0usize..64, 0usize..64), 0..=6),
        prop::collection::vec(ask(), 1..=8),
        prop::collection::vec(0usize..64, 1..=3),
        prop_oneof![1 => Just(0u64), 6 => 1u64..1_500, 1 => Just(u64::MAX)],
        prop::collection::vec(any::<u32>(), 8),
    )
        .prop_map(|(n, seeds, arcs, sparse, stale, asks, targets, limit, order)| Scene {
            n,
            seeds,
            arcs,
            sparse,
            stale,
            asks,
            targets,
            limit,
            order,
        })
}

/// **Small graphs of a few units, where one unit decides**: a dozen accounts at
/// most, one seed member, arcs of one to three, requests of one to six. The
/// shapes a flow takes the wrong way (a path that blocks the last unit) are
/// found here a case in a few hundred and in `wide` a case in many thousands.
fn tight() -> impl Strategy<Value = Scene> {
    (
        4usize..=12,
        1u64..9,
        prop::collection::vec((0usize..64, 0usize..64, 1u64..4), 4..=40),
        prop::collection::vec((0usize..64, 1u64..7, any::<bool>()), 1..=3),
        prop::collection::vec(0usize..64, 1..=2),
        any::<u64>(),
        prop::collection::vec(any::<u32>(), 8),
    )
        .prop_map(|(n, seed, arcs, asks, targets, limit, order)| Scene {
            n,
            seeds: vec![(0, seed)],
            arcs,
            sparse: 1,
            stale: Vec::new(),
            asks: asks
                .into_iter()
                .map(|(debtor, amount, own)| Ask { debtor, amount, own })
                .collect(),
            targets,
            limit: limit % 12,
            order,
        })
}

fn scene() -> impl Strategy<Value = Scene> {
    prop_oneof![3 => wide(), 2 => tight()]
}

/// A scene's graph: the edges, the backers that cover them (and the stale ones
/// besides), the seed members, and the id space.
struct Graphs {
    edges: Edges,
    backers: Backers,
    seeds: Vec<(usize, u64)>,
    space: usize,
}

impl Scene {
    fn graphs(&self) -> Graphs {
        let n = self.n;
        let mut seeds: Vec<(usize, u64)> = Vec::new();
        for &(id, seed) in &self.seeds {
            let id = id % n;
            if !seeds.iter().any(|&(u, _)| u == id) {
                seeds.push((id, seed));
            }
        }
        seeds.sort_unstable();
        let mut edges = Edges::new();
        for &(c, d, w) in &self.arcs {
            let (c, d) = (c % n, d % n);
            if c != d {
                edges.insert((c, d), w);
            }
        }
        let mut backers = Backers::new();
        for &(c, d) in edges.keys() {
            backers.entry(d).or_default().push(c);
        }
        for &(c, d) in &self.stale {
            let (c, d) = (c % n, d % n);
            if c != d && !edges.contains_key(&(c, d)) {
                backers.entry(d).or_default().push(c);
            }
        }
        Graphs { edges, backers, seeds, space: n * self.sparse }
    }

    fn debtor(&self, a: &Ask) -> usize {
        a.debtor % self.n
    }

    fn targets(&self) -> Vec<usize> {
        let mut t: Vec<usize> = self.targets.iter().map(|&x| x % self.n).collect();
        t.sort_unstable();
        t.dedup();
        t
    }
}

/// What a property's run actually read, so a property that holds because it was
/// asked nothing shows (`the_draws_reach_what_the_properties_read`).
#[derive(Clone, Copy, Debug, Default)]
struct Reach {
    /// Reservations that took a hold: fixed, then on the pool.
    fixed: u32,
    pooled: u32,
    /// Withdrawals the pool carried.
    withdrawn: u32,
    /// Queries that answered something and queries limited below their answer.
    positive: u32,
    limited: u32,
    /// Raised arcs that added room somewhere.
    gained: u32,
}

impl std::ops::AddAssign for Reach {
    fn add_assign(&mut self, o: Reach) {
        self.fixed += o.fixed;
        self.pooled += o.pooled;
        self.withdrawn += o.withdrawn;
        self.positive += o.positive;
        self.limited += o.limited;
        self.gained += o.gained;
    }
}

// ------------------------------------------------------------ properties --

/// **A region answers what the whole build answers**, flow for flow and arc for
/// arc: the capacity and the write reach of a set of targets, to a limit and
/// without, and the exact hold a reservation takes, after each of a series of
/// reservations by debtors that may be seed members, with the debtor's own seed
/// counted and not.
fn region_matches_whole(s: &Scene) -> Result<Reach, TestCaseError> {
    let g = s.graphs();
    let (whole, region) = (Graph::whole(&g.edges), Graph::with_backers(&g.edges, &g.backers));
    let (mut rw, mut cw) = (Reservations::new(), Committed::new());
    let (mut rr, mut cr) = (Reservations::new(), Committed::new());
    let set = s.targets();
    let mut reach = Reach::default();
    for a in &s.asks {
        let debtor = s.debtor(a);
        let (hw, hr) = if a.own {
            (
                reserve_with_own_seed(whole, &mut rw, &mut cw, &g.seeds, debtor, g.space, a.amount),
                reserve_with_own_seed(region, &mut rr, &mut cr, &g.seeds, debtor, g.space, a.amount),
            )
        } else {
            (
                reserve(whole, &mut rw, &mut cw, &g.seeds, debtor, g.space, a.amount),
                reserve(region, &mut rr, &mut cr, &g.seeds, debtor, g.space, a.amount),
            )
        };
        reach.fixed += u32::from(hw.as_ref().is_some_and(|h| h.amount() > 0));
        prop_assert_eq!(hw, hr, "the region reserved another hold");
        for limit in [u64::MAX, s.limit] {
            let answered = capacity(whole, &rw, &cw, &g.seeds, &set, g.space, limit);
            reach.positive += u32::from(answered > 0);
            prop_assert_eq!(
                answered,
                capacity(region, &rr, &cr, &g.seeds, &set, g.space, limit),
                "the region answered another capacity"
            );
            prop_assert_eq!(
                capacity_with_own_seed(whole, &rw, &cw, &g.seeds, &set, g.space, limit),
                capacity_with_own_seed(region, &rr, &cr, &g.seeds, &set, g.space, limit),
                "the region answered another write reach"
            );
        }
    }
    prop_assert_eq!((rw, cw), (rr, cr), "the reservations parted");
    Ok(reach)
}

/// The same on the pool: a seed member's debt is a fixed hold and everybody
/// else's is drawn on the pool, rearranging it where that fits; the region
/// shifts the pool as the whole build does, a withdrawal takes the same
/// routes, and the pooled capacity is the same.
fn region_matches_whole_on_the_pool(s: &Scene) -> Result<Reach, TestCaseError> {
    let g = s.graphs();
    let (whole, region) = (Graph::whole(&g.edges), Graph::with_backers(&g.edges, &g.backers));
    let (mut hw, mut pw) = (Flow::default(), Flow::default());
    let (mut hr, mut pr) = (Flow::default(), Flow::default());
    let set = s.targets();
    let mut reach = Reach::default();
    let mut drawn: Vec<usize> = Vec::new();
    for a in &s.asks {
        let debtor = s.debtor(a);
        if g.seeds.iter().any(|&(u, _)| u == debtor) && !a.own {
            let (fw, fr) = (
                reserve(whole, &mut hw.arcs, &mut hw.seed, &g.seeds, debtor, g.space, a.amount),
                reserve(region, &mut hr.arcs, &mut hr.seed, &g.seeds, debtor, g.space, a.amount),
            );
            reach.fixed += u32::from(fw.is_some());
            prop_assert_eq!(fw, fr, "the region fixed another hold");
        } else {
            let (sw, sr) = (
                reserve_pooled_up_to(
                    whole,
                    &mut hw.arcs,
                    &mut hw.seed,
                    pw.as_pool(),
                    &g.seeds,
                    debtor,
                    g.space,
                    a.amount,
                    a.own,
                ),
                reserve_pooled_up_to(
                    region,
                    &mut hr.arcs,
                    &mut hr.seed,
                    pr.as_pool(),
                    &g.seeds,
                    debtor,
                    g.space,
                    a.amount,
                    a.own,
                ),
            );
            prop_assert_eq!(&sw, &sr, "the region shifted the pool otherwise");
            if sw.is_some() {
                drawn.push(debtor);
                reach.pooled += 1;
            }
        }
        if let Some(&d) = drawn.first() {
            let part = 1 + a.amount % 50;
            let (ww, wr) = (
                withdraw(whole, &mut hw.arcs, &mut hw.seed, pw.as_pool(), d, part),
                withdraw(region, &mut hr.arcs, &mut hr.seed, pr.as_pool(), d, part),
            );
            reach.withdrawn += u32::from(ww.is_some());
            prop_assert_eq!(ww, wr, "the region withdrew other routes");
        }
        for own in [false, true] {
            for limit in [u64::MAX, s.limit] {
                let answered = capacity_in(whole, hw.view(), &pw.arcs, &g.seeds, &set, g.space, limit, own);
                reach.positive += u32::from(answered > 0);
                prop_assert_eq!(
                    answered,
                    capacity_in(region, hr.view(), &pr.arcs, &g.seeds, &set, g.space, limit, own),
                    "the region answered another pooled capacity"
                );
            }
        }
    }
    prop_assert_eq!((&hw, &pw), (&hr, &pr), "the flows parted");
    Ok(reach)
}

/// **Reservations released in any order return both maps to where they
/// started.** A base of holds stands first; the requests that succeed are
/// released in the order the draw chooses, and the maps are the base's, with no
/// entry left at zero.
fn released_in_any_order_returns_to_the_start(s: &Scene) -> Result<Reach, TestCaseError> {
    let g = s.graphs();
    let graph = Graph::with_backers(&g.edges, &g.backers);
    let (mut reserved, mut committed) = (Reservations::new(), Committed::new());
    // The base: the first request, held for good, whatever it was.
    let (base, batch) = s.asks.split_at(1);
    for a in base {
        let _ = reserve(graph, &mut reserved, &mut committed, &g.seeds, s.debtor(a), g.space, a.amount);
    }
    let start = (reserved.clone(), committed.clone());
    let mut holds = Vec::new();
    for a in batch {
        let debtor = s.debtor(a);
        let held = if a.own {
            reserve_with_own_seed(graph, &mut reserved, &mut committed, &g.seeds, debtor, g.space, a.amount)
        } else {
            reserve(graph, &mut reserved, &mut committed, &g.seeds, debtor, g.space, a.amount)
        };
        if let Some(h) = held {
            prop_assert_eq!(h.amount(), a.amount, "a reservation holds what it was asked");
            holds.push(h);
        }
    }
    let mut order: Vec<usize> = (0..holds.len()).collect();
    order.sort_by_key(|&i| (s.order[i % s.order.len()], i));
    for i in order {
        release(&mut reserved, &mut committed, &holds[i]);
    }
    prop_assert_eq!((reserved, committed), start, "the maps are not where they started");
    Ok(Reach { fixed: holds.len() as u32, ..Reach::default() })
}

/// The pool a scene draws: every request that is not a seed member's fixed
/// hold, drawn as far as any arrangement carries it.
fn pooled(s: &Scene, g: &Graphs) -> (Flow, Flow, Vec<(usize, u64)>) {
    let graph = Graph::with_backers(&g.edges, &g.backers);
    let (mut total, mut pool) = (Flow::default(), Flow::default());
    let mut drawn: Vec<(usize, u64)> = Vec::new();
    for a in &s.asks {
        let debtor = s.debtor(a);
        if g.seeds.iter().any(|&(u, _)| u == debtor) && !a.own {
            let _ = reserve(graph, &mut total.arcs, &mut total.seed, &g.seeds, debtor, g.space, a.amount);
        } else if let Some(shift) = reserve_pooled_up_to(
            graph,
            &mut total.arcs,
            &mut total.seed,
            pool.as_pool(),
            &g.seeds,
            debtor,
            g.space,
            a.amount,
            a.own,
        ) {
            drawn.push((debtor, shift.seed.iter().map(|&(_, x)| x).sum()));
        }
    }
    (total, pool, drawn)
}

/// **`withdraw` then `restore` is the identity**: on the pool and the total
/// both, for any debtor and any amount, whether the pool carried it (and the
/// routes taken are exactly what was asked) or did not (and nothing moved).
fn withdraw_then_restore_is_the_identity(s: &Scene) -> Result<Reach, TestCaseError> {
    let g = s.graphs();
    let graph = Graph::with_backers(&g.edges, &g.backers);
    let (mut total, mut pool, drawn) = pooled(s, &g);
    let before = (total.clone(), pool.clone());
    let mut reach = Reach { pooled: drawn.len() as u32, ..Reach::default() };
    let mut debtors: Vec<(usize, u64)> = drawn;
    debtors.extend(s.asks.iter().map(|a| (s.debtor(a), a.amount)));
    for (debtor, owes) in debtors {
        for amount in [owes, owes / 2 + 1, s.limit.min(owes.saturating_mul(2))] {
            let took = withdraw(graph, &mut total.arcs, &mut total.seed, pool.as_pool(), debtor, amount);
            if let Some(w) = took {
                prop_assert_eq!(w.held.amount(), amount, "a withdrawal takes what it was asked");
                restore(&mut total.arcs, &mut total.seed, pool.as_pool(), &w);
                reach.withdrawn += u32::from(amount > 0);
            }
            prop_assert_eq!((&total, &pool), (&before.0, &before.1), "the flows are not where they were");
        }
    }
    Ok(reach)
}

/// **A limited query answers the least of its limit and the full answer**, on
/// the whole build and on a region, forward and on the pool, with the target's
/// own seed counted and not, with holds standing.
fn a_limited_query_is_the_least_of_its_limit_and_the_full_answer(s: &Scene) -> Result<Reach, TestCaseError> {
    let g = s.graphs();
    let set = s.targets();
    let (total, pool, drawn) = pooled(s, &g);
    let mut reach = Reach { pooled: drawn.len() as u32, ..Reach::default() };
    for graph in [Graph::whole(&g.edges), Graph::with_backers(&g.edges, &g.backers)] {
        for own in [false, true] {
            let full = capacity_in(graph, total.view(), &pool.arcs, &g.seeds, &set, g.space, u64::MAX, own);
            reach.positive += u32::from(full > 0);
            for limit in [0, 1, full.saturating_sub(1), full, full.saturating_add(1), s.limit] {
                reach.limited += u32::from(limit < full);
                prop_assert_eq!(
                    capacity_in(graph, total.view(), &pool.arcs, &g.seeds, &set, g.space, limit, own),
                    full.min(limit),
                    "pooled, own seed {}, limit {}",
                    own,
                    limit
                );
            }
        }
        let forward = capacity(graph, &total.arcs, &total.seed, &g.seeds, &set, g.space, u64::MAX);
        let with_own = capacity_with_own_seed(graph, &total.arcs, &total.seed, &g.seeds, &set, g.space, u64::MAX);
        reach.positive += u32::from(forward > 0) + u32::from(with_own > 0);
        for limit in [0, 1, forward.saturating_sub(1), forward, forward.saturating_add(1), s.limit] {
            reach.limited += u32::from(limit < forward);
            prop_assert_eq!(
                capacity(graph, &total.arcs, &total.seed, &g.seeds, &set, g.space, limit),
                forward.min(limit),
                "forward, limit {}",
                limit
            );
            prop_assert_eq!(
                capacity_with_own_seed(graph, &total.arcs, &total.seed, &g.seeds, &set, g.space, limit),
                with_own.min(limit),
                "forward with the own seed, limit {}",
                limit
            );
        }
    }
    Ok(reach)
}

/// **A reservation on the pool leaves exactly what it did not take.** The only
/// debtor on the pool, drawing `amount` where it fits: the most it could draw
/// afterwards, the pool movable, is what it could before less `amount`. That
/// is the textbook residual, so it holds on every graph.
///
/// It is the pooled reading that is exact. A fixed hold is searched forward
/// only, so what a forward reservation leaves is at most what the textbook
/// leaves, and equal only where the flow it took could be extended to a
/// maximum one without cancelling any of it; that is why the pool exists, and
/// why the forward reading is not held to this.
fn a_pooled_reservation_leaves_what_it_did_not_take(s: &Scene) -> Result<Reach, TestCaseError> {
    let g = s.graphs();
    let graph = Graph::with_backers(&g.edges, &g.backers);
    let mut reach = Reach::default();
    for a in &s.asks {
        let debtor = s.debtor(a);
        let (mut total, mut pool) = (Flow::default(), Flow::default());
        let before = capacity_in(graph, total.view(), &pool.arcs, &g.seeds, &[debtor], g.space, u64::MAX, a.own);
        let shift = reserve_pooled(
            graph,
            &mut total.arcs,
            &mut total.seed,
            pool.as_pool(),
            &g.seeds,
            debtor,
            g.space,
            a.amount,
            a.own,
        );
        let Some(shift) = shift else { continue };
        let drew: u64 = shift.seed.iter().map(|&(_, x)| x).sum();
        prop_assert_eq!(drew, a.amount, "a reservation draws what it was asked");
        prop_assert!(before >= a.amount, "a reservation was carried past what the debtor could draw");
        let after = capacity_in(graph, total.view(), &pool.arcs, &g.seeds, &[debtor], g.space, u64::MAX, a.own);
        prop_assert_eq!(after, before - a.amount, "debtor {}, before {}, drew {}", debtor, before, a.amount);
        reach.pooled += 1;
        reach.positive += u32::from(after > 0);
    }
    Ok(reach)
}

/// **Raising one arc's weight never lowers a capacity**, forward and on the
/// pool, for any set of targets and either reading of the target's own seed,
/// with the holds that stood on the lower graph still standing: a stake
/// raised is room added, and a hold within the lower stake is within the
/// higher.
fn raising_an_arc_never_lowers_a_capacity(s: &Scene) -> Result<Reach, TestCaseError> {
    let g = s.graphs();
    let graph = Graph::with_backers(&g.edges, &g.backers);
    let (total, pool, _) = pooled(s, &g);
    // The arc to raise, and by how much: a standing one, or a new one into the
    // first target.
    let by = [1, 7, 1_000, 100_000, MAX_AMOUNT_MINOR][(s.limit % 5) as usize];
    let standing = g.edges.keys().nth(s.asks[0].debtor % g.edges.len().max(1)).copied();
    let (c, d) = match standing {
        Some(arc) if s.limit.is_multiple_of(2) => arc,
        _ => (s.asks[0].debtor % s.n, s.targets()[0]),
    };
    if c == d {
        return Ok(Reach::default());
    }
    let mut raised = g.edges.clone();
    let w = raised.entry((c, d)).or_insert(0);
    *w = w.saturating_add(by).min(MAX_AMOUNT_MINOR);
    let mut backers = g.backers.clone();
    if !backers.get(&d).is_some_and(|b| b.contains(&c)) {
        backers.entry(d).or_default().push(c);
    }
    let higher = Graph::with_backers(&raised, &backers);
    let set = s.targets();
    let mut reach = Reach::default();
    for limit in [u64::MAX, s.limit] {
        let (up, down) = (
            capacity(higher, &total.arcs, &total.seed, &g.seeds, &set, g.space, limit),
            capacity(graph, &total.arcs, &total.seed, &g.seeds, &set, g.space, limit),
        );
        reach.gained += u32::from(up > down);
        reach.positive += u32::from(down > 0);
        prop_assert!(up >= down, "a raised arc lowered the forward capacity");
        prop_assert!(
            capacity_with_own_seed(higher, &total.arcs, &total.seed, &g.seeds, &set, g.space, limit)
                >= capacity_with_own_seed(graph, &total.arcs, &total.seed, &g.seeds, &set, g.space, limit),
            "a raised arc lowered the write reach"
        );
        for own in [false, true] {
            prop_assert!(
                capacity_in(higher, total.view(), &pool.arcs, &g.seeds, &set, g.space, limit, own)
                    >= capacity_in(graph, total.view(), &pool.arcs, &g.seeds, &set, g.space, limit, own),
                "a raised arc lowered the pooled capacity (own seed {})",
                own
            );
        }
    }
    Ok(reach)
}

/// **The maximum flow, found the plainest way there is**: Edmonds-Karp over
/// a map of residual capacities, in sums that cannot wrap. It shares nothing
/// with the kernel's search but the graph it is handed.
fn max_flow(arcs: &BTreeMap<(usize, usize), u128>, from: usize, to: usize) -> u128 {
    let mut residual = arcs.clone();
    let mut next: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for &(u, v) in arcs.keys() {
        next.entry(u).or_default().push(v);
        next.entry(v).or_default().push(u);
        residual.entry((v, u)).or_insert(0);
    }
    let mut total = 0u128;
    loop {
        let mut parent: BTreeMap<usize, usize> = BTreeMap::from([(from, from)]);
        let mut queue = std::collections::VecDeque::from([from]);
        while let Some(u) = queue.pop_front() {
            for &v in next.get(&u).map(Vec::as_slice).unwrap_or(&[]) {
                if !parent.contains_key(&v) && residual.get(&(u, v)).copied().unwrap_or(0) > 0 {
                    parent.insert(v, u);
                    queue.push_back(v);
                }
            }
        }
        if !parent.contains_key(&to) {
            return total;
        }
        let mut push = u128::MAX;
        let mut v = to;
        while v != from {
            let u = parent[&v];
            push = push.min(residual[&(u, v)]);
            v = u;
        }
        let mut v = to;
        while v != from {
            let u = parent[&v];
            *residual.get_mut(&(u, v)).expect("an arc") -= push;
            *residual.entry((v, u)).or_insert(0) += push;
            v = u;
        }
        total += push;
    }
}

/// The network a reading is: the seed arcs less what each has committed
/// (the targets' own left out unless `own`), every stake less what is held on
/// it, the pool's flow as a reverse arc where `reroute`, and the targets into
/// a sink.
fn network(
    g: &Graphs,
    held: (&Reservations, &Committed),
    pool: Option<&Reservations>,
    targets: &[usize],
    own: bool,
) -> BTreeMap<(usize, usize), u128> {
    let (source, sink) = (g.space, g.space + 1);
    let mut arcs: BTreeMap<(usize, usize), u128> = BTreeMap::new();
    for &(u, seed) in &g.seeds {
        if own || !targets.contains(&u) {
            let free = u128::from(seed.saturating_sub(held.1.get(&u).copied().unwrap_or(0)));
            *arcs.entry((source, u)).or_insert(0) += free;
        }
    }
    for (&(c, d), &w) in &g.edges {
        let free = u128::from(w.saturating_sub(held.0.get(&(c, d)).copied().unwrap_or(0)));
        *arcs.entry((c, d)).or_insert(0) += free;
        if let Some(carried) = pool.and_then(|p| p.get(&(c, d))) {
            *arcs.entry((d, c)).or_insert(0) += u128::from(*carried);
        }
    }
    for &t in targets {
        arcs.insert((t, sink), u128::MAX / 4);
    }
    arcs
}

/// **Capacity is the maximum flow**, as an independent search finds it: the
/// forward reading over what is held, the write reach, and the pooled reading,
/// which is the same network with the pool's flow as reverse arcs wherever the
/// targets allow it. Without this the properties above hold the kernel to
/// itself and to what a search with fewer ideas would answer, and not to the
/// definition.
fn capacity_is_the_maximum_flow(s: &Scene) -> Result<Reach, TestCaseError> {
    let g = s.graphs();
    let graph = Graph::with_backers(&g.edges, &g.backers);
    let set = s.targets();
    let (total, pool, drawn) = pooled(s, &g);
    let mut reach = Reach { pooled: drawn.len() as u32, ..Reach::default() };
    let (source, sink) = (g.space, g.space + 1);
    let flow = |own: bool, pool: Option<&Reservations>| {
        let found = max_flow(&network(&g, total.view(), pool, &set, own), source, sink);
        u64::try_from(found).unwrap_or(u64::MAX)
    };
    for own in [false, true] {
        let forward = flow(own, None);
        reach.positive += u32::from(forward > 0);
        let kernel = if own {
            capacity_with_own_seed(graph, &total.arcs, &total.seed, &g.seeds, &set, g.space, u64::MAX)
        } else {
            capacity(graph, &total.arcs, &total.seed, &g.seeds, &set, g.space, u64::MAX)
        };
        prop_assert_eq!(kernel, forward, "own seed {}: the forward capacity is not the maximum flow", own);
        let movable = own || !set.iter().any(|t| g.seeds.iter().any(|&(u, _)| u == *t));
        let pooled_flow = flow(own, movable.then_some(&pool.arcs));
        let kernel = capacity_in(graph, total.view(), &pool.arcs, &g.seeds, &set, g.space, u64::MAX, own);
        prop_assert_eq!(kernel, pooled_flow, "own seed {}: the pooled capacity is not the maximum flow", own);
        reach.limited += u32::from(pooled_flow > forward);
    }
    Ok(reach)
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn a_region_build_answers_what_the_whole_build_answers_for_capacity_and_for_reserve(s in scene()) {
        region_matches_whole(&s)?;
    }

    #[test]
    fn on_the_pool_a_region_build_answers_what_the_whole_build_answers(s in scene()) {
        region_matches_whole_on_the_pool(&s)?;
    }

    #[test]
    fn reservations_released_in_any_order_return_both_maps_to_where_they_started(s in scene()) {
        released_in_any_order_returns_to_the_start(&s)?;
    }

    #[test]
    fn withdraw_then_restore_is_the_identity_on_the_pool_and_the_total(s in scene()) {
        withdraw_then_restore_is_the_identity(&s)?;
    }

    #[test]
    fn a_limited_query_answers_the_least_of_its_limit_and_the_full_answer(s in scene()) {
        a_limited_query_is_the_least_of_its_limit_and_the_full_answer(&s)?;
    }

    #[test]
    fn a_pooled_reservation_leaves_exactly_what_it_did_not_take(s in scene()) {
        a_pooled_reservation_leaves_what_it_did_not_take(&s)?;
    }

    #[test]
    fn raising_an_arcs_weight_never_lowers_a_capacity(s in scene()) {
        raising_an_arc_never_lowers_a_capacity(&s)?;
    }

    #[test]
    fn capacity_is_the_maximum_flow_an_independent_search_finds(s in scene()) {
        capacity_is_the_maximum_flow(&s)?;
    }
}

/// Draw `count` scenes from the test's own seed.
fn draws(count: usize) -> Vec<Scene> {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::new(config());
    (0..count)
        .map(|_| scene().new_tree(&mut runner).expect("a scene").current())
        .collect()
}

/// The draw reaches both sides of the dense cut-off: some scenes have fewer
/// accounts named than a sixteenth of the id space (the region build is what
/// answers them) and some have more (the whole build is), so both are read.
/// Counted from the draw itself, not assumed from the strategy.
#[test]
fn the_draw_sits_on_both_sides_of_the_dense_cut_off() {
    let (mut sparse, mut dense) = (0u32, 0u32);
    for s in draws(300) {
        let g = s.graphs();
        let named: BTreeSet<usize> = g.backers.keys().chain(g.backers.values().flatten()).copied().collect();
        if named.len() * 16 >= g.space {
            dense += 1;
        } else {
            sparse += 1;
        }
    }
    assert!(sparse > 30 && dense > 30, "the draw is one-sided: {sparse} sparse, {dense} dense");
}

/// **No property holds because it was asked nothing**: over the draw, each read
/// reservations that took a hold, fixed and on the pool, withdrawals the pool
/// carried, queries that answered something and queries cut below their answer,
/// and raised arcs that added room.
#[test]
fn the_draws_reach_what_the_properties_read() {
    let scenes = draws(300);
    let sum = |f: &dyn Fn(&Scene) -> Result<Reach, TestCaseError>| {
        let mut total = Reach::default();
        for s in &scenes {
            total += f(s).expect("the property holds");
        }
        total
    };
    let region = sum(&region_matches_whole);
    assert!(region.fixed > 100 && region.positive > 200, "the region property read little: {region:?}");
    let on_the_pool = sum(&region_matches_whole_on_the_pool);
    assert!(
        on_the_pool.fixed > 5 && on_the_pool.pooled > 100 && on_the_pool.withdrawn > 20 && on_the_pool.positive > 200,
        "the pooled region property read little: {on_the_pool:?}"
    );
    let released = sum(&released_in_any_order_returns_to_the_start);
    assert!(released.fixed > 100, "the release property released little: {released:?}");
    let restored = sum(&withdraw_then_restore_is_the_identity);
    assert!(restored.pooled > 100 && restored.withdrawn > 100, "the restore property restored little: {restored:?}");
    let limited = sum(&a_limited_query_is_the_least_of_its_limit_and_the_full_answer);
    assert!(limited.positive > 300 && limited.limited > 300, "the limit property cut little: {limited:?}");
    let left = sum(&a_pooled_reservation_leaves_what_it_did_not_take);
    assert!(left.pooled > 100 && left.positive > 20, "the residual property read little: {left:?}");
    let raised = sum(&raising_an_arc_never_lowers_a_capacity);
    assert!(raised.gained > 20 && raised.positive > 100, "the monotone property raised little: {raised:?}");
    let oracle = sum(&capacity_is_the_maximum_flow);
    assert!(
        oracle.positive > 150 && oracle.pooled > 100 && oracle.limited > 5,
        "the oracle property compared little (pooled readings above forward ones: {}): {oracle:?}",
        oracle.limited
    );
}

/// **Why the residual property is the pool's and not the forward reading's.**
/// A hold is searched forward only, so the flow a reservation takes may block
/// room the textbook residual would still have: the same graph and the same
/// request, drawn on the pool, leave exactly what was not taken.
///
/// Seed member 0 declares 6; the debtor 8 is reached by 0→1→8, 0→2→8,
/// 0→9→5→1→8, 0→9→5→7→8 and 0→10→3→1→8, and the whole six units can be
/// carried. Five are asked: the forward reservation takes two of them through
/// 5→1→8, which leaves the last unit with nowhere to go (0→10→3→1→8 meets a
/// full 1→8, 0→9→5→7→8 a full 9→5), and the pool arranges the five so that one
/// stays.
#[test]
fn a_fixed_hold_can_leave_less_than_the_textbook_residual_and_the_pool_does_not() {
    let edges: Edges = [
        ((0, 1), 1),
        ((0, 2), 2),
        ((0, 9), 2),
        ((0, 10), 1),
        ((1, 8), 3),
        ((2, 8), 2),
        ((3, 1), 1),
        ((3, 4), 1),
        ((5, 1), 2),
        ((5, 7), 1),
        ((7, 8), 1),
        ((9, 5), 2),
        ((10, 3), 1),
    ]
    .into();
    let seeds = vec![(0usize, 6u64)];
    let (debtor, n, asked) = (8usize, 12usize, 5u64);
    let none = (Reservations::new(), Committed::new());
    assert_eq!(capacity(&edges, &none.0, &none.1, &seeds, &[debtor], n, u64::MAX), 6, "six units can be carried");

    let (mut reserved, mut committed) = none.clone();
    let held = reserve(&edges, &mut reserved, &mut committed, &seeds, debtor, n, asked).expect("five are carried");
    assert_eq!(held.amount(), asked);
    let forward = capacity(&edges, &reserved, &committed, &seeds, &[debtor], n, u64::MAX);
    assert_eq!(forward, 0, "the forward residual of what is left");

    let (mut total, mut pool) = (Flow::default(), Flow::default());
    let drew =
        reserve_pooled(&edges, &mut total.arcs, &mut total.seed, pool.as_pool(), &seeds, debtor, n, asked, false)
            .expect("five are carried");
    assert_eq!(drew.seed.iter().map(|&(_, a)| a).sum::<u64>(), asked);
    let pooled = capacity_in(&edges, total.view(), &pool.arcs, &seeds, &[debtor], n, u64::MAX, false);
    assert_eq!(pooled, 1, "the pooled residual of the same graph and the same request: what was not taken");
}
