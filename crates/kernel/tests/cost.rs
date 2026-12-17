//! **The cost table, measured.** The paper's §Implementation quotes a
//! millisecond figure per capacity query at four community sizes, and a cited
//! figure with no probe behind it is not a measurement.
//!
//! This is that measurement. It is `#[ignore]`d rather than gated, because a
//! wall-clock assertion in CI is a flake generator and the shape of the answer
//! (bounded by COMMUNITY size, never by network size) is the claim that
//! matters; what a gate can honestly hold is that the harness still compiles
//! and still runs, which `cargo test` does on every pass.
//!
//! Run it with `just cost`, on an otherwise idle machine, and record the
//! hardware beside any figure quoted from it. **A/B, never absolute**: the
//! same probe on the same tree reads 81.7 ms for a 20,000-account query on a
//! busy box and 30.2 ms on a quiet one, so a figure compared against one taken
//! at another time measures the machine.

use std::collections::BTreeMap;
use std::time::Instant;

use edet_kernel::flow::{capacity, Committed, Edges, Reservations};

/// A community of `n` accounts: `u` founding seed members, and a stake graph
/// where each account backs `deg` others drawn deterministically from a
/// multiplicative walk — dense enough to exercise the level graph, and fixed so
/// the figure is re-measurable rather than re-rolled.
fn community(n: usize, deg: usize) -> (Edges, Vec<(usize, u64)>) {
    let u = (n / 100).max(1);
    let seeds: Vec<(usize, u64)> = (0..u).map(|i| (i, 1_000_000u64)).collect();
    let mut edges: Edges = BTreeMap::new();
    // Seed members reach the first slice of ordinary members directly.
    for i in 0..u {
        for k in 0..deg {
            let d = u + (i * deg + k) % (n - u);
            edges.insert((i, d), 50_000);
        }
    }
    // Everybody else backs `deg` others, chosen by a coprime stride so the
    // graph is connected without being a ring.
    for c in u..n {
        for k in 0..deg {
            let d = u + ((c * 7919 + k * 104_729) % (n - u));
            if d != c {
                edges.insert((c, d), 10_000);
            }
        }
    }
    (edges, seeds)
}

#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn one_capacity_query_at_four_community_sizes() {
    let reserved = Reservations::new();
    let committed = Committed::new();
    println!("\n  accounts     edges    max-flow query   one acceptance   early-exit   network build");
    for n in [1_000usize, 5_000, 10_000, 20_000, 50_000, 100_000] {
        let (edges, seeds) = community(n, 8);
        let target = n - 1;
        // One untimed pass so the measurement is of the query rather than of
        // the first touch of a freshly built map.
        let _ = capacity(&edges, &reserved, &committed, &seeds, &[target], n, u64::MAX);
        let reps = 20;
        let t0 = Instant::now();
        for _ in 0..reps {
            let _ = capacity(&edges, &reserved, &committed, &seeds, &[target], n, u64::MAX);
        }
        let per = t0.elapsed().as_secs_f64() * 1e3 / reps as f64;

        // §Implementation also claims early termination is worth "only 1-2x", which is a
        // second cited figure with nothing behind it. One ordinary acceptance
        // asks whether room exists for ONE amount, never for the maximum.
        let want = 10_000u64;
        let _ = capacity(&edges, &reserved, &committed, &seeds, &[target], n, want);
        let t1 = Instant::now();
        for _ in 0..reps {
            let _ = capacity(&edges, &reserved, &committed, &seeds, &[target], n, want);
        }
        let early = t1.elapsed().as_secs_f64() * 1e3 / reps as f64;

        // How much of a query is the BUILD rather than the search. `flow`'s
        // loop is `while total < limit`, so a limit of zero returns before the
        // first breadth-first pass and this times `Network::build` alone —
        // which is the term §Implementation says dominates, and which is identical across
        // every set of one invariant audit because invariant 1 measures each
        // on a pristine residual. A claim about where the cost goes is a claim
        // too, and this is its measurement.
        let _ = capacity(&edges, &reserved, &committed, &seeds, &[target], n, 0);
        let t2 = Instant::now();
        for _ in 0..reps {
            let _ = capacity(&edges, &reserved, &committed, &seeds, &[target], n, 0);
        }
        let build = t2.elapsed().as_secs_f64() * 1e3 / reps as f64;

        println!(
            "{n:10}  {:8}   {per:8.2} ms   {early:8.3} ms   {:5.1}x   {build:8.2} ms",
            edges.len(),
            per / early.max(1e-9)
        );
    }
    println!();
}

/// **The build is read in the walk's own order.** The probe above measures
/// with nothing reserved, and a build that looked its reservation up once per
/// edge reads the same there and grows with how much of the graph is reserved
/// — that axis is what this probe varies. The two conditions are interleaved
/// and the least of five rounds kept, so drift in the machine's load hits both
/// alike; the ratio is the claim, and it should sit near one.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn the_build_does_not_grow_with_what_is_reserved() {
    let committed = Committed::new();
    println!("\n  accounts     edges   build, none reserved   build, all reserved   ratio");
    for n in [20_000usize, 100_000] {
        let (edges, seeds) = community(n, 8);
        let target = n - 1;
        let none = Reservations::new();
        let all: Reservations = edges.iter().map(|(&k, &w)| (k, w / 2)).collect();
        let (mut b_none, mut b_all) = (f64::MAX, f64::MAX);
        for _ in 0..5 {
            for (r, best) in [(&none, &mut b_none), (&all, &mut b_all)] {
                let _ = capacity(&edges, r, &committed, &seeds, &[target], n, 0);
                let t = Instant::now();
                for _ in 0..5 {
                    let _ = capacity(&edges, r, &committed, &seeds, &[target], n, 0);
                }
                *best = best.min(t.elapsed().as_secs_f64() * 1e3 / 5.0);
            }
        }
        println!("{n:10}  {:8}   {b_none:17.2} ms   {b_all:16.2} ms   {:5.2}x", edges.len(), b_all / b_none);
    }
    println!();
}

/// **The pool against fixed holds, on one graph with the same live credit.**
/// A fifth of the accounts draw on the pool (a twenty-fifth at 100,000); side A reads that flow as fixed
/// holds (every query before the pool), side B as the pool, movable. Three
/// reads: an acceptance that fits forward (B builds the reverse arcs and never
/// uses them), a full capacity (B always runs the rerouting phase), and the
/// same full capacity on a graph where rerouting reaches more. Conditions
/// interleaved in one sitting, the least of five kept.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn the_pool_against_fixed_holds() {
    use edet_kernel::flow::{capacity_in, reserve_pooled, Flow};
    println!("\n  accounts   drawn   accept A/B (ms)     full cap A/B (ms)   cap A/B (units)");
    for n in [1_000usize, 20_000, 100_000] {
        let (edges, seeds) = community(n, 8);
        let (mut held, mut pool) = (Flow::default(), Flow::default());
        let mut drawn = 0;
        for d in (seeds.len()..n).step_by(if n >= 100_000 { 25 } else { 5 }) {
            if reserve_pooled(&edges, &mut held.arcs, &mut held.seed, pool.as_pool(), &seeds, d, n, 4_000, false)
                .is_some()
            {
                drawn += 1;
            }
        }
        let target = n - 2;
        let time = |f: &mut dyn FnMut() -> u64| {
            let _ = f();
            let mut best = f64::MAX;
            for _ in 0..5 {
                let t = Instant::now();
                let _ = f();
                best = best.min(t.elapsed().as_secs_f64() * 1e3);
            }
            best
        };
        let mut acc_a = || capacity(&edges, &held.arcs, &held.seed, &seeds, &[target], n, 1_000);
        let mut acc_b = || capacity_in(&edges, held.view(), &pool.arcs, &seeds, &[target], n, 1_000, false);
        let (aa, ab) = (time(&mut acc_a), time(&mut acc_b));
        let mut cap_a = || capacity(&edges, &held.arcs, &held.seed, &seeds, &[target], n, u64::MAX);
        let mut cap_b = || capacity_in(&edges, held.view(), &pool.arcs, &seeds, &[target], n, u64::MAX, false);
        let (ca, cb) = (time(&mut cap_a), time(&mut cap_b));
        println!("  {n:>8}  {drawn:>6}   {aa:>7.2} / {ab:<7.2}    {ca:>7.2} / {cb:<7.2}    {} / {}", cap_a(), cap_b());
    }
}

/// **Twenty readings on one build against twenty builds.** The release-first
/// search reads the buyer's cover up to thirty-eight times a purchase, each
/// time with another part of the seller's pooled draw released, and the fresh
/// path builds the network for every reading: withdraw the release on the
/// live maps, build and search to the limit, restore. `Built` builds it once
/// and applies each release to the arcs it frees. The graph is the pool probe's,
/// with the debtor-side index a ledger keeps (a connected community, so both
/// paths build it whole); the seller is the first debtor drawing on the pool
/// and the buyer an ordinary account, limited at one cover. Both paths must
/// answer the same twenty values. Interleaved in one sitting, the least of five
/// kept; the ratio is the claim, never the milliseconds.
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn twenty_readings_on_one_build_against_twenty_builds() {
    use edet_kernel::flow::{capacity_in, reserve_pooled, restore, withdraw, Backers, Built, Flow, Graph};
    println!("\n  accounts     edges   20 builds (ms)   1 build + 20 readings (ms)   ratio   the build alone (ms)");
    for n in [1_000usize, 20_000, 100_000] {
        let (edges, seeds) = community(n, 8);
        let mut backers = Backers::new();
        for &(c, d) in edges.keys() {
            backers.entry(d).or_default().push(c);
        }
        let graph = Graph::with_backers(&edges, &backers);
        let (mut held, mut pool) = (Flow::default(), Flow::default());
        let draw = 4_000u64;
        let mut seller = None;
        for d in (seeds.len()..n).step_by(if n >= 100_000 { 25 } else { 5 }) {
            if reserve_pooled(graph, &mut held.arcs, &mut held.seed, pool.as_pool(), &seeds, d, n, draw, false)
                .is_some()
            {
                seller.get_or_insert(d);
            }
        }
        let seller = seller.expect("somebody draws on the pool");
        let buyer = n - 2;
        let limit = draw;
        let releases: Vec<u64> = (0..20u64).map(|k| draw - draw * k / 20).collect();

        let fresh = |held: &mut Flow, pool: &mut Flow| -> Vec<u64> {
            releases
                .iter()
                .map(|&x| {
                    let w = withdraw(graph, &mut held.arcs, &mut held.seed, pool.as_pool(), seller, x);
                    let v = capacity_in(graph, held.view(), &pool.arcs, &seeds, &[buyer], n, limit, false);
                    if let Some(w) = &w {
                        restore(&mut held.arcs, &mut held.seed, pool.as_pool(), w);
                    }
                    v
                })
                .collect()
        };
        let reused = |held: &mut Flow, pool: &mut Flow| -> Vec<u64> {
            let mut built = Built::capacity_in(graph, held.view(), &pool.arcs, &seeds, &[buyer], n, false, limit);
            releases
                .iter()
                .map(|&x| {
                    built.residual_with_release(graph, &mut held.arcs, &mut held.seed, pool.as_pool(), seller, x, limit)
                })
                .collect()
        };
        let a = fresh(&mut held, &mut pool);
        assert_eq!(a, reused(&mut held, &mut pool), "n={n}: the two paths answered differently");
        let (mut ta, mut tb, mut tbuild) = (f64::MAX, f64::MAX, f64::MAX);
        for _ in 0..5 {
            let t = Instant::now();
            let _ = fresh(&mut held, &mut pool);
            ta = ta.min(t.elapsed().as_secs_f64() * 1e3);
            let t = Instant::now();
            let _ = reused(&mut held, &mut pool);
            tb = tb.min(t.elapsed().as_secs_f64() * 1e3);
            let t = Instant::now();
            let _ = Built::capacity_in(graph, held.view(), &pool.arcs, &seeds, &[buyer], n, false, limit);
            tbuild = tbuild.min(t.elapsed().as_secs_f64() * 1e3);
        }
        println!("{n:10}  {:8}   {ta:14.2}   {tb:26.2}   {:5.2}x   {tbuild:18.2}", edges.len(), ta / tb.max(1e-9));
    }
    println!();
}

/// **A fixed hold's release costs its own arcs, not the reservation map.** A
/// hold of three arcs released and taken again beside `n` other live
/// reservations: what a partial payment on a seed member's own debt, on a
/// defaulted piece, or a seat given back pays (`flow::release`).
#[test]
#[ignore = "wall-clock measurement: run with `just cost`, not in CI"]
fn a_fixed_release_costs_its_own_arcs_and_not_the_reservation_map() {
    use edet_kernel::flow::{release, Held};
    println!("\n  reserved arcs   one release of three arcs, ms (least of five rounds of 50)");
    for n in [100_000usize, 1_000_000] {
        let mut reserved: Reservations = (0..n).map(|i| ((i, i + 1), 5u64)).collect();
        let mut committed: Committed = (0..1_000).map(|u| (u, 1_000_000u64)).collect();
        let held = Held { edges: vec![((0, 1), 5), ((1, 2), 2), ((2, 3), 1)], seed: vec![(0, 5)] };
        let mut best = f64::MAX;
        for _ in 0..5 {
            let reps = 50;
            let t = Instant::now();
            for _ in 0..reps {
                release(&mut reserved, &mut committed, &held);
                for &(k, a) in &held.edges {
                    *reserved.entry(k).or_insert(0) += a;
                }
                for &(u, a) in &held.seed {
                    *committed.entry(u).or_insert(0) += a;
                }
            }
            best = best.min(t.elapsed().as_secs_f64() * 1e3 / reps as f64);
        }
        assert_eq!(reserved.len(), n, "every arc back");
        println!("  {n:>13}   {best:.4}");
    }
    println!();
}
