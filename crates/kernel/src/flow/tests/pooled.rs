//! Tests of the pooled flow: a withdrawal and its restore, the order of the draws, and the
//! budget on the preferred-source walk.

use std::collections::{BTreeMap, BTreeSet};

use crate::flow::held::decompose;
use crate::flow::pooled::{capacity_in, reserve_pooled, restore, withdraw, withdraw_preferring};
use crate::flow::queries::capacity_of;
use crate::flow::stake::{committed_total, seed_floor};
use crate::flow::{reserve, Committed, Edges, Flow, PoolMut, Reservations, SeedMembers};

use super::{back, cut, founded, Rng, SEED};

/// **A pooled reservation whose change the maps cannot carry refuses, with
/// both maps as they were.** D draws 10 on the pool through S → A → D; the
/// total is corrupted to say A → D carries 3. A request into T fits only by
/// cancelling A → D's pooled 10 (S → B → D → A → T), which takes the total
/// on A → D to minus 7: refused, nothing written. Cast through an `i64`,
/// the total wrapped to nearly `2^64` and the reservation succeeded.
///
/// Mutation that bites: write each change as `(entry as i64 + moved) as
/// u64` in `reserve_pooled_inner`; it answers `Some` with a wrapped arc.
#[test]
fn a_pooled_reservation_the_maps_cannot_carry_refuses_and_writes_nothing() {
    let (s, a, b, d, t) = (0usize, 1, 2, 3, 4);
    let edges: Edges = [((s, a), 10), ((s, b), 10), ((a, d), 10), ((b, d), 10), ((a, t), 10)].into();
    let mut reserved: Reservations = [((s, a), 10), ((a, d), 3)].into();
    let mut committed: Committed = [(s, 10)].into();
    let mut pool_arcs: Reservations = [((s, a), 10), ((a, d), 10)].into();
    let mut pool_seed: Committed = [(s, 10)].into();
    let before = (reserved.clone(), committed.clone(), pool_arcs.clone(), pool_seed.clone());
    let got = reserve_pooled(
        &edges,
        &mut reserved,
        &mut committed,
        PoolMut { arcs: &mut pool_arcs, seed: &mut pool_seed },
        &[(s, 100)],
        t,
        5,
        10,
        false,
    );
    assert_eq!(got, None, "refused");
    assert_eq!((reserved, committed, pool_arcs, pool_seed), before, "and nothing written");
}

/// The gadget of `one_hold_can_strand_…`, rebuilt: `(edges, seeds, xs, y, n)`.
fn strand_gadget(k: usize, a: u64) -> (Edges, Vec<(usize, u64)>, Vec<usize>, usize, usize) {
    let u = 0;
    let mut next = 1;
    let mut id = || {
        next += 1;
        next - 1
    };
    let mut e = Edges::new();
    let (p, q): (Vec<usize>, Vec<usize>) = (0..k).map(|_| (id(), id())).unzip();
    let (xs, y): (Vec<usize>, usize) = ((0..k).map(|_| id()).collect(), id());
    e.insert((u, p[0]), a);
    for i in 0..k {
        e.insert((p[i], q[i]), a);
        e.insert((q[i], xs[i]), a);
        if i + 1 < k {
            e.insert((q[i], p[i + 1]), a);
        }
    }
    e.insert((q[k - 1], y), a);
    let mut chain = |from: usize, to: usize, len: usize| {
        let mut at = from;
        for _ in 0..len {
            let hop = id();
            e.insert((at, hop), a);
            at = hop;
        }
        e.insert((at, to), a);
    };
    for (i, &entry) in p.iter().enumerate() {
        chain(u, entry, 2 * i + 1);
    }
    chain(u, y, 2 * k + 1);
    (e, vec![(u, (k as u64 + 1) * a)], xs, y, next)
}

/// The pool delivers exactly `drawn` to each node and is conserved
/// everywhere else; it is a part of the total, and the total sits inside
/// the stakes and the seeds.
fn pool_is_a_flow(e: &Edges, seeds: &SeedMembers, held: &Flow, pool: &Flow, drawn: &BTreeMap<usize, u64>) {
    let mut balance: BTreeMap<usize, i128> = BTreeMap::new();
    for (&u, &c) in &pool.seed {
        *balance.entry(u).or_default() += c as i128;
    }
    for (&(c, d), &f) in &pool.arcs {
        *balance.entry(d).or_default() += f as i128;
        *balance.entry(c).or_default() -= f as i128;
    }
    let nodes: BTreeSet<usize> = balance.keys().chain(drawn.keys()).copied().collect();
    for v in nodes {
        let want = drawn.get(&v).copied().unwrap_or(0) as i128;
        assert_eq!(balance.get(&v).copied().unwrap_or(0), want, "node {v}: the pool delivers what it drew");
    }
    for (k, &f) in &pool.arcs {
        assert!(f <= held.arcs.get(k).copied().unwrap_or(0), "arc {k:?}: pooled {f} outside the total");
    }
    for (u, &f) in &pool.seed {
        assert!(f <= held.seed.get(u).copied().unwrap_or(0), "seed {u}: pooled {f} outside the total");
    }
    for (k, &f) in &held.arcs {
        assert!(f <= e.get(k).copied().unwrap_or(0), "arc {k:?} carries {f} over its stake");
    }
    for &(u, seed) in seeds {
        let f = held.seed.get(&u).copied().unwrap_or(0);
        assert!(f <= seed, "seed {u} commits {f} of {seed}");
    }
}

/// **On the pool, a region reaches its cut in either order.** The gadget
/// that leaves the region at `a` of `(k + 1) a` when Y borrows first: Y's
/// flow is moved onto its own longer route by the first X that needs a
/// crossing, and every X fits. Nobody's draw moved — only its arcs.
///
/// Mutation that bites: drop the second phase of `Network::flow_all`.
#[test]
fn on_the_pool_a_region_reaches_its_cut_in_either_order() {
    const K: usize = 4;
    const A: u64 = 10_000;
    let (e, seeds, xs, y, n) = strand_gadget(K, A);
    let mut y_first = vec![y];
    y_first.extend(&xs);
    let mut x_first = xs.clone();
    x_first.push(y);
    for order in [x_first, y_first] {
        let (mut held, mut pool) = (Flow::default(), Flow::default());
        let mut drawn = BTreeMap::new();
        for &d in &order {
            assert!(
                reserve_pooled(&e, &mut held.arcs, &mut held.seed, pool.as_pool(), &seeds, d, n, A, false).is_some(),
                "{d} fits in order {order:?}"
            );
            *drawn.entry(d).or_insert(0) += A;
            pool_is_a_flow(&e, &seeds, &held, &pool, &drawn);
        }
        assert_eq!(pool.seed.values().sum::<u64>(), (K as u64 + 1) * A, "the whole cut, in order {order:?}");
        assert_eq!(held, pool, "nothing fixed");
    }
}

/// **A seed member's debt is never searched with the pool movable.** U has
/// lent its own seed to B through the pool; V backs B too, and nobody
/// backs U. Reversing B's flow would reach U by cancelling U → B — and the
/// unit it delivers is the one U's own seed arc put there, which the
/// credit reading excludes. Forward, U has nothing; so it must read
/// nothing, and be refused.
///
/// Mutation that bites: make `may_reroute` return `true`.
#[test]
fn a_seed_members_own_seed_never_reaches_it_through_the_pool() {
    let (u, v, b, n) = (0, 1, 2, 3);
    let seeds = [(u, 100), (v, 100)];
    let mut e = Edges::new();
    e.insert((u, b), 100);
    e.insert((v, b), 100);
    let (mut held, mut pool) = (Flow::default(), Flow::default());
    reserve_pooled(&e, &mut held.arcs, &mut held.seed, pool.as_pool(), &seeds, b, n, 100, false).expect("B draws");
    assert_eq!(pool.seed.get(&u), Some(&100), "U's seed carries B, the first seed arc searched");
    assert_eq!(capacity_in(&e, held.view(), &pool.arcs, &seeds, &[u], n, u64::MAX, false), 0, "nothing reaches U");
    assert!(
        reserve_pooled(&e, &mut held.arcs, &mut held.seed, pool.as_pool(), &seeds, u, n, 1, false).is_none(),
        "not pooled"
    );
    assert!(reserve(&e, &mut held.arcs, &mut held.seed, &seeds, u, n, 1).is_none(), "nor fixed");
    // The write reading counts U's own seed, so there moving is harmless.
    assert!(capacity_in(&e, held.view(), &pool.arcs, &seeds, &[u], n, u64::MAX, true) >= 100);
}

/// **A withdrawal takes routes into the debtor and leaves a flow.** After
/// the rerouted gadget, Y's draw comes out as routes ending at Y, the pool
/// left delivers exactly the X's, and asking for more than Y drew is
/// refused with both flows untouched.
#[test]
fn a_withdrawal_takes_routes_into_the_debtor_and_leaves_a_flow() {
    const K: usize = 3;
    const A: u64 = 700;
    let (e, seeds, xs, y, n) = strand_gadget(K, A);
    let (mut held, mut pool) = (Flow::default(), Flow::default());
    let mut drawn = BTreeMap::new();
    for &d in std::iter::once(&y).chain(&xs) {
        reserve_pooled(&e, &mut held.arcs, &mut held.seed, pool.as_pool(), &seeds, d, n, A, false).expect("fits");
        *drawn.entry(d).or_insert(0) += A;
    }
    let before = (held.clone(), pool.clone());
    assert!(withdraw(&e, &mut held.arcs, &mut held.seed, pool.as_pool(), y, A + 1).is_none(), "more than Y drew");
    assert_eq!((held.clone(), pool.clone()), before, "a refused withdrawal changes nothing");
    let part = withdraw(&e, &mut held.arcs, &mut held.seed, pool.as_pool(), y, 300)
        .expect("a part")
        .held;
    assert_eq!(part.amount(), 300);
    let d = decompose(&part, y).expect("routes into Y");
    assert!(d.paths.iter().all(|p| p.arcs.last().map(|&(_, b)| b) == Some(y)));
    *drawn.get_mut(&y).unwrap() -= 300;
    pool_is_a_flow(&e, &seeds, &held, &pool, &drawn);
    // Pinned: the routes go back into the total as a fixed hold, and the
    // pool no longer carries them.
    let mut pinned = held.clone();
    for &(key, a) in &part.edges {
        *pinned.arcs.entry(key).or_insert(0) += a;
    }
    for &(u, a) in &part.seed {
        *pinned.seed.entry(u).or_insert(0) += a;
    }
    pool_is_a_flow(&e, &seeds, &pinned, &pool, &drawn);
    withdraw(&e, &mut held.arcs, &mut held.seed, pool.as_pool(), y, A - 300).expect("the rest");
    drawn.remove(&y);
    pool_is_a_flow(&e, &seeds, &held, &pool, &drawn);
}

/// **A withdrawal put back is the flow it was.** The walk from `d` meets
/// the circulation `a → b → a` before the seed route and cancels it, which
/// empties two keys; `restore` must bring back the route and the
/// circulation, those keys included.
///
/// Mutation that bites: skip `withdrawn.cancelled` in `restore`; both maps
/// then lack the circulation.
#[test]
fn a_withdrawal_put_back_is_the_flow_it_was() {
    let (b, a, d, u) = (0usize, 1usize, 3usize, 5usize);
    let arcs = [((u, a), 100u64), ((a, b), 50), ((b, a), 50), ((a, d), 100)];
    let mut e = Edges::new();
    let (mut held, mut pool) = (Flow::default(), Flow::default());
    for (k, w) in arcs {
        e.insert(k, w);
        held.arcs.insert(k, w);
        pool.arcs.insert(k, w);
    }
    held.seed.insert(u, 100);
    pool.seed.insert(u, 100);
    let before = (held.clone(), pool.clone());
    let w = withdraw(&e, &mut held.arcs, &mut held.seed, pool.as_pool(), d, 60).expect("d draws 100");
    assert_eq!(w.held.amount(), 60);
    assert!(!w.cancelled.is_empty(), "the walk met the circulation first");
    assert!(!held.arcs.contains_key(&(a, b)), "and emptied its keys");
    restore(&mut held.arcs, &mut held.seed, pool.as_pool(), &w);
    assert_eq!((held, pool), before, "put back exactly");
}

/// **The preferred-source walk spends the withdrawal's step budget.** A
/// source that carries pooled seed but cannot reach the debtor still has
/// its forward search run in full, through a dead end of `M` nodes, for
/// every entry of the preference list that names it; the list is the
/// caller's, so the work is bounded only if the forward search counts
/// against the budget the backward walk counts against. Forty such
/// entries cost more than the budget allows, so the withdrawal is refused
/// with both maps as they were, though the debtor's own source carries
/// the amount. One entry, which the budget holds, takes the same routes
/// as no preference at all.
///
/// Mutation that bites: drop the step count from the forward search; the
/// withdrawal then answers, having done the work the budget is there to
/// refuse.
#[test]
fn the_preferred_source_walk_counts_against_the_step_budget() {
    const M: usize = 20;
    let (s, u, d) = (0usize, 1000usize, 1001usize);
    let mut e = Edges::new();
    let (mut held, mut pool) = (Flow::default(), Flow::default());
    let mut arcs: Vec<((usize, usize), u64)> = (0..M).map(|i| ((i, i + 1), 1)).collect();
    arcs.push(((u, d), 10));
    for (k, w) in arcs {
        e.insert(k, w);
        held.arcs.insert(k, w);
        pool.arcs.insert(k, w);
    }
    for (v, w) in [(s, 1u64), (u, 10)] {
        held.seed.insert(v, w);
        pool.seed.insert(v, w);
    }
    let before = (held.clone(), pool.clone());
    let many = vec![(s, 1u64); 40];
    let refused = withdraw_preferring(&e, &mut held.arcs, &mut held.seed, pool.as_pool(), d, 5, &many);
    assert!(refused.is_none(), "forty full searches of a dead end are past the budget");
    assert_eq!((held.clone(), pool.clone()), before, "a refused withdrawal changes nothing");
    let one = withdraw_preferring(&e, &mut held.arcs, &mut held.seed, pool.as_pool(), d, 5, &[(s, 1)])
        .expect("one search is within the budget");
    let plain = {
        let (mut h, mut p) = before.clone();
        withdraw(&e, &mut h.arcs, &mut h.seed, p.as_pool(), d, 5).expect("the debtor's own source carries it")
    };
    assert_eq!(one, plain, "within the budget the preference changes nothing here");
}

/// **On the pool the total a region draws is the same in every order**,
/// over random graphs, when every request is the same size and every stake
/// is a whole multiple of it: each
/// request is refused only if no arrangement fits it, and once refused it
/// stays refused as others draw, so every order ends at the same total.
/// With unequal requests it does not (the test below holds the case).
/// The forward-only reservation, over the same requests, is read beside it
/// and differs on some graphs. Every step keeps the pool a flow.
#[test]
fn on_the_pool_the_total_drawn_does_not_depend_on_the_order() {
    const U: u64 = 100;
    let mut differs = 0;
    for trial in 0..300u64 {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ (trial + 1).wrapping_mul(0x2545_F491_4F6C_DD1D));
        let n = 10 + rng.below(6) as usize;
        let seeds: Vec<(usize, u64)> = (0..2).map(|u| (u, U * (2 + rng.below(4)))).collect();
        let mut e = Edges::new();
        for _ in 0..(n * 2 + rng.below(n as u64) as usize) {
            let (c, d) = (rng.below(n as u64) as usize, 2 + rng.below(n as u64 - 2) as usize);
            if c != d {
                e.insert((c, d), U * (1 + rng.below(3)));
            }
        }
        let mut requests: Vec<usize> = Vec::new();
        for d in 2..n {
            for _ in 0..rng.below(3) {
                requests.push(d);
            }
        }
        let mut totals = BTreeSet::new();
        let mut forward = BTreeSet::new();
        for _ in 0..4 {
            for i in (1..requests.len()).rev() {
                let j = rng.below(i as u64 + 1) as usize;
                requests.swap(i, j);
            }
            let (mut held, mut pool) = (Flow::default(), Flow::default());
            let mut drawn = BTreeMap::new();
            for &d in &requests {
                if reserve_pooled(&e, &mut held.arcs, &mut held.seed, pool.as_pool(), &seeds, d, n, U, false).is_some()
                {
                    *drawn.entry(d).or_insert(0) += U;
                }
                pool_is_a_flow(&e, &seeds, &held, &pool, &drawn);
            }
            totals.insert(drawn.values().sum::<u64>());
            let (mut r, mut c) = (Reservations::new(), Committed::new());
            let got = requests
                .iter()
                .filter(|&&d| reserve(&e, &mut r, &mut c, &seeds, d, n, U).is_some())
                .count();
            forward.insert(got as u64 * U);
        }
        assert_eq!(totals.len(), 1, "trial {trial}: the pool's total depends on the order: {totals:?}");
        if forward.len() > 1 {
            differs += 1;
        }
    }
    assert!(differs > 0, "no graph separated the forward reading from the pool: the property says nothing");
}

/// **With unequal requests the total does depend on the order**, and the
/// paper's remark says so: one seed member of `2U` stands behind two
/// debtors, one asking `2U` and one asking `U`. The large request first
/// fits and the small one is refused, a total of `2U`; the small one first
/// fits and the large one is refused, a total of `U`. Each request is
/// refused only because no arrangement fits it beside what is already
/// held, which is all a hold promises. The remark in the paper names the
/// condition (equal requests, stakes in whole multiples of them) and this
/// case, with its numbers.
///
/// Mutation that bites: restate the remark without the unit condition.
#[test]
fn with_unequal_requests_the_total_drawn_depends_on_the_order() {
    const U: u64 = 100;
    let seeds = vec![(0, 2 * U)];
    let mut e = Edges::new();
    e.insert((0, 1), 2 * U);
    e.insert((0, 2), 2 * U);
    let total = |order: &[(usize, u64)]| {
        let (mut held, mut pool) = (Flow::default(), Flow::default());
        let mut drawn = BTreeMap::new();
        for &(d, amount) in order {
            if reserve_pooled(&e, &mut held.arcs, &mut held.seed, pool.as_pool(), &seeds, d, 3, amount, false).is_some()
            {
                *drawn.entry(d).or_insert(0) += amount;
            }
            pool_is_a_flow(&e, &seeds, &held, &pool, &drawn);
        }
        drawn.values().sum::<u64>()
    };
    assert_eq!(total(&[(1, 2 * U), (2, U)]), 2 * U, "the large request first leaves nothing for the small one");
    assert_eq!(total(&[(2, U), (1, 2 * U)]), U, "the small request first leaves too little for the large one");

    let tex = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../paper/sections/40-standing.tex"));
    let start = tex.find("\\label{rem:order}").expect("the order remark");
    let end = start + tex[start..].find("\\end{remark}").expect("its end");
    let remark = tex[start..end].split_whitespace().collect::<Vec<_>>().join(" ");
    for phrase in [
        "every request is the same size",
        "whole multiple",
        "order decides the total",
        "seed member of $2$",
        "one asking $2$ and one asking $1$",
        "a total of $2$",
        "a total of $1$",
        "never reduced",
    ] {
        assert!(
            remark.contains(phrase),
            "the remark must say {phrase:?}: the condition and the case this test computes"
        );
    }
}

#[test]
fn a_seed_may_not_be_withdrawn_below_its_committed_flow() {
    // A withdrawal is decay applied to a source arc, and it takes the same
    // floor. Without it, leaving while credit stands on you breaks the cut
    // bound outright.
    let (mut e, seeds) = founded(6);
    let (mut r, mut c) = (Reservations::new(), Committed::new());
    let n = 80;
    let borrowers: Vec<usize> = (10..30).collect();
    for (i, &b) in borrowers.iter().enumerate() {
        back(&mut e, &seeds, i % 6, b, n);
    }
    for &b in &borrowers {
        let room = capacity_of(&e, &r, &c, &seeds, b, n);
        if room > 0 {
            reserve(&e, &mut r, &mut c, &seeds, b, n, room);
        }
    }
    let outstanding = committed_total(&c);
    assert_eq!(outstanding, 6 * SEED, "the ceiling is drawn");
    assert_eq!(seed_floor(&c, 0), SEED, "seed member 0 may not go below this");

    // Withdrawing to the floor is safe; the bound still holds.
    let floored: Vec<(usize, u64)> = seeds
        .iter()
        .map(|&(u, s)| (u, if u == 0 { seed_floor(&c, 0) } else { s }))
        .collect();
    assert!(outstanding <= cut(&e, &floored, &borrowers, n), "invariant 1 survives a legal exit");

    // Withdrawing below it does not.
    let illegal: Vec<(usize, u64)> = seeds.iter().filter(|&&(u, _)| u != 0).copied().collect();
    assert!(outstanding > cut(&e, &illegal, &borrowers, n), "which is exactly why the floor is not optional");
}
