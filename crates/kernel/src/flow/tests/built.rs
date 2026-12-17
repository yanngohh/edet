//! Tests of the built network: a build read many times answers as a fresh build does, and a
//! reading stops at its limit as a fresh query does.

use std::collections::BTreeMap;

use crate::flow::built::Built;
use crate::flow::network::{Graph, BUILDS};
use crate::flow::pooled::{reserve_pooled, reserve_pooled_up_to, withdraw, Shift};
use crate::flow::{capacity_in, reserve, Edges, Flow};

use super::{backers_of, fresh_reading, image, Reading, Rng};

/// **A network built once answers every release as a fresh build does**,
/// value for value and arc for arc: over three hundred random graphs with
/// pooled draws and fixed holds standing, whole and over a region, for
/// `capacity` and for `capacity_in` with the target's own seed in and out,
/// each reading with a random release of a random debtor's pooled draw
/// (more than it drew included, which releases nothing) and a random
/// limit. After every reading the live maps are what they were and the
/// built network is byte for byte what it was built as. The rounds must
/// include releases that change the answer, readings stopped by their
/// limit, and regions the release shrinks, or the property says nothing.
///
/// Mutations that bite: leave the first write of a reading un-undone in
/// `Built::read`; skip the reverse arcs' pooled flow, or the seed arcs, in
/// the release a reading applies; read the release's arcs from the maps as
/// they stood before the withdrawal.
#[test]
fn a_network_built_once_answers_every_release_as_a_fresh_build_does() {
    let mut rng = Rng(0xA076_1D64_78BD_642F);
    let (mut mattered, mut limited, mut shrank, mut readings) = (0u32, 0u32, 0u32, 0u32);
    for round in 0..300 {
        let n = 8 + rng.below(40) as usize;
        let k = 1 + rng.below(4) as usize;
        let seeds: Vec<(usize, u64)> = (0..k).map(|i| (i, 1 + rng.below(3_000))).collect();
        let mut e = Edges::new();
        for _ in 0..rng.below(4 * n as u64) {
            let (c, d) = (rng.below(n as u64) as usize, rng.below(n as u64) as usize);
            if c != d {
                e.insert((c, d), 1 + rng.below(2_000));
            }
        }
        let b = backers_of(&e);
        let space = if round % 2 == 0 { n } else { 64 * n };
        let graphs = [Graph::whole(&e), Graph::with_backers(&e, &b)];
        let (mut held, mut pool) = (Flow::default(), Flow::default());
        let mut drawn: BTreeMap<usize, u64> = BTreeMap::new();
        for _ in 0..10 {
            let debtor = rng.below(n as u64) as usize;
            let amount = 1 + rng.below(800);
            if seeds.iter().any(|&(u, _)| u == debtor) {
                reserve(&e, &mut held.arcs, &mut held.seed, &seeds, debtor, space, amount);
            } else if let Some(s) = reserve_pooled_up_to(
                &e,
                &mut held.arcs,
                &mut held.seed,
                pool.as_pool(),
                &seeds,
                debtor,
                space,
                amount,
                false,
            ) {
                *drawn.entry(debtor).or_insert(0) += s.seed.iter().map(|&(_, a)| a).sum::<u64>();
            }
        }
        for _ in 0..3 {
            let buyer = rng.below(n as u64) as usize;
            let targets: Vec<usize> =
                if rng.below(4) == 0 { vec![buyer, rng.below(n as u64) as usize] } else { vec![buyer] };
            let (debtor, owes) = match drawn.iter().nth(rng.below(drawn.len().max(1) as u64) as usize) {
                Some((&d, &a)) => (d, a),
                None => (rng.below(n as u64) as usize, 0),
            };
            for how in [Reading::Forward, Reading::Movable(false), Reading::Movable(true)] {
                for g in graphs {
                    let mut built = how.build(g, &held, &pool, &seeds, &targets, space);
                    let built_as = built.net.as_ref().map(image);
                    let base =
                        fresh_reading(g, &mut held, &mut pool, &seeds, &targets, space, how, debtor, 0, u64::MAX).0;
                    for i in 0..6 {
                        // The whole draw first: it empties the most pooled
                        // arcs, and so shrinks the most regions.
                        let release = if i == 0 { owes } else { rng.below(owes + owes / 4 + 2) };
                        let limit = match rng.below(4) {
                            0 => u64::MAX,
                            1 => 0,
                            _ => 1 + rng.below(1_500),
                        };
                        let maps = (held.clone(), pool.clone());
                        let mut seen = Shift::default();
                        let got = built.reading(
                            g,
                            &mut held.arcs,
                            &mut held.seed,
                            pool.as_pool(),
                            debtor,
                            release,
                            limit,
                            Some(&mut seen),
                        );
                        assert_eq!(
                            (&held, &pool),
                            (&maps.0, &maps.1),
                            "round {round}: the reading left the maps moved"
                        );
                        assert_eq!(
                            built.net.as_ref().map(image),
                            built_as,
                            "round {round}: the reading left the network other than built"
                        );
                        let (want, moved, nodes) = fresh_reading(
                            g, &mut held, &mut pool, &seeds, &targets, space, how, debtor, release, limit,
                        );
                        let ctx = format!("round {round}, {how:?}, release {release} of {owes}, limit {limit}");
                        assert_eq!(got, want, "{ctx}: the built network answered another value");
                        if limit > 0 {
                            assert_eq!(seen, moved, "{ctx}: the built network took other paths");
                        }
                        assert_eq!(
                            built.residual_with_release(
                                g,
                                &mut held.arcs,
                                &mut held.seed,
                                pool.as_pool(),
                                debtor,
                                release,
                                limit
                            ),
                            want,
                            "{ctx}: the public reading"
                        );
                        readings += 1;
                        if release > 0 && release <= owes && limit == u64::MAX && got != base {
                            mattered += 1;
                        }
                        if limit > 0 && limit < u64::MAX && got == limit {
                            limited += 1;
                        }
                        if built_as.as_ref().is_some_and(|im| nodes > 0 && nodes < im.3.len() - 1) {
                            shrank += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(mattered > 1_000, "too few releases changed the answer: {mattered} of {readings}");
    assert!(limited > 1_000, "too few readings stopped at their limit: {limited} of {readings}");
    assert!(shrank > 20, "too few releases shrank a region, so the dead ends went untested: {shrank}");
}

/// **A reading on a built network stops at its limit as a fresh query
/// does.** A shop owing its whole capacity on the pool sits between its
/// customer and the only seed: released, the shop's draw is the
/// customer's cover, unit for unit. At every limit below the release the
/// reading takes exactly the limit and draws exactly that much on the seed
/// arc; at and past it, the release; and a reading after one that stopped
/// early is not short what the earlier one pushed.
///
/// Mutation that bites: search to `u64::MAX` in `Built::read`, ignoring
/// the limit.
#[test]
fn a_built_reading_stops_at_its_limit_as_a_fresh_query_does() {
    let (u, creditor, shop, customer, n) = (0usize, 1usize, 2usize, 3usize, 4usize);
    let draw = 10_000u64;
    let seeds = [(u, draw)];
    let mut e = Edges::new();
    e.insert((u, creditor), draw);
    e.insert((creditor, shop), draw);
    e.insert((shop, customer), draw);
    let (mut held, mut pool) = (Flow::default(), Flow::default());
    reserve_pooled(&e, &mut held.arcs, &mut held.seed, pool.as_pool(), &seeds, shop, n, draw, false)
        .expect("the shop draws its whole capacity");
    let b = backers_of(&e);
    for g in [Graph::whole(&e), Graph::with_backers(&e, &b)] {
        let mut built = Built::capacity_in(g, held.view(), &pool.arcs, &seeds, &[customer], n, false, u64::MAX);
        let built_as = built.net.as_ref().map(image);
        for release in [0, 1, 2_500, draw] {
            for limit in [1, 7, release / 2, release.saturating_sub(1), release, release + 1, u64::MAX] {
                let mut seen = Shift::default();
                let got = built.reading(
                    g,
                    &mut held.arcs,
                    &mut held.seed,
                    pool.as_pool(),
                    shop,
                    release,
                    limit,
                    Some(&mut seen),
                );
                let want = limit.min(release);
                assert_eq!(got, want, "release {release}, limit {limit}");
                assert_eq!(seen.seed.iter().map(|&(_, a)| a).sum::<u64>(), want, "and drew exactly that");
                let (fresh, moved, _) = fresh_reading(
                    g,
                    &mut held,
                    &mut pool,
                    &seeds,
                    &[customer],
                    n,
                    Reading::Movable(false),
                    shop,
                    release,
                    limit,
                );
                assert_eq!((got, &seen), (fresh, &moved), "as the fresh query, arc for arc");
                assert_eq!(built.net.as_ref().map(image), built_as, "and the network is as built");
            }
        }
    }
}

/// **A cut that carries nothing builds nothing**: a buyer whose every
/// in-stake is reserved reads 0 from a `Built` that built no network, ball or
/// whole; once a release opens its cut, the reading builds and answers as the
/// fresh path does.
///
/// Mutation that bites: drop the zero-cut exit from `Built::new` (one whole
/// build), or from `Built::reading` (one whole build at the first reading).
#[test]
fn a_cut_that_carries_nothing_builds_nothing() {
    // 0 is the seed member; 0 -> 1 -> 2, and 1's draw holds the arc into 2.
    let mut e = Edges::new();
    e.insert((0, 1), 500);
    e.insert((1, 2), 300);
    e.insert((0, 3), 500);
    let seeds = vec![(0usize, 10_000u64)];
    let b = backers_of(&e);
    let g = Graph::with_backers(&e, &b);
    let (mut held, mut pool) = (Flow::default(), Flow::default());
    // 2 draws its whole cut: (1, 2) is spent.
    reserve_pooled_up_to(g, &mut held.arcs, &mut held.seed, pool.as_pool(), &seeds, 2, 4, 300, false).expect("2 draws");
    let builds = BUILDS.with(|c| c.get());
    let mut built = Built::capacity_in(g, held.view(), &pool.arcs, &seeds, &[2], 4, false, 1_000);
    assert_eq!(BUILDS.with(|c| c.get()), builds, "a zero cut builds no network");
    let got = built.residual_with_release(g, &mut held.arcs, &mut held.seed, pool.as_pool(), 3, 0, 1_000);
    assert_eq!(got, 0);
    assert_eq!(BUILDS.with(|c| c.get()), builds, "and its reading builds none");
    // 2 pays its draw down: the release opens the cut, and the reading builds.
    let got = built.residual_with_release(g, &mut held.arcs, &mut held.seed, pool.as_pool(), 2, 300, 1_000);
    let mut h = held.clone();
    let mut p = pool.clone();
    withdraw(g, &mut h.arcs, &mut h.seed, p.as_pool(), 2, 300).expect("the pool carries 2's draw");
    let fresh = capacity_in(g, h.view(), &p.arcs, &seeds, &[2], 4, 1_000, false);
    assert_eq!(got, fresh, "the opened cut reads the fresh figure");
    assert!(fresh > 0, "and it is room");
    assert!(BUILDS.with(|c| c.get()) > builds, "and that reading built");
}
