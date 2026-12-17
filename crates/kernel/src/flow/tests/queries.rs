//! Tests of the capacity readings: a newcomer earns capacity by being backed, and a seed
//! member's exposure is its seed however many it backs.

use crate::flow::held::Held;
use crate::flow::network::{Graph, PHASE_TWO};
use crate::flow::pooled::{capacity_in, reserve_pooled, reserve_pooled_up_to};
use crate::flow::queries::{capacity, capacity_with_own_seed};
use crate::flow::reserve::{reserve_preferring, reserve_up_to, reserve_with_own_seed};
use crate::flow::stake::committed_total;
use crate::flow::{reserve, stake, Committed, Edges, Flow, PoolMut, Reservations, NO_ARCS};

use super::{back, backers_of, builds_in, cap, cut, founded, Rng, SEED};

#[test]
fn a_fresh_key_is_worth_nothing() {
    let (e, seeds) = founded(6);
    assert_eq!(cap(&e, &seeds, 42, 60), 0);
}

#[test]
fn a_newcomer_earns_capacity_by_being_backed() {
    let (mut e, seeds) = founded(6);
    let n = 60;
    assert_eq!(cap(&e, &seeds, 10, n), 0);
    back(&mut e, &seeds, 0, 10, n);
    assert_eq!(cap(&e, &seeds, 10, n), SEED);
}

#[test]
fn wash_trading_creates_nothing() {
    // Two accounts nobody backs, settling enormous amounts forever.
    let (mut e, seeds) = founded(6);
    let n = 60;
    for _ in 0..2000 {
        back(&mut e, &seeds, 40, 41, n);
        back(&mut e, &seeds, 41, 40, n);
    }
    assert_eq!(cut(&e, &seeds, &[40, 41], n), 0);
}

#[test]
fn selling_confers_nothing_on_the_seller() {
    // Standing runs creditor -> debtor, so it is evidence of having owed
    // and paid. A member who only ever delivers accumulates none of it,
    // however much they deliver and to however many people who have it.
    let (mut e, seeds) = founded(6);
    let n = 120;
    let buyers: Vec<usize> = (10..30).collect();
    for (i, &b) in buyers.iter().enumerate() {
        back(&mut e, &seeds, i % 6, b, n);
    }
    let seller = 90;
    for _ in 0..100 {
        for &b in &buyers {
            back(&mut e, &seeds, seller, b, n);
        }
    }
    assert_eq!(cap(&e, &seeds, seller, n), 0, "2000 settled sales are worth nothing");
    // One honoured debt, and the picture changes at once.
    back(&mut e, &seeds, buyers[0], seller, n);
    assert_eq!(cap(&e, &seeds, seller, n), SEED);
}

#[test]
fn conferring_more_than_you_hold_is_a_no_op() {
    // A flow network holds source arcs and edge weights. An edge carries
    // only what reaches its tail, so raising what a member may confer above
    // their own inflow changes nothing at all.
    let (mut e, seeds) = founded(1);
    let n = 60;
    back(&mut e, &seeds, 0, 10, n);
    for granted in [SEED, 50_000, 1_000_000] {
        stake(&mut e, 10, 20, u64::MAX, granted);
        assert_eq!(e[&(10, 20)], granted, "the edge really is that wide");
        assert_eq!(cap(&e, &seeds, 20, n), SEED, "and it carries only what reaches it");
    }
    // The same from an account with no inflow whatsoever.
    let mut e2 = Edges::new();
    for p in 30..50 {
        stake(&mut e2, 91, p, u64::MAX, 1_000_000);
    }
    assert_eq!(cut(&e2, &seeds, &(30..50).collect::<Vec<_>>(), n), 0);
}

#[test]
fn lending_does_not_raise_the_lenders_own_limit() {
    // Why backing is directed: capacity reflects who will carry YOU, and
    // carrying somebody else is not evidence of that.
    let (mut e, seeds) = founded(6);
    let n = 60;
    back(&mut e, &seeds, 0, 10, n);
    let before = cap(&e, &seeds, 10, n);
    for d in 20..40 {
        back(&mut e, &seeds, 10, d, n);
    }
    assert_eq!(cap(&e, &seeds, 10, n), before, "a lender gains nothing by lending");
    assert_eq!(cap(&e, &seeds, 20, n), before, "and confers it whole");
}

#[test]
fn capacity_propagates_undiminished_but_use_is_shared() {
    let (mut e, seeds) = founded(6);
    let n = 60;
    back(&mut e, &seeds, 0, 10, n);
    for hop in 10..15 {
        back(&mut e, &seeds, hop, hop + 1, n);
    }
    for hop in 10..16 {
        assert_eq!(cap(&e, &seeds, hop, n), SEED, "limits propagate along the chain");
    }
    let chain: Vec<usize> = (10..16).collect();
    assert_eq!(cut(&e, &seeds, &chain, n), SEED, "but the chain as a whole can only owe what one seed carried");
}

#[test]
fn a_seed_members_total_exposure_is_their_seed() {
    // The property that makes the role safe to open to anyone: backing
    // twenty accounts does not multiply what the seed member risks.
    let (mut e, seeds) = founded(6);
    let n = 80;
    let backed: Vec<usize> = (10..31).collect();
    for &d in &backed {
        back(&mut e, &seeds, 0, d, n);
    }
    for &d in &backed {
        assert_eq!(cap(&e, &seeds, d, n), SEED);
    }
    assert_eq!(cut(&e, &seeds, &backed, n), SEED);
}

#[test]
fn one_seed_cannot_be_lent_twice() {
    // The smallest statement of what the seed arc is for. Both borrowers
    // are backed by the same seed member and by nobody else, so their
    // reservations land on different edges and would never meet if the arc
    // they share were not charged.
    let seeds = vec![(0usize, SEED)];
    let mut e = Edges::new();
    stake(&mut e, 0, 1, u64::MAX, SEED);
    stake(&mut e, 0, 2, u64::MAX, SEED);
    let n = 8;
    assert_eq!(cap(&e, &seeds, 1, n), SEED);
    assert_eq!(cap(&e, &seeds, 2, n), SEED);
    assert_eq!(cut(&e, &seeds, &[1, 2], n), SEED, "but together, one seed");

    let (mut r, mut c) = (Reservations::new(), Committed::new());
    assert!(reserve(&e, &mut r, &mut c, &seeds, 1, n, SEED).is_some());
    assert!(
        reserve(&e, &mut r, &mut c, &seeds, 2, n, SEED).is_none(),
        "the second draw is on a seed that is already spent"
    );
    assert_eq!(committed_total(&c), SEED);
    assert!(committed_total(&c) <= cut(&e, &seeds, &[1, 2], n), "invariant 1");
}

#[test]
fn a_seed_member_is_bounded_across_every_debtor_they_back() {
    // The same thing at scale, and asserted over the SET. A per-account
    // check passes in every scene this catches.
    for k in [2usize, 5, 20, 100] {
        let seeds = vec![(0usize, SEED)];
        let mut e = Edges::new();
        for d in 1..=k {
            stake(&mut e, 0, d, u64::MAX, SEED);
        }
        let n = k + 2;
        let set: Vec<usize> = (1..=k).collect();
        let (mut r, mut c) = (Reservations::new(), Committed::new());
        let mut lent = 0;
        for d in 1..=k {
            if reserve(&e, &mut r, &mut c, &seeds, d, n, SEED).is_some() {
                lent += SEED;
            }
        }
        assert_eq!(lent, SEED, "k={k}: one seed, lent once");
        assert!(lent <= cut(&e, &seeds, &set, n), "k={k}: invariant 1");
    }
}

#[test]
fn a_malicious_seed_member_loses_only_what_they_declared() {
    let (mut e, seeds) = founded(6);
    let n = 80;
    let sybils: Vec<usize> = (50..70).collect();
    for _ in 0..50 {
        for &s in &sybils {
            back(&mut e, &seeds, 0, s, n);
            back(&mut e, &seeds, s, 0, n); // back-staking
        }
    }
    assert_eq!(cut(&e, &seeds, &sybils, n), SEED);
}

#[test]
fn a_coalition_cannot_seed_itself() {
    // Any member may declare a seed. A coalition declaring its own
    // members seed members gains nothing, because the measurement of the
    // coalition excludes seed members inside it.
    let (mut e, mut seeds) = founded(6);
    let n = 80;
    back(&mut e, &seeds, 0, 50, n); // one colluder, honestly backed
    let external = cap(&e, &seeds, 50, n);
    let coalition: Vec<usize> = std::iter::once(50).chain(60..75).collect();

    for _ in 0..8 {
        for &m in &coalition {
            let c = cap(&e, &seeds, m, n);
            if c > 0 && !seeds.iter().any(|&(x, _)| x == m) {
                seeds.push((m, c));
            }
        }
        for &m in &coalition {
            for &s in &coalition {
                back(&mut e, &seeds, m, s, n);
            }
        }
        let outside: Vec<(usize, u64)> = seeds.iter().filter(|(x, _)| !coalition.contains(x)).copied().collect();
        assert_eq!(cut(&e, &outside, &coalition, n), external, "a coalition is bounded by what backs it from outside");
    }
}

#[test]
fn admitting_a_seed_member_raises_what_everyone_else_may_owe() {
    // The set is open, so a community keeps allocating credit as founders
    // age out. Note carefully what this does NOT say: the rise is real for
    // a set that EXCLUDES the new seed members, who are genuinely outside
    // it and have genuinely accepted liability. It is not new independent
    // backing, and the closing assertion is the one that says so — measured
    // together with the people they back, the total is the founders' again.
    // A declared total is an upper bound, never a measure.
    let (mut e, mut seeds) = founded(2);
    let n = 80;
    for d in 10..14 {
        back(&mut e, &seeds, 0, d, n);
        back(&mut e, &seeds, 1, d, n);
    }
    let newcomers: Vec<usize> = (20..40).collect();
    for &d in &newcomers {
        back(&mut e, &seeds, 0, d, n);
        back(&mut e, &seeds, 1, d, n);
    }
    assert_eq!(cut(&e, &seeds, &newcomers, n), 2 * SEED, "two founders, so two seeds");

    // Two members who were themselves backed now declare a seed and put
    // it behind the same newcomers.
    seeds.push((10, SEED));
    seeds.push((11, SEED));
    for &d in &newcomers {
        back(&mut e, &seeds, 10, d, n);
        back(&mut e, &seeds, 11, d, n);
    }
    assert_eq!(cut(&e, &seeds, &newcomers, n), 4 * SEED, "four seeds stand outside this set");

    // The same question asked of the set that CONTAINS the new
    // seed members. They can only pay from standing the founders gave
    // them, so nothing was added to what the community can carry.
    let with_them: Vec<usize> = newcomers.iter().copied().chain([10, 11]).collect();
    assert_eq!(
        cut(&e, &seeds, &with_them, n),
        2 * SEED,
        "declaring against standing the community conferred adds nothing in aggregate"
    );
}

#[test]
fn capacity_is_invariant_under_insertion_order() {
    let (mut e, seeds) = founded(6);
    let n = 40;
    for (i, d) in (10..30usize).enumerate() {
        e.insert((i % 6, d), 40 + i as u64);
    }
    let first = cap(&e, &seeds, 12, n);
    let mut reversed = Edges::new();
    for (&k, &v) in e.iter().rev() {
        reversed.insert(k, v);
    }
    assert_eq!(reversed, e);
    assert_eq!(cap(&reversed, &seeds, 12, n), first);
}

#[test]
fn early_exit_agrees_with_the_full_answer() {
    let (mut e, seeds) = founded(6);
    let (r, c) = (Reservations::new(), Committed::new());
    let (n, d) = (60, 10);
    back(&mut e, &seeds, 0, d, n);
    let full = cap(&e, &seeds, d, n);
    for want in [1u64, 999, SEED] {
        assert_eq!(capacity(&e, &r, &c, &seeds, &[d], n, want), want.min(full));
    }
    assert_eq!(capacity(&e, &r, &c, &seeds, &[d], n, 10 * SEED), full);
}

/// Searches that opened the pool's reverse arcs so far on this thread.
fn phase_two() -> u64 {
    PHASE_TWO.with(|c| c.get())
}

/// **A query whose limit the forward residual carries opens no reverse
/// arc.** D draws 100 on the pool through S -> A -> D; a query into T,
/// which S -> A -> T reaches for 900, with the pool movable. Up to 900 the
/// first phase finds the limit and the pool is left alone; with no limit,
/// or one above 900, the second phase is entered. Every limit answers the
/// least of itself and the full answer.
///
/// Mutation that bites: enter the second phase whatever the first found
/// (drop `got < limit` from `search_all`); a query up to 500 opens the
/// reverse arcs.
#[test]
fn a_limit_the_forward_residual_carries_opens_no_reverse_arc() {
    let (s, a, d, t) = (0usize, 1, 2, 3);
    let edges: Edges = [((s, a), 1_000), ((a, d), 1_000), ((a, t), 1_000)].into();
    let seeds = vec![(s, 5_000u64)];
    let (mut total, mut pool) = (Flow::default(), Flow::default());
    reserve_pooled(&edges, &mut total.arcs, &mut total.seed, pool.as_pool(), &seeds, d, 4, 100, false)
        .expect("D draws on the pool");
    let ask = |limit: u64| {
        let before = phase_two();
        let got = capacity_in(&edges, total.view(), &pool.arcs, &seeds, &[t], 4, limit, false);
        (got, phase_two() - before)
    };
    assert_eq!(ask(u64::MAX), (900, 1), "no limit: the pool is searched");
    for limit in [1, 500, 899, 900] {
        assert_eq!(ask(limit), (limit, 0), "up to {limit} the forward residual carries it");
    }
    assert_eq!(ask(901), (900, 1), "past what the forward residual carries the pool is searched");
}

/// **A limited query answers the least of its limit and the full answer**,
/// pool movable or not, on random graphs with pooled draws standing: the
/// reading a stake is capped by (`min(amount, conferrable)`) is the same
/// whether the conferrable is found whole or up to the amount. And the
/// pool is searched only when the forward residual falls short: a limit
/// the forward reading carries never enters the second phase.
///
/// Mutations that bite: let an augmentation pass what is left of the limit
/// (drop the `.min(want)` in `search`); enter the second phase whatever the
/// first found.
#[test]
fn a_limited_query_answers_the_least_of_its_limit_and_the_full_answer() {
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let (mut searched, mut left_alone) = (0u32, 0u32);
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
        let (mut total, mut pool) = (Flow::default(), Flow::default());
        for _ in 0..1 + rng.below(8) {
            let debtor = rng.below(n as u64) as usize;
            if seeds.iter().any(|&(u, _)| u == debtor) {
                continue;
            }
            let amount = 1 + rng.below(800);
            let _ = reserve_pooled_up_to(
                &e,
                &mut total.arcs,
                &mut total.seed,
                pool.as_pool(),
                &seeds,
                debtor,
                n,
                amount,
                false,
            );
        }
        let set: Vec<usize> = (0..1 + rng.below(3)).map(|_| rng.below(n as u64) as usize).collect();
        for own in [false, true] {
            let ask = |limit: u64| {
                let before = phase_two();
                let got = capacity_in(&e, total.view(), &pool.arcs, &seeds, &set, n, limit, own);
                (got, phase_two() - before)
            };
            let (full, entries) = ask(u64::MAX);
            searched += entries as u32;
            let forward = capacity_in(&e, total.view(), &NO_ARCS, &seeds, &set, n, u64::MAX, own);
            for limit in [0, 1, full.saturating_sub(1), full, full + 1, 1 + rng.below(2 * full + 2), forward] {
                let (got, entered) = ask(limit);
                assert_eq!(got, full.min(limit), "round {round}, limit {limit}: another answer");
                if limit <= forward {
                    assert_eq!(entered, 0, "round {round}, limit {limit}: the forward residual carried it");
                    left_alone += 1;
                }
            }
        }
    }
    assert!(searched > 0, "some full query searched the pool, or the test reads nothing");
    assert!(left_alone > 0, "some limit was carried by the forward residual");
}

#[test]
fn a_members_own_seed_is_outside_their_credit_and_inside_their_write_reach() {
    let (e, seeds) = founded(2);
    let (r, mut c) = (Reservations::new(), Committed::new());
    let n = 20;
    assert_eq!(capacity(&e, &r, &c, &seeds, &[0], n, u64::MAX), 0, "nobody seeds their own borrowing");
    assert_eq!(capacity_with_own_seed(&e, &r, &c, &seeds, &[0], n, u64::MAX), SEED);

    let mut res = Reservations::new();
    let held = reserve_with_own_seed(&e, &mut res, &mut c, &seeds, 0, n, 2_000).expect("its own seed carries it");
    assert_eq!(held.seed, vec![(0, 2_000)]);
    assert!(held.edges.is_empty(), "no stake arc is on the path");
    assert_eq!(c.get(&0).copied(), Some(2_000));
    assert_eq!(c.get(&1).copied(), None, "a second seed member's arc is untouched");
    assert_eq!(capacity_with_own_seed(&e, &res, &c, &seeds, &[0], n, u64::MAX), SEED - 2_000);
    assert_eq!(capacity_with_own_seed(&e, &res, &c, &seeds, &[1], n, u64::MAX), SEED);
}

/// **A cut that cannot carry the amount is refused without a build.**
/// Account 2 is backed by 1 (stake 200, of which 150 is held) and by 3
/// (free 50), so nothing above their sum of free stake can reach it,
/// however much seed stands behind them. Every reservation that must carry
/// all of the amount answers `None` and builds no network; a request the
/// in-stakes could carry, but the graph behind them cannot, still builds
/// (the bound refuses, it never promises); and a partial reading, which
/// asks for one unit, builds unless the account has nothing at all to draw
/// on.
///
/// Mutation that bites: remove the `no_room` refusal from
/// `reserve_inner`, `reserve_preferring` or `reserve_pooled_inner`; the
/// matching assertion reads one build.
#[test]
fn a_cut_that_cannot_carry_the_amount_is_refused_without_a_build() {
    let (s, a, d, c, orphan) = (0usize, 1, 2, 3, 5);
    let n = 8;
    let seeds = [(s, 5_000u64)];
    let edges: Edges = [((s, a), 300), ((a, d), 200), ((s, c), 1_000), ((c, d), 50), ((orphan, 4), 900)].into();
    let backers = backers_of(&edges);
    let graph = Graph::with_backers(&edges, &backers);
    let held: Reservations = [((s, a), 150), ((a, d), 150)].into();
    let held_seed: Committed = [(s, 150)].into();
    // What the in-stakes of `d` still carry: 50 + 50.
    let far = 1_000_000;

    let (got, built) = builds_in(|| {
        let (mut r, mut k) = (held.clone(), held_seed.clone());
        reserve(graph, &mut r, &mut k, &seeds, d, n, far)
    });
    assert_eq!((got, built), (None, 0), "reserve");
    let (got, built) = builds_in(|| {
        let (mut r, mut k) = (held.clone(), held_seed.clone());
        reserve_with_own_seed(graph, &mut r, &mut k, &seeds, d, n, 101)
    });
    assert_eq!((got, built), (None, 0), "reserve_with_own_seed one above the free stake");
    let (got, built) = builds_in(|| {
        let (mut r, mut k) = (held.clone(), held_seed.clone());
        reserve_preferring(graph, &mut r, &mut k, &seeds, &[(s, 10)], d, n, far, far)
    });
    assert_eq!((got, built), (None, 0), "reserve_preferring");
    let (got, built) = builds_in(|| {
        let (mut r, mut k) = (held.clone(), held_seed.clone());
        let (mut pa, mut ps) = (Reservations::new(), Committed::new());
        reserve_pooled(graph, &mut r, &mut k, PoolMut { arcs: &mut pa, seed: &mut ps }, &seeds, d, n, far, false)
    });
    assert_eq!((got, built), (None, 0), "reserve_pooled");

    // The bound is the free stake, not a promise: 100 fits it and the
    // graph carries it.
    let (got, built) = builds_in(|| {
        let (mut r, mut k) = (held.clone(), held_seed.clone());
        reserve(graph, &mut r, &mut k, &seeds, d, n, 100)
    });
    assert_eq!((got.map(|h| h.amount()), built), (Some(100), 1), "within the bound builds and carries");

    // An account whose backer nobody backs: the in-stake is there, the
    // flow is not. The bound lets it through to the build, which refuses.
    let (got, built) = builds_in(|| {
        let (mut r, mut k) = (held.clone(), held_seed.clone());
        reserve(graph, &mut r, &mut k, &seeds, 4, n, 500)
    });
    assert_eq!((got, built), (None, 1), "a stake with nothing behind it is the build's refusal");

    // Partial: asks one unit. An account with no stake into it at all
    // cannot draw one; one with a free stake builds.
    let (got, built) = builds_in(|| {
        let (mut r, mut k) = (held.clone(), held_seed.clone());
        reserve_up_to(graph, &mut r, &mut k, &seeds, 6, n, far)
    });
    assert_eq!((got, built), (None, 0), "reserve_up_to into an account nothing stakes");
    let (got, built) = builds_in(|| {
        let (mut r, mut k) = (held.clone(), held_seed.clone());
        reserve_up_to(graph, &mut r, &mut k, &seeds, d, n, far)
    });
    assert_eq!((got.map(|h| h.amount()), built), (Some(100), 1), "reserve_up_to takes what the cut carries");

    // The same graph without its index is built whole, as ever.
    let (got, built) = builds_in(|| {
        let (mut r, mut k) = (held.clone(), held_seed.clone());
        reserve(Graph::whole(&edges), &mut r, &mut k, &seeds, d, n, far)
    });
    assert_eq!((got, built), (None, 1), "no index, no bound: the build answers");
}

/// The pool's flow OUT of a target is capacity INTO it once the pool may
/// move (the reverse arc), so the bound counts it. `t` has no free stake
/// into it at all, only pooled flow on `t -> w` that a reroute hands back
/// (`s -> v -> w`, then `w -> t` cancelling it), and a bound on the stake
/// alone would refuse what the build carries. The forward reading, which
/// moves nothing, is refused on the stake without a build.
///
/// Mutation that bites: leave the pooled term out of `inflow_bound`; the
/// reroute is refused without a build.
#[test]
fn a_reroute_through_the_pool_is_not_refused_by_the_stake_bound() {
    let (s, t, w, x, v) = (0usize, 1, 2, 3, 4);
    let n = 5;
    let seeds = [(s, 100u64)];
    let edges: Edges = [((s, t), 10), ((t, w), 10), ((w, x), 10), ((s, v), 10), ((v, w), 10)].into();
    let backers = backers_of(&edges);
    let graph = Graph::with_backers(&edges, &backers);
    let held = Flow { arcs: [((s, t), 10), ((t, w), 10), ((w, x), 10)].into(), seed: [(s, 10)].into() };
    let pool = held.clone();

    let (mut h, mut p) = (held.clone(), pool.clone());
    let (got, built) =
        builds_in(|| reserve_pooled(graph, &mut h.arcs, &mut h.seed, p.as_pool(), &seeds, t, n, 10, false));
    assert_eq!(built, 1, "the pooled flow out of t is a way in");
    let (mut hw, mut pw) = (held.clone(), pool.clone());
    let whole = reserve_pooled(Graph::whole(&edges), &mut hw.arcs, &mut hw.seed, pw.as_pool(), &seeds, t, n, 10, false);
    assert!(whole.is_some(), "the build carries it");
    assert_eq!((got, h, p), (whole, hw, pw), "and the index changes nothing");

    let (mut r, mut k) = (held.arcs.clone(), held.seed.clone());
    let (got, built) = builds_in(|| reserve(graph, &mut r, &mut k, &seeds, t, n, 10));
    assert_eq!((got, built), (None, 0), "the forward reading moves nothing: refused on the stake");
}

/// **A refusal without a build is the refusal the build gives**, over
/// random graphs with holds and a pool standing, every reservation, whole
/// requests and partial ones, preferring and not, a target's own seed in
/// and out, amounts from a unit to far above any cut: the indexed graph
/// (which may refuse early) and the same edges built whole (which never
/// does) return the same answer, and leave the same maps. The early
/// refusal must also happen, or the test says nothing.
///
/// Mutations that bite: count free stake gross of the holds (a refusal
/// where the build carries), or drop the target's own seed term (the same
/// on the write reading).
#[test]
fn a_refusal_without_a_build_is_the_refusal_the_build_gives() {
    let mut rng = Rng(0xA24B_AED4_963E_E407);
    let (mut early, mut asked) = (0u64, 0u64);
    for round in 0..400 {
        let n = 8 + rng.below(40) as usize;
        let k = 1 + rng.below(4) as usize;
        let seeds: Vec<(usize, u64)> = (0..k).map(|i| (i, 1 + rng.below(3_000))).collect();
        let mut e = Edges::new();
        for _ in 0..rng.below(3 * n as u64) {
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
        for step in 0..10 {
            let debtor = rng.below(n as u64) as usize;
            let amount = match rng.below(3) {
                0 => 1 + rng.below(300),
                1 => 1 + rng.below(3_000),
                _ => 1_000_000 + rng.below(1_000_000),
            };
            let own = rng.below(3) == 0;
            let seed_member = seeds.iter().any(|&(u, _)| u == debtor);
            let prefer = [(rng.below(k as u64) as usize, 1 + rng.below(500))];
            let kind = rng.below(5);
            let note = format!("round {round} step {step} kind {kind} own {own} seed {seed_member}");
            macro_rules! both {
                ($call:ident, $($extra:expr),*) => {{
                    let w = $call(whole, &mut hw.arcs, &mut hw.seed, $($extra,)*);
                    let (r, built) = builds_in(|| $call(region, &mut hr.arcs, &mut hr.seed, $($extra,)*));
                    (w, r, built)
                }};
            }
            let (w, r, built) = match kind {
                0 if !seed_member || own => {
                    let (w, r, built) = both!(reserve_with_own_seed, &seeds, debtor, space, amount);
                    (w.map(|h| (h, None)), r.map(|h| (h, None)), built)
                }
                1 if !seed_member || own => {
                    let (w, r, built) = both!(reserve_up_to, &seeds, debtor, space, amount);
                    (w.map(|h| (h, None)), r.map(|h| (h, None)), built)
                }
                2 if !seed_member || own => {
                    let w = reserve_preferring(
                        whole,
                        &mut hw.arcs,
                        &mut hw.seed,
                        &seeds,
                        &prefer,
                        debtor,
                        space,
                        amount,
                        amount,
                    );
                    let (r, built) = builds_in(|| {
                        reserve_preferring(
                            region,
                            &mut hr.arcs,
                            &mut hr.seed,
                            &seeds,
                            &prefer,
                            debtor,
                            space,
                            amount,
                            amount,
                        )
                    });
                    (w.map(|h| (h, None)), r.map(|h| (h, None)), built)
                }
                3 => {
                    let w = reserve_pooled(
                        whole,
                        &mut hw.arcs,
                        &mut hw.seed,
                        pw.as_pool(),
                        &seeds,
                        debtor,
                        space,
                        amount,
                        own,
                    );
                    let (r, built) = builds_in(|| {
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
                        )
                    });
                    (w.map(|s| (Held::default(), Some(s))), r.map(|s| (Held::default(), Some(s))), built)
                }
                4 => {
                    let w = reserve_pooled_up_to(
                        whole,
                        &mut hw.arcs,
                        &mut hw.seed,
                        pw.as_pool(),
                        &seeds,
                        debtor,
                        space,
                        amount,
                        own,
                    );
                    let (r, built) = builds_in(|| {
                        reserve_pooled_up_to(
                            region,
                            &mut hr.arcs,
                            &mut hr.seed,
                            pr.as_pool(),
                            &seeds,
                            debtor,
                            space,
                            amount,
                            own,
                        )
                    });
                    (w.map(|s| (Held::default(), Some(s))), r.map(|s| (Held::default(), Some(s))), built)
                }
                _ => {
                    let (w, r, built) = both!(reserve, &seeds, debtor, space, amount);
                    (w.map(|h| (h, None)), r.map(|h| (h, None)), built)
                }
            };
            assert_eq!(w, r, "{note}: the early refusal answered another hold");
            assert_eq!((&hw, &pw), (&hr, &pr), "{note}: the maps parted");
            asked += 1;
            // A seed member's own debt is never rerouted: that refusal
            // builds nothing on any tree and says nothing here.
            let rerouted_away = kind >= 3 && seed_member && !own;
            if w.is_none() && built == 0 && !rerouted_away {
                early += 1;
            }
        }
    }
    assert!(early > 100, "only {early} of {asked} requests were refused early: the property says little");
}
