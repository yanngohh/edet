//! Tests of the residual network: whole, region and ball builds answer alike, and no index
//! changes a hold.

use std::collections::{BTreeMap, VecDeque};

use crate::flow::built::Built;
use crate::flow::network::{Graph, Network, BALLS, BALL_FLOOR_READS, NO_BALLS, PHASE_TWO, SHUT, UNBOUNDED, WHOLE};
use crate::flow::pooled::{capacity_in, reserve_pooled, reserve_pooled_up_to, withdraw};
use crate::flow::queries::{capacity, capacity_with_own_seed};
use crate::flow::reserve::{release, reserve_up_to, reserve_with_own_seed};
use crate::flow::stake::reserved_total;
use crate::flow::{reserve, Committed, Edges, Flow, Load, PoolMut, Reservations, ReservedCursor};

use super::{back, backers_of, cap, cut, founded, fresh_reading, Reading, Rng, SEED};

/// **Dead accounts cost nothing and change nothing.**
///
/// An account with no incident stake and no declared seed cannot lie on
/// any augmenting path, so it belongs in no cut — the network is built over
/// the accounts that take part rather than over every id the ledger has
/// issued. This matters because account creation is unbillable by
/// construction: sizing the graph by the id counter made every abandoned
/// row cost a node in every query on every validator, for ever.
///
/// The assertion is equality across four orders of magnitude of `n`. If
/// the answer moved with the id space at all, the compaction would be
/// changing the model rather than the cost of computing it.
#[test]
fn an_id_space_full_of_dead_accounts_changes_no_answer() {
    let (mut e, seeds) = founded(6);
    back(&mut e, &seeds, 0, 10, 20);
    back(&mut e, &seeds, 10, 11, 20);
    let set = [10usize, 11];

    let baseline = cut(&e, &seeds, &set, 20);
    assert_eq!(baseline, SEED);
    for n in [20usize, 200, 20_000, 1_000_000] {
        assert_eq!(cap(&e, &seeds, 10, n), SEED, "n={n}: one account");
        assert_eq!(cut(&e, &seeds, &set, n), baseline, "n={n}: and the set");
        // A reservation must walk the same arcs, whatever the id space.
        let (mut r, mut c) = (Reservations::new(), Committed::new());
        let held = reserve(&e, &mut r, &mut c, &seeds, 11, n, SEED).expect("the chain carries it");
        assert_eq!(held.edges.len(), 2, "n={n}: both hops, keyed by LEDGER id");
        assert_eq!(held.amount(), SEED);
        release(&mut r, &mut c, &held);
        assert_eq!(reserved_total(&r), 0);
    }
}

/// And the cost of a query really does follow the participants rather than
/// the id counter. Timing is not asserted — a wall-clock bound in a unit
/// test is a flake waiting to happen — but a graph that scaled with `n`
/// would not return at all at this id space, which is the point.
#[test]
fn a_vast_id_space_is_not_a_vast_graph() {
    let (mut e, seeds) = founded(6);
    for d in 10..30 {
        back(&mut e, &seeds, d % 6, d, 30);
    }
    let n = 50_000_000; // far past anything that could be allocated per node
    assert_eq!(cap(&e, &seeds, 10, n), SEED);
    assert_eq!(cut(&e, &seeds, &(10..30).collect::<Vec<_>>(), n), 6 * SEED);
}

/// The cursor reads what a lookup reads, across gaps on both sides: edges
/// with no reservation, and reservations on keys that are not edges.
/// Mutation that bites: `at` compares the peeked key for equality without
/// advancing past the lesser ones, and a stray reservation just below an
/// edge hides the edge's own.
#[test]
fn a_reservation_cursor_reads_what_a_lookup_reads() {
    let mut edges = Edges::new();
    let mut reserved = Reservations::new();
    for c in 0..40usize {
        for d in 0..40usize {
            if (c * 7 + d * 3) % 5 == 0 && c != d {
                edges.insert((c, d), 100 + (c * d) as u64);
            }
            if (c * 11 + d) % 4 == 0 {
                reserved.insert((c, d), (c + d) as u64 + 1);
            }
        }
    }
    assert!(reserved.keys().any(|k| !edges.contains_key(k)), "reservations off any edge exist");
    assert!(edges.keys().any(|k| !reserved.contains_key(k)), "unreserved edges exist");
    assert!(edges.keys().any(|k| reserved.contains_key(k)), "reserved edges exist");
    let mut cursor = ReservedCursor::new(&reserved);
    for &k in edges.keys() {
        assert_eq!(cursor.at(k), reserved.get(&k).copied().unwrap_or(0), "at {k:?}");
    }
}

/// **A query built over its region answers what the whole build answers,
/// flow for flow and arc for arc** — capacity and the exact `Held` a
/// reservation takes, on random graphs with reservations standing, over
/// singletons and sets, with a target's own seed in and out. So the
/// index is a cost and never a rule: a replica with a stale one and a
/// replica with a fresh one hold the same state root.
///
/// Mutations that bite: follow only the first backer of each account in
/// the region walk (the region loses an account a path runs through), or
/// skip the reservation cursor.
#[test]
fn a_region_build_answers_what_the_whole_build_answers() {
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = |m: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % m
    };
    for round in 0..300 {
        let n = 8 + next(40) as usize;
        let k = 1 + next(4) as usize;
        let seeds: Vec<(usize, u64)> = (0..k).map(|i| (i, 1 + next(3_000))).collect();
        let mut e = Edges::new();
        for _ in 0..next(4 * n as u64) {
            let (c, d) = (next(n as u64) as usize, next(n as u64) as usize);
            if c != d {
                e.insert((c, d), 1 + next(2_000));
            }
        }
        let b = backers_of(&e);
        // Every other round in an id space 64 times the accounts in use, so the region stays under the dense cut-off and is built as
        // a region rather than handed to the whole build.
        let space = if round % 2 == 0 { n } else { 64 * n };
        let whole = Graph::whole(&e);
        let region = Graph::with_backers(&e, &b);
        let (mut rw, mut cw) = (Reservations::new(), Committed::new());
        let (mut rr, mut cr) = (Reservations::new(), Committed::new());
        for _ in 0..6 {
            let debtor = next(n as u64) as usize;
            let amount = 1 + next(800);
            let own = next(2) == 0;
            let (hw, hr) = if own {
                (
                    reserve_with_own_seed(whole, &mut rw, &mut cw, &seeds, debtor, space, amount),
                    reserve_with_own_seed(region, &mut rr, &mut cr, &seeds, debtor, space, amount),
                )
            } else {
                (
                    reserve(whole, &mut rw, &mut cw, &seeds, debtor, space, amount),
                    reserve(region, &mut rr, &mut cr, &seeds, debtor, space, amount),
                )
            };
            assert_eq!(hw, hr, "round {round}: the region reserved another hold");
            let set: Vec<usize> = (0..1 + next(3)).map(|_| next(n as u64) as usize).collect();
            for limit in [u64::MAX, 1 + next(500)] {
                assert_eq!(
                    capacity(whole, &rw, &cw, &seeds, &set, space, limit),
                    capacity(region, &rr, &cr, &seeds, &set, space, limit),
                    "round {round}: the region answered another capacity"
                );
                assert_eq!(
                    capacity_with_own_seed(whole, &rw, &cw, &seeds, &set, space, limit),
                    capacity_with_own_seed(region, &rr, &cr, &seeds, &set, space, limit),
                    "round {round}: the region answered another write reach"
                );
            }
        }
        assert_eq!((rw, cw), (rr, cr), "round {round}: the reservations parted");
    }
}

/// **With the pool movable, a region still answers what the whole build
/// answers**, shift for shift. The region now walks reverse arcs too — a
/// creditor's pooled debtors can reach it — so an account a reroute
/// passes through is kept; one it could not is a dead end in both builds.
///
/// Mutation that bites: drop the pooled-debtor step of the region walk.
#[test]
fn with_the_pool_a_region_build_answers_what_the_whole_build_answers() {
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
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
        let whole = Graph::whole(&e);
        let region = Graph::with_backers(&e, &b);
        let (mut hw, mut pw) = (Flow::default(), Flow::default());
        let (mut hr, mut pr) = (Flow::default(), Flow::default());
        let mut drawn: Vec<usize> = Vec::new();
        for _ in 0..8 {
            let debtor = rng.below(n as u64) as usize;
            let amount = 1 + rng.below(800);
            let own = rng.below(3) == 0;
            if seeds.iter().any(|&(u, _)| u == debtor) && !own {
                assert_eq!(
                    reserve(whole, &mut hw.arcs, &mut hw.seed, &seeds, debtor, space, amount),
                    reserve(region, &mut hr.arcs, &mut hr.seed, &seeds, debtor, space, amount),
                    "round {round}: the region fixed another hold"
                );
            } else {
                let (sw, sr) = (
                    reserve_pooled(whole, &mut hw.arcs, &mut hw.seed, pw.as_pool(), &seeds, debtor, space, amount, own),
                    reserve_pooled(
                        region,
                        &mut hr.arcs,
                        &mut hr.seed,
                        pr.as_pool(),
                        &seeds,
                        debtor,
                        space,
                        amount,
                        own,
                    ),
                );
                assert_eq!(sw, sr, "round {round}: the region shifted the pool otherwise");
                if sw.is_some() {
                    drawn.push(debtor);
                }
            }
            if rng.below(4) == 0 {
                if let Some(&d) = drawn.first() {
                    let part = 1 + rng.below(50);
                    assert_eq!(
                        withdraw(whole, &mut hw.arcs, &mut hw.seed, pw.as_pool(), d, part),
                        withdraw(region, &mut hr.arcs, &mut hr.seed, pr.as_pool(), d, part)
                    );
                }
            }
            let set: Vec<usize> = (0..1 + rng.below(3)).map(|_| rng.below(n as u64) as usize).collect();
            for limit in [u64::MAX, 1 + rng.below(500)] {
                for own in [false, true] {
                    assert_eq!(
                        capacity_in(whole, hw.view(), &pw.arcs, &seeds, &set, space, limit, own),
                        capacity_in(region, hr.view(), &pr.arcs, &seeds, &set, space, limit, own),
                        "round {round}: the region answered another capacity"
                    );
                }
            }
        }
        assert_eq!((hw, pw), (hr, pr), "round {round}: the flows parted");
    }
}

/// **A query into one community builds that community, however many share
/// the ledger.** Twenty islands of fifty behind their own seed member: a
/// query into the first builds the first island's accounts and nothing
/// else, where the whole build builds all thousand.
///
/// Mutation that bites: have `Network::build` ignore the backers.
#[test]
fn a_query_into_one_community_builds_that_community() {
    let (islands, size) = (20usize, 50usize);
    let mut e = Edges::new();
    let mut seeds = Vec::new();
    for i in 0..islands {
        let base = i * size;
        seeds.push((base, SEED));
        for j in 1..size {
            e.insert((base + j - 1, base + j), 100);
        }
    }
    let n = islands * size;
    let b = backers_of(&e);
    let (r, c) = (Reservations::new(), Committed::new());
    let built = |g: Graph<'_>| {
        Network::build(g, Load::fixed(&r, &c), &seeds, &[size - 1], n, false)
            .head_start
            .len()
            - 3
    };
    assert_eq!(built(Graph::whole(&e)), n, "the whole build builds the ledger");
    assert_eq!(built(Graph::with_backers(&e, &b)), size, "the region build builds the island");
    assert_eq!(
        capacity(Graph::whole(&e), &r, &c, &seeds, &[size - 1], n, u64::MAX),
        capacity(Graph::with_backers(&e, &b), &r, &c, &seeds, &[size - 1], n, u64::MAX),
    );
}

/// **A clique joined to a community by one stake builds no query into the
/// community.** A community of fifty behind its seed member, and a clique
/// of a hundred keys staking each other, joined by one stake from the
/// community's last account: every account shares one weak component, and
/// the clique holds two hundred times the community's stakes. A query into
/// the community builds its fifty accounts, since nothing in the clique can
/// reach them, and answers what the whole build answers.
///
/// Mutation that bites: stop the walk at a sixteenth of the accounts
/// (`nodes.len() * DENSE_REGION >= n`) rather than of what the whole build
/// reads; the query builds all hundred and fifty.
#[test]
fn a_clique_joined_by_one_stake_builds_no_query_into_the_community() {
    let (size, clique) = (50usize, 100usize);
    let mut e = Edges::new();
    let seeds = vec![(0usize, SEED)];
    for j in 1..size {
        e.insert((j - 1, j), 100);
    }
    for a in size..size + clique {
        for b in size..size + clique {
            if a != b {
                e.insert((a, b), 1_000);
            }
        }
    }
    e.insert((size - 1, size), 100);
    let n = size + clique;
    let b = backers_of(&e);
    let (r, c) = (Reservations::new(), Committed::new());
    let built = |g: Graph<'_>| {
        Network::build(g, Load::fixed(&r, &c), &seeds, &[size - 2], n, false)
            .head_start
            .len()
            - 3
    };
    assert_eq!(built(Graph::whole(&e)), n, "the whole build builds the ledger");
    assert_eq!(built(Graph::with_backers(&e, &b)), size - 1, "the region build builds what reaches the target");
    assert_eq!(
        capacity(Graph::whole(&e), &r, &c, &seeds, &[size - 2], n, u64::MAX),
        capacity(Graph::with_backers(&e, &b), &r, &c, &seeds, &[size - 2], n, u64::MAX),
    );
}

/// The graph of the nearest-arcs probes: target T = 7; seed member C = 0
/// three stakes out (C → P → Q → T) and seed member A = 1 two out
/// (A → X → T), whose short route is spent (X → T fully held) so that its
/// free route A → Y → Z → T is as long as C's. The two routes tie in
/// length, and the whole search takes C's, whose seed arc comes first.
fn tied_routes() -> (Edges, Reservations, Vec<(usize, u64)>) {
    let (c, a, p, q, x, y, z, t) = (0usize, 1, 2, 3, 4, 5, 6, 7);
    let edges: Edges = [
        ((c, p), 100),
        ((p, q), 100),
        ((q, t), 100),
        ((a, x), 100),
        ((x, t), 100),
        ((a, y), 100),
        ((y, z), 100),
        ((z, t), 100),
    ]
    .into();
    let held: Reservations = [((x, t), 100)].into();
    (edges, held, vec![(c, 1_000), (a, 1_000)])
}

/// `f` with no ball tried: the whole search.
fn whole_search<T>(f: impl FnOnce() -> T) -> T {
    NO_BALLS.with(|b| b.set(true));
    let out = f();
    NO_BALLS.with(|b| b.set(false));
    out
}

/// **A ball whose search runs deeper than the ball is given up.** The
/// ball two stakes around T holds A, and A's free route carries the 50,
/// but that route is three stakes long, as long as C's outside the ball,
/// and the whole search takes C's, whose seed arc comes first. So the ball
/// cannot vouch for the whole search and is given up, and the hold names
/// C, fixed and pooled, on the credit and the write reading, as the whole
/// search's does.
///
/// Mutation that bites: accept a ball that carried the amount whatever its
/// deepest phase (`self.flow(amount) >= amount` alone in
/// `Network::carried_within`); the hold names A.
#[test]
fn a_ball_whose_search_runs_deeper_than_the_ball_is_given_up() {
    let (edges, held, seeds) = tied_routes();
    let (c, t, n) = (0usize, 7usize, 8usize);
    let backers = backers_of(&edges);
    let graph = Graph::with_backers(&edges, &backers);
    for own in [false, true] {
        let (mut r, mut cm) = (held.clone(), Committed::new());
        let got = if own {
            reserve_with_own_seed(graph, &mut r, &mut cm, &seeds, t, n, 50)
        } else {
            reserve(graph, &mut r, &mut cm, &seeds, t, n, 50)
        };
        assert_eq!(got.expect("covered").seed, vec![(c, 50)], "own seed {own}: the whole search's hold");
    }
    let (mut r, mut cm) = (held.clone(), Committed::new());
    let mut pool = Flow::default();
    let shift = reserve_pooled(graph, &mut r, &mut cm, pool.as_pool(), &seeds, t, n, 50, false).expect("covered");
    assert_eq!(shift.seed, vec![(c, 50)], "pooled: the whole search's hold");
}

/// **A ball that holds the whole search's paths takes the reservation.**
/// The tied routes with A's short route free: A reaches T in two stakes,
/// C in three, so the whole search's first phase is A's alone and the ball
/// two stakes around T holds it. The ball carries the 50 and takes the hold
/// the whole search takes, A's.
#[test]
fn a_ball_that_holds_the_whole_searchs_paths_takes_the_reservation() {
    let (edges, _, seeds) = tied_routes();
    let (a, t, n) = (1usize, 7usize, 8usize);
    let backers = backers_of(&edges);
    let graph = Graph::with_backers(&edges, &backers);
    let balls = BALLS.with(|b| b.get());
    let (mut r, mut cm) = (Reservations::new(), Committed::new());
    let got = reserve(graph, &mut r, &mut cm, &seeds, t, n, 50).expect("covered");
    assert!(BALLS.with(|b| b.get()) > balls, "a ball carried it");
    assert_eq!(got.seed, vec![(a, 50)]);
    let (mut rw, mut cw) = (Reservations::new(), Committed::new());
    let whole = whole_search(|| reserve(graph, &mut rw, &mut cw, &seeds, t, n, 50));
    assert_eq!(Some(got), whole, "the whole search's hold");
    assert_eq!((r, cm), (rw, cw));
}

/// **What no nearer neighbourhood carries is drawn as the whole search
/// draws it.** 150 is more than A's free route carries, so no
/// neighbourhood short of the whole graph carries it, and the whole search
/// takes C's route first and A's for the rest: the amount covered is the
/// whole search's, and so is the hold.
#[test]
fn what_no_nearer_neighbourhood_carries_is_drawn_as_the_whole_search_draws_it() {
    let (edges, held, seeds) = tied_routes();
    let (c_id, a, t, n) = (0usize, 1usize, 7usize, 8usize);
    let backers = backers_of(&edges);
    let (mut r, mut c) = (held.clone(), Committed::new());
    let got = reserve(Graph::with_backers(&edges, &backers), &mut r, &mut c, &seeds, t, n, 150).expect("covered");
    assert_eq!(got.seed, vec![(c_id, 100), (a, 50)]);
    let (mut r, mut c) = (held, Committed::new());
    assert_eq!(reserve(Graph::with_backers(&edges, &backers), &mut r, &mut c, &seeds, t, n, 250), None);
}

/// **A reservation takes the whole search's hold, arc for arc**, ball or
/// no ball: over three hundred random graphs with holds standing, fixed and
/// pooled, partial and whole, on the credit and the write reading, every
/// reservation answers what the same reservation answers with no ball
/// tried, and leaves the same maps. The rounds must include reservations a
/// ball took and ones it gave to the whole search.
///
/// Mutation that bites: drop the deepest-phase condition from
/// `Network::carried_within`; the holds part.
#[test]
fn a_reservation_takes_the_whole_searchs_hold_arc_for_arc() {
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let (mut by_ball, mut by_whole) = (0u32, 0u32);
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
        let g = Graph::with_backers(&e, &b);
        let (mut h, mut c, mut p) = (Reservations::new(), Committed::new(), Flow::default());
        for _ in 0..8 {
            let debtor = rng.below(n as u64) as usize;
            let amount = 1 + rng.below(1_200);
            let partial = rng.below(2) == 0;
            let own = rng.below(3) == 0;
            let pooled = rng.below(2) == 0 && (own || !seeds.iter().any(|&(u, _)| u == debtor));
            type Taken = (Vec<((usize, usize), i64)>, Vec<(usize, u64)>);
            let take = |h: &mut Reservations, c: &mut Committed, p: &mut Flow| -> Option<Taken> {
                if pooled {
                    let shift = if partial {
                        reserve_pooled_up_to(g, h, c, p.as_pool(), &seeds, debtor, n, amount, own)
                    } else {
                        reserve_pooled(g, h, c, p.as_pool(), &seeds, debtor, n, amount, own)
                    }?;
                    Some((shift.arcs, shift.seed))
                } else {
                    let held = match (partial, own) {
                        (true, _) => reserve_up_to(g, h, c, &seeds, debtor, n, amount),
                        (false, true) => reserve_with_own_seed(g, h, c, &seeds, debtor, n, amount),
                        (false, false) => reserve(g, h, c, &seeds, debtor, n, amount),
                    }?;
                    Some((held.edges.iter().map(|&(k, v)| (k, v as i64)).collect(), held.seed))
                }
            };
            let (mut hw, mut cw, mut pw) = (h.clone(), c.clone(), p.clone());
            let whole = whole_search(|| take(&mut hw, &mut cw, &mut pw));
            let balls = BALLS.with(|b| b.get());
            let got = take(&mut h, &mut c, &mut p);
            assert_eq!(got, whole, "round {round}: the ball took another hold");
            assert_eq!((&h, &c, &p), (&hw, &cw, &pw), "round {round}: the maps parted");
            if got.is_some() {
                if BALLS.with(|b| b.get()) > balls {
                    by_ball += 1;
                } else {
                    by_whole += 1;
                }
            }
        }
    }
    assert!(
        by_ball > 100 && by_whole > 100,
        "{by_ball} taken on a ball, {by_whole} on the whole: the rounds say little"
    );
}

/// **A network built with a ball reads what a fresh query reads**, figure
/// for figure: over three hundred random graphs with pooled draws and
/// fixed holds standing, for `capacity` and for `capacity_in` with the
/// target's own seed in and out, a `Built` given a random hint answers
/// every reading (a random release of a random debtor's pooled draw, a
/// random limit) as the fresh path does, and leaves the maps as they were.
/// The rounds must include readings the ball carried and readings it
/// could not, which build the whole network.
///
/// Mutation that bites: answer a ball reading's figure even when it falls
/// short of the limit (`got >= limit` to `true` in `Built::reading`).
#[test]
fn a_network_built_with_a_ball_reads_what_a_fresh_query_reads() {
    let mut rng = Rng(0x9FB2_1C65_1E98_DF25);
    let (mut carried, mut short) = (0u32, 0u32);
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
        let g = Graph::with_backers(&e, &b);
        let (mut held, mut pool) = (Flow::default(), Flow::default());
        let mut drawn: BTreeMap<usize, u64> = BTreeMap::new();
        for _ in 0..10 {
            let debtor = rng.below(n as u64) as usize;
            let amount = 1 + rng.below(800);
            if seeds.iter().any(|&(u, _)| u == debtor) {
                reserve(g, &mut held.arcs, &mut held.seed, &seeds, debtor, n, amount);
            } else if let Some(s) = reserve_pooled_up_to(
                g,
                &mut held.arcs,
                &mut held.seed,
                pool.as_pool(),
                &seeds,
                debtor,
                n,
                amount,
                false,
            ) {
                *drawn.entry(debtor).or_insert(0) += s.seed.iter().map(|&(_, a)| a).sum::<u64>();
            }
        }
        for _ in 0..3 {
            let buyer = rng.below(n as u64) as usize;
            let (debtor, owes) = match drawn.iter().nth(rng.below(drawn.len().max(1) as u64) as usize) {
                Some((&d, &a)) => (d, a),
                None => (rng.below(n as u64) as usize, 0),
            };
            let hint = 1 + rng.below(1_500);
            for how in [Reading::Forward, Reading::Movable(false), Reading::Movable(true)] {
                let mut built = match how {
                    Reading::Forward => Built::capacity(g, &held.arcs, &held.seed, &seeds, &[buyer], n, hint),
                    Reading::Movable(own) => {
                        Built::capacity_in(g, held.view(), &pool.arcs, &seeds, &[buyer], n, own, hint)
                    }
                };
                for i in 0..6 {
                    let release = if i == 0 { owes } else { rng.below(owes + owes / 4 + 2) };
                    let limit = match rng.below(3) {
                        0 => hint,
                        1 => u64::MAX,
                        _ => 1 + rng.below(1_500),
                    };
                    let maps = (held.clone(), pool.clone());
                    let got = built.residual_with_release(
                        g,
                        &mut held.arcs,
                        &mut held.seed,
                        pool.as_pool(),
                        debtor,
                        release,
                        limit,
                    );
                    assert_eq!((held.clone(), pool.clone()), maps, "round {round}: a reading left the maps changed");
                    let (fresh, _, _) =
                        fresh_reading(g, &mut held, &mut pool, &seeds, &[buyer], n, how, debtor, release, limit);
                    assert_eq!(got, fresh, "round {round}, {how:?}: release {release}, limit {limit}");
                    if built.ball.is_some() {
                        if built.net.is_none() {
                            carried += 1;
                        } else {
                            short += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(
        carried > 200 && short > 50,
        "{carried} readings on the ball alone, {short} after it: the rounds say little"
    );
}

/// **No index changes a hold.** The tied routes, with a hub H staking T
/// and backed by dead-end accounts enough that the walk reads near
/// `BALL_FLOOR_READS`. Three indexes of the one ledger: exact; carrying a
/// stale entry (C named as a backer of T, a stake that does not stand),
/// which walks C into the first ball; and naming every backer twice,
/// which doubles what the walk reads. Every one takes the hold the whole
/// search takes, with balls tried or not.
#[test]
fn no_index_changes_a_hold() {
    let (mut edges, held, seeds) = tied_routes();
    let (c, t) = (0usize, 7usize);
    let hub = 8usize;
    let dead = BALL_FLOOR_READS / 2 - 64;
    edges.insert((hub, t), 100);
    for i in 0..dead {
        edges.insert((hub + 1 + i, hub), 100);
    }
    let n = hub + 1 + dead;
    let exact = backers_of(&edges);
    let mut stale = exact.clone();
    stale.get_mut(&t).expect("T is backed").push(c);
    let mut doubled = exact.clone();
    for list in doubled.values_mut() {
        let again = list.clone();
        list.extend(again);
    }
    let (mut rw, mut cw) = (held.clone(), Committed::new());
    let whole = whole_search(|| reserve(Graph::whole(&edges), &mut rw, &mut cw, &seeds, t, n, 50));
    for (name, index) in [("exact", &exact), ("stale", &stale), ("doubled", &doubled)] {
        for amount in [50, 60, 150] {
            let (mut r, mut cm) = (held.clone(), Committed::new());
            let (mut rw, mut cw) = (held.clone(), Committed::new());
            let got = reserve(Graph::with_backers(&edges, index), &mut r, &mut cm, &seeds, t, n, amount);
            let want = whole_search(|| reserve(Graph::whole(&edges), &mut rw, &mut cw, &seeds, t, n, amount));
            assert_eq!(got, want, "{name} index, {amount}: the whole search's hold");
        }
    }
    assert!(whole.is_some());
}

/// **The search as it stood before the sink-cut limit and the early
/// stop of the level pass**, frozen: `levels`, `search` and `search_all`
/// copied from the tree before either change, renamed and nothing else.
/// What the oracle below holds today's search to.
impl Network {
    fn frozen_levels(&self, level: &mut Vec<u32>, q: &mut VecDeque<usize>) -> bool {
        let nodes = self.head_start.len() - 1;
        level.clear();
        level.resize(nodes, u32::MAX);
        level[self.src] = 0;
        q.clear();
        q.push_back(self.src);
        while let Some(u) = q.pop_front() {
            for &a in self.out(u) {
                let a = a as usize;
                if self.cap[a] > 0 && level[self.to[a]] == u32::MAX {
                    level[self.to[a]] = level[u] + 1;
                    q.push_back(self.to[a]);
                }
            }
        }
        level[self.snk] != u32::MAX
    }

    fn frozen_search<const LOG: bool>(&mut self, limit: u64) -> u64 {
        let mut total = 0u64;
        let mut level = std::mem::take(&mut self.aux.level);
        let mut queue = std::mem::take(&mut self.aux.queue);
        let mut next_arc = std::mem::take(&mut self.aux.next_arc);
        let mut path = std::mem::take(&mut self.aux.path);
        while total < limit {
            if !self.frozen_levels(&mut level, &mut queue) {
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

    fn frozen_search_all<const LOG: bool>(&mut self, limit: u64) -> u64 {
        let mut got = self.frozen_search::<LOG>(limit);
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
            got += self.frozen_search::<LOG>(limit - got);
        }
        got
    }
}

/// What the frozen search is compared on: a random residual network over
/// `m` nodes, built twice from one description.
struct RawNet {
    m: usize,
    arcs: Vec<(usize, usize, u64, u64)>,
    seeds: Vec<(usize, u64)>,
    targets: Vec<usize>,
    rev: Vec<(usize, u64)>,
}

impl RawNet {
    fn draw(rng: &mut Rng) -> Self {
        let m = 2 + rng.below(30) as usize;
        let cap = |rng: &mut Rng| match rng.below(8) {
            0 => 0,
            1 => 1 << 40,
            _ => 1 + rng.below(2_000),
        };
        let mut arcs = Vec::new();
        for _ in 0..rng.below(5 * m as u64) {
            let (u, v) = (rng.below(m as u64) as usize, rng.below(m as u64) as usize);
            // A residual standing part-way through a search: some reverse
            // arcs already carry what an earlier push gave them.
            let back = if rng.below(3) == 0 { 1 + rng.below(500) } else { 0 };
            arcs.push((u, v, cap(rng), back));
        }
        let seeds = (0..1 + rng.below(4))
            .map(|_| (rng.below(m as u64) as usize, cap(rng)))
            .collect();
        let targets = (0..1 + rng.below(3)).map(|_| rng.below(m as u64) as usize).collect();
        let mut rev = Vec::new();
        for i in 0..arcs.len() {
            if rng.below(3) == 0 {
                rev.push((2 * i, 1 + rng.below(800)));
            }
        }
        RawNet { m, arcs, seeds, targets, rev }
    }

    fn build(&self) -> Network {
        let mut net = Network::fresh();
        net.src = self.m;
        net.snk = self.m + 1;
        for &(u, v, c, back) in &self.arcs {
            let a = net.arc(u, v, c);
            net.cap[a ^ 1] = back;
        }
        for &(v, c) in &self.seeds {
            net.arc(net.src, v, c);
        }
        for &t in &self.targets {
            net.arc(t, net.snk, UNBOUNDED);
        }
        net.index(self.m + 2);
        net.rev = self.rev.clone();
        net
    }
}

/// A ledger network as a query builds it, from a random description:
/// stakes, holds and a pool standing, seed members, one to three targets
/// (seed members and repeats among them), a target's own seed in or out,
/// the pool movable or not, built whole or over its region.
#[allow(clippy::type_complexity)]
fn ledger_net(rng: &mut Rng) -> Box<dyn Fn() -> Network> {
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
    let mut held = Reservations::new();
    let mut pool = Reservations::new();
    for (&key, &w) in &e {
        if rng.below(3) == 0 {
            let h = rng.below(w + 1);
            if h > 0 {
                held.insert(key, h);
                let p = rng.below(h + 1);
                if p > 0 {
                    pool.insert(key, p);
                }
            }
        }
    }
    let mut held_seed = Committed::new();
    for &(u, s) in &seeds {
        if rng.below(2) == 0 {
            held_seed.insert(u, rng.below(s + 1));
        }
    }
    let targets: Vec<usize> = (0..1 + rng.below(3)).map(|_| rng.below(n as u64) as usize).collect();
    let (own_seed, reroute, indexed) = (rng.below(2) == 0, rng.below(2) == 0, rng.below(2) == 0);
    let space = if rng.below(2) == 0 { n } else { 64 * n };
    let backers = backers_of(&e);
    Box::new(move || {
        let graph = if indexed { Graph::with_backers(&e, &backers) } else { Graph::whole(&e) };
        let load = Load { held: &held, held_seed: &held_seed, pool: &pool, reroute };
        Network::build(graph, load, &seeds, &targets, space, own_seed)
    })
}

/// **The search pushes what the frozen search pushes**, write for write:
/// over random residual networks — raw ones, reverse arcs part-filled and
/// several targets among them, and ledger networks as every query builds
/// them — a run of searches, one or two phases, logged and not, at limits
/// from nothing past the maximum flow, each on the residual the last left
/// or the network as built. After every search the figure, every arc's
/// capacity, the deepest phase and the undo log are the frozen search's
/// to the bit; the log holds each push's arcs and what they had, in the
/// order written, so it pins the sequence of pushes itself. The rounds
/// must include searches the sink's cut stopped early and level passes
/// the sink stopped short of labelling everything, or the comparison
/// says nothing.
///
/// Mutations that bite: stop a level pass one level early, labelling the
/// sink from the first node labelled that has an arc into it (the other
/// targets of that level go unlabelled); count only the stakes and seed
/// into a target in `Network::sink_cut`, leaving out what the reverses of
/// its own out-arcs carry.
#[test]
fn the_search_pushes_what_the_frozen_search_pushes() {
    let mut rng = Rng(0x6A09_E667_F3BC_C909);
    let (mut cut_stops, mut short_passes, mut searches) = (0u32, 0u32, 0u32);
    for round in 0..4_000 {
        let make: Box<dyn Fn() -> Network> = if round % 2 == 0 {
            let raw = RawNet::draw(&mut rng);
            Box::new(move || raw.build())
        } else {
            ledger_net(&mut rng)
        };
        let max = make().frozen_search_all::<false>(u64::MAX);
        let (mut old, mut new) = (make(), make());
        for step in 0..6 {
            // The level pass on the residual as it stands: the stop must
            // leave every level below the sink's as the full pass has it.
            let (mut full, mut cut_short, mut q) = (Vec::new(), Vec::new(), VecDeque::new());
            let reached = old.frozen_levels(&mut full, &mut q);
            assert_eq!(new.levels(&mut cut_short, &mut q), reached, "round {round}: the sink reached");
            if reached {
                let l = full[old.snk];
                assert_eq!(cut_short[new.snk], l);
                for (v, (&f, &s)) in full.iter().zip(&cut_short).enumerate() {
                    assert!(f >= l || f == s, "round {round}: node {v} at {f} read {s}");
                    assert!(s == u32::MAX || s == f, "round {round}: node {v} labelled {s}, not {f}");
                }
                short_passes += full.iter().zip(&cut_short).any(|(f, s)| f != s) as u32;
            }
            let sink_cut = new.sink_cut();
            let limit = match rng.below(9) {
                0 => 0,
                1 => 1,
                2 => u64::MAX,
                3 => sink_cut,
                4 => sink_cut.saturating_add(1),
                5 => max,
                6 => max.saturating_add(1),
                7 => max.saturating_sub(1),
                _ => 1 + rng.below(3_000),
            };
            let (all, log) = (rng.below(2) == 0, rng.below(2) == 0);
            let (a, b) = match (all, log) {
                (true, true) => (old.frozen_search_all::<true>(limit), new.search_all::<true>(limit)),
                (true, false) => (old.frozen_search_all::<false>(limit), new.search_all::<false>(limit)),
                (false, true) => (old.frozen_search::<true>(limit), new.search::<true>(limit)),
                (false, false) => (old.frozen_search::<false>(limit), new.search::<false>(limit)),
            };
            let ctx = format!("round {round}, step {step}, limit {limit}, both phases {all}, logged {log}");
            assert_eq!(a, b, "{ctx}: the figure");
            assert_eq!(old.cap, new.cap, "{ctx}: the arcs");
            assert_eq!(old.deepest, new.deepest, "{ctx}: the deepest phase");
            assert_eq!(old.aux.undo, new.aux.undo, "{ctx}: the pushes");
            searches += 1;
            if !all && b == sink_cut && sink_cut < limit && sink_cut > 0 {
                cut_stops += 1;
            }
            match rng.below(3) {
                0 => {
                    old.undo_log();
                    new.undo_log();
                    old.aux.undo.clear();
                    new.aux.undo.clear();
                }
                1 => {
                    old.deepest = 0;
                    new.deepest = 0;
                }
                _ => {}
            }
        }
    }
    assert!(
        cut_stops > 200 && short_passes > 2_000,
        "{cut_stops} searches stopped by the sink's cut, {short_passes} passes stopped short, of {searches}"
    );
}

/// Networks `f` built for the whole search on this thread, balls not
/// counted, and the balls whose sink side it found shut.
fn whole_builds_in<T>(f: impl FnOnce() -> T) -> (T, u64, u64) {
    let (w, c) = (WHOLE.with(|b| b.get()), SHUT.with(|b| b.get()));
    let out = f();
    (out, WHOLE.with(|b| b.get()) - w, SHUT.with(|b| b.get()) - c)
}

/// **A figure asked past the target's cut is read on a ball.** T is backed
/// by four accounts at 100 each, and each of them by the seed member S at
/// 1,000: the cut around T, 400, is the most it can draw. Asked a million,
/// or without a limit, every reading — the forward one, the pool's, and
/// a network built once with the million as its hint — answers 400 on
/// the ball two stakes round T, which carries the cut; the whole network
/// is never built. Without the clamp no ball is tried for more than S's
/// seed, and every one of them builds the whole network.
#[test]
fn a_figure_asked_past_the_targets_cut_is_read_on_a_ball() {
    let (s, z, t) = (0usize, 1usize, 6usize);
    let n = 7;
    let seeds = [(s, 10_000u64)];
    let mut edges: Edges = [((z, s), 5)].into();
    for a in 2..6 {
        edges.insert((s, a), 1_000);
        edges.insert((a, t), 100);
    }
    let backers = backers_of(&edges);
    let g = Graph::with_backers(&edges, &backers);
    let (r, c, pool) = (Reservations::new(), Committed::new(), Reservations::new());
    for limit in [1_000_000, u64::MAX] {
        let (got, whole, _) = whole_builds_in(|| capacity(g, &r, &c, &seeds, &[t], n, limit));
        assert_eq!((got, whole), (400, 0), "forward, limit {limit}");
        let (got, whole, _) = whole_builds_in(|| capacity_in(g, (&r, &c), &pool, &seeds, &[t], n, limit, false));
        assert_eq!((got, whole), (400, 0), "on the pool, limit {limit}");
        assert_eq!(whole_search(|| capacity(g, &r, &c, &seeds, &[t], n, limit)), 400, "the whole search's");
    }
    let (got, whole, _) = whole_builds_in(|| {
        let mut built = Built::capacity_in(g, (&r, &c), &pool, &seeds, &[t], n, false, 1_000_000);
        let (mut r, mut c, mut p, mut ps) = (r.clone(), c.clone(), pool.clone(), Committed::new());
        built.residual_with_release(g, &mut r, &mut c, PoolMut { arcs: &mut p, seed: &mut ps }, s, 0, 1_000_000)
    });
    assert_eq!((got, whole), (400, 0), "a network built once");
}

/// **A cut shut inside a ball is read without the whole search.** T is
/// backed at 1,000 by B, and B only at 10 by the seed member S: the cut
/// around T carries 1,000, the flow 10. The ball two stakes round T runs
/// out at 10 with B and T unreached and nothing outside the ball staking
/// either, so 10 is the figure, read without the whole network. Beside it
/// a second route C ← D ← E ← S2: D's backer E is outside that ball and
/// stakes it freely, so the ball's side is open and the ball four stakes
/// round, which holds the route, answers 1,010, as the whole search does.
///
/// Mutation that bites: let a stake into the sink's side from outside the
/// ball pass in `Network::sink_side_closed`; the second figure reads 10.
#[test]
fn a_cut_shut_inside_a_ball_is_read_without_the_whole_search() {
    let (s, z, b, t) = (0usize, 1usize, 2usize, 3usize);
    let seeds = vec![(s, 10_000u64)];
    let thin: Edges = [((z, s), 5), ((s, b), 10), ((b, t), 1_000)].into();
    let backers = backers_of(&thin);
    let g = Graph::with_backers(&thin, &backers);
    let (r, c) = (Reservations::new(), Committed::new());
    let (got, whole, shut) = whole_builds_in(|| capacity(g, &r, &c, &seeds, &[t], 4, 1_000_000));
    assert_eq!((got, whole), (10, 0), "the thin backer's figure, on the ball");
    assert!(shut > 0, "settled by the shut side");
    assert_eq!(whole_search(|| capacity(g, &r, &c, &seeds, &[t], 4, 1_000_000)), 10);

    let (cc, d, e, s2, y, x) = (4usize, 5, 6, 7, 8, 9);
    let mut two = thin.clone();
    two.extend([((cc, t), 1_000), ((d, cc), 1_000), ((e, d), 1_000), ((s2, e), 1_000), ((y, s2), 5), ((x, y), 5)]);
    let seeds = vec![(s, 10_000u64), (s2, 10_000)];
    let backers = backers_of(&two);
    let g = Graph::with_backers(&two, &backers);
    let n = 10;
    let want = whole_search(|| capacity(g, &r, &c, &seeds, &[t], n, 1_000_000));
    assert_eq!(want, 1_010, "both routes");
    let (got, whole, _) = whole_builds_in(|| capacity(g, &r, &c, &seeds, &[t], n, 1_000_000));
    assert_eq!((got, whole), (want, 0), "the open side goes to a larger ball, which shuts it");
    let mut built = Built::capacity(g, &r, &c, &seeds, &[t], n, 1_000_000);
    let (mut rr, mut cm, mut p, mut ps) = (r.clone(), c.clone(), Reservations::new(), Committed::new());
    let read =
        built.residual_with_release(g, &mut rr, &mut cm, PoolMut { arcs: &mut p, seed: &mut ps }, s, 0, u64::MAX);
    assert_eq!(read, want, "a network built once");
}

/// **The side read is the smallest the flow leaves.** T is backed at 1,000
/// by B, and B at 10 by the seed member S and at 50 by X, whose stake is
/// held whole; X is backed freely by Q, one stake past the ball two stakes
/// round T. That ball runs out at 10. X is neither reached from the source
/// nor reaches the sink, and the side that can still reach the sink, B and
/// T, has every backer inside the ball: 10 is the figure, read on the ball.
/// The side the source no longer reaches holds X too, open to Q, and
/// would send the reading to the whole search for the same 10.
#[test]
fn the_side_read_is_the_smallest_the_flow_leaves() {
    let (s, b, t, x, q, z, r) = (0usize, 1, 2, 3, 4, 5, 6);
    let n = 7;
    let seeds = [(s, 10_000u64)];
    let edges: Edges = [((s, b), 10), ((b, t), 1_000), ((x, b), 50), ((q, x), 50), ((z, s), 5), ((r, q), 5)].into();
    let held: Reservations = [((x, b), 50)].into();
    let backers = backers_of(&edges);
    let g = Graph::with_backers(&edges, &backers);
    let c = Committed::new();
    assert_eq!(whole_search(|| capacity(g, &held, &c, &seeds, &[t], n, 1_000_000)), 10);
    let (got, whole, shut) = whole_builds_in(|| capacity(g, &held, &c, &seeds, &[t], n, 1_000_000));
    assert_eq!((got, whole), (10, 0), "read on the ball");
    assert!(shut > 0);
}

/// **Pooled flow out of the sink's side opens it.** T has no free stake in:
/// S → T is held whole by W's pooled draw S → T → W. Rerouted, W's draw
/// goes S → V → W and the cancelled T → W hands T its 10, so T may draw 10
/// on the pool. The ball one stake round T is forward and finds nothing,
/// with T unreached and every backer of T inside it, but T's pooled flow
/// out is a way in the whole search takes, so the ball does not settle it.
///
/// Mutations that bite: drop the pooled term from
/// `Network::sink_side_closed` (the pool's figure reads 0), or from
/// `inflow_bound` (the clamp falls below the reroute).
#[test]
fn pooled_flow_out_of_the_sink_side_opens_it() {
    let (s, t, w, v, z) = (0usize, 1, 2, 3, 4);
    let n = 5;
    let seeds = [(s, 100u64)];
    let edges: Edges = [((s, t), 10), ((t, w), 10), ((s, v), 10), ((v, w), 10), ((z, s), 5)].into();
    let backers = backers_of(&edges);
    let g = Graph::with_backers(&edges, &backers);
    let held = Flow { arcs: [((s, t), 10), ((t, w), 10)].into(), seed: [(s, 10)].into() };
    let pool = held.clone();
    let want = whole_search(|| capacity_in(g, held.view(), &pool.arcs, &seeds, &[t], n, 1_000, false));
    assert_eq!(want, 10, "the reroute");
    assert_eq!(capacity_in(g, held.view(), &pool.arcs, &seeds, &[t], n, 1_000, false), want);
    assert_eq!(capacity_in(g, held.view(), &pool.arcs, &seeds, &[t], n, u64::MAX, false), want);
    assert_eq!(capacity(g, &held.arcs, &held.seed, &seeds, &[t], n, 1_000), 0, "forward, nothing");
    let mut built = Built::capacity_in(g, held.view(), &pool.arcs, &seeds, &[t], n, false, 1_000);
    let (mut h, mut p) = (held.clone(), pool.clone());
    assert_eq!(built.residual_with_release(g, &mut h.arcs, &mut h.seed, p.as_pool(), w, 0, 1_000), want);
}

/// **A figure a ball settles is the whole search's**, over random graphs,
/// sparse and dense, with holds and a pool standing: `capacity`,
/// `capacity_with_own_seed` and `capacity_in` with the target's own seed
/// in and out, at limits from a unit to past every cut and none, and a
/// network built once with a random hint read with random releases, each
/// answers what the same reading answers with no ball tried. The rounds
/// must include figures read on a ball past the target's cut and figures
/// a shut side settled, or the comparison says nothing.
///
/// Mutations that bite: let a stake into the sink's side from outside the
/// ball pass, or a pooled flow out of it, in `Network::sink_side_closed`;
/// answer a ball's figure whenever its search ran out.
#[test]
fn a_figure_a_ball_settles_is_the_whole_searchs() {
    let mut rng = Rng(0xBB67_AE85_84CA_A73B);
    let (mut past_cut, mut shut_figures, mut readings) = (0u64, 0u64, 0u64);
    for round in 0..800 {
        let n = 16 + rng.below(96) as usize;
        let k = 1 + rng.below(4) as usize;
        let mut seeds = BTreeMap::new();
        for _ in 0..k {
            seeds.insert(rng.below(n as u64) as usize, 1 + rng.below(20_000));
        }
        let seeds: Vec<(usize, u64)> = seeds.into_iter().collect();
        // Some accounts thinly backed, so that cuts lie deeper than the
        // target's own stakes.
        let thin: Vec<bool> = (0..n).map(|_| rng.below(3) == 0).collect();
        let mut e = Edges::new();
        let degree = if round % 2 == 0 { 1 + rng.below(2) } else { 2 + rng.below(4) };
        for _ in 0..degree * n as u64 {
            let (c, d) = (rng.below(n as u64) as usize, rng.below(n as u64) as usize);
            if c != d {
                e.insert((c, d), if thin[d] { 1 + rng.below(20) } else { 1 + rng.below(2_000) });
            }
        }
        let b = backers_of(&e);
        let g = Graph::with_backers(&e, &b);
        let (mut held, mut pool) = (Flow::default(), Flow::default());
        let mut drawn: BTreeMap<usize, u64> = BTreeMap::new();
        for _ in 0..8 {
            let debtor = rng.below(n as u64) as usize;
            let amount = 1 + rng.below(800);
            if seeds.iter().any(|&(u, _)| u == debtor) {
                reserve(g, &mut held.arcs, &mut held.seed, &seeds, debtor, n, amount);
            } else if let Some(sh) = reserve_pooled_up_to(
                g,
                &mut held.arcs,
                &mut held.seed,
                pool.as_pool(),
                &seeds,
                debtor,
                n,
                amount,
                false,
            ) {
                *drawn.entry(debtor).or_insert(0) += sh.seed.iter().map(|&(_, a)| a).sum::<u64>();
            }
        }
        for _ in 0..4 {
            let t = rng.below(n as u64) as usize;
            let limit = match rng.below(4) {
                0 => u64::MAX,
                1 => 1_000_000_000,
                _ => 1 + rng.below(3_000),
            };
            for how in 0..4 {
                let read = || match how {
                    0 => capacity(g, &held.arcs, &held.seed, &seeds, &[t], n, limit),
                    1 => capacity_with_own_seed(g, &held.arcs, &held.seed, &seeds, &[t], n, limit),
                    _ => capacity_in(g, held.view(), &pool.arcs, &seeds, &[t], n, limit, how == 3),
                };
                let want = whole_search(read);
                let (got, whole, shut) = whole_builds_in(read);
                assert_eq!(got, want, "round {round}, reading {how}, target {t}, limit {limit}");
                readings += 1;
                past_cut += (whole == 0 && got < limit && shut == 0 && got > 0) as u64;
                shut_figures += (whole == 0 && shut > 0) as u64;
            }
            let (debtor, owes) = match drawn.iter().nth(rng.below(drawn.len().max(1) as u64) as usize) {
                Some((&d, &a)) => (d, a),
                None => (rng.below(n as u64) as usize, 0),
            };
            let hint = if rng.below(2) == 0 { 1_000_000_000 } else { 1 + rng.below(3_000) };
            for own in [false, true] {
                let built_of = || Built::capacity_in(g, held.view(), &pool.arcs, &seeds, &[t], n, own, hint);
                let (mut built, mut whole) = (built_of(), whole_search(built_of));
                for _ in 0..4 {
                    let release = rng.below(owes + 2);
                    let limit = if rng.below(2) == 0 { hint } else { 1 + rng.below(3_000) };
                    let (h0, p0) = (held.clone(), pool.clone());
                    let got = built.residual_with_release(
                        g,
                        &mut held.arcs,
                        &mut held.seed,
                        pool.as_pool(),
                        debtor,
                        release,
                        limit,
                    );
                    let want = whole_search(|| {
                        whole.residual_with_release(
                            g,
                            &mut held.arcs,
                            &mut held.seed,
                            pool.as_pool(),
                            debtor,
                            release,
                            limit,
                        )
                    });
                    assert_eq!(got, want, "round {round}, built, own {own}, release {release}, limit {limit}");
                    assert_eq!((&held, &pool), (&h0, &p0), "round {round}: the maps moved");
                    readings += 1;
                }
            }
        }
    }
    assert!(
        past_cut > 200 && shut_figures > 200,
        "{past_cut} figures read on a ball past the cut, {shut_figures} settled by a shut side, of {readings}"
    );
}
