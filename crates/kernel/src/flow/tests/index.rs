//! Tests of the cover index: its levels are the whole search's, a relabel is a fresh pass, the
//! budget stops a relabel that would read past it, the certificate catches a wrong level, and a
//! guided search answers what today's answers.

use std::collections::BTreeSet;

use crate::flow::index::{
    cover_figure_guided, read_budget, reserve_pooled_guided, CoverIndex, Guided, Maps, Moved, Overflow, UNREACHED,
};
use crate::flow::network::{Graph, Network};
use crate::flow::pooled::{reserve_pooled_up_to, withdraw};
use crate::flow::{capacity_in, release, reserve, stake, Edges, Flow, Load};

use super::{backers_of, Rng};

/// A random community: `k` seed members (ids `0..k`) and random stakes among
/// `n` accounts.
fn community(rng: &mut Rng, n: usize, k: usize) -> (Edges, Vec<(usize, u64)>) {
    let seeds: Vec<(usize, u64)> = (0..k).map(|i| (i, 1 + rng.below(3_000))).collect();
    let mut e = Edges::new();
    for _ in 0..rng.below(4 * n as u64) {
        let (c, d) = (rng.below(n as u64) as usize, rng.below(n as u64) as usize);
        if c != d {
            e.insert((c, d), 1 + rng.below(2_000));
        }
    }
    (e, seeds)
}

/// Every key whose value differs between two maps: what a journal reports.
fn moved_keys<K: Ord + Copy, V: PartialEq>(
    a: &edet_chunked::ChunkMap<K, V>,
    b: &edet_chunked::ChunkMap<K, V>,
    into: &mut BTreeSet<K>,
) {
    for (k, v) in a {
        if b.get(k) != Some(v) {
            into.insert(*k);
        }
    }
    for k in b.keys() {
        if !a.contains_key(k) {
            into.insert(*k);
        }
    }
}

/// **The index is the whole search's first breadth-first pass**, account for
/// account: on random communities with draws standing, every forward level is
/// the level `Network::levels` gives the account in the whole build, the
/// target an account nothing reaches so the pass labels everything; and every
/// pooled level is that of the same pass once the pool's reverse arcs are
/// opened, as `Network::search_all` opens them.
///
/// Mutation that bites: read a stake's residual without its reservation in
/// `Maps::fwd` (the draws saturate arcs, which the test counts).
/// The backers index built from the pairs sorted by debtor is the one
/// written debtor by debtor in the arcs' order: the same debtors, each with
/// the same creditors in the same order.
#[test]
fn the_backers_index_from_sorted_pairs_is_the_one_written_in_order() {
    let mut rng = Rng(0x5EED_1DE5_0000_00B0);
    for n in [1, 2, 40, 600, 3_000] {
        let (e, _) = community(&mut rng, n, 1);
        assert_eq!(crate::flow::backers_of(e.keys()), backers_of(&e), "{n} accounts");
    }
}

#[test]
fn the_index_is_the_whole_searchs_breadth_first_pass() {
    let mut rng = Rng(0x5EED_1DE5_0000_0001);
    let (mut reached, mut saturated) = (0usize, 0usize);
    for _ in 0..200 {
        let n = 6 + rng.below(40) as usize;
        let k = 1 + rng.below(4) as usize;
        let (e, seeds) = community(&mut rng, n, k);
        let b = backers_of(&e);
        let (mut held, mut pool) = (Flow::default(), Flow::default());
        for _ in 0..16 {
            let d = k + rng.below((n - k).max(1) as u64) as usize;
            if d < n {
                let _ = reserve_pooled_up_to(
                    Graph::with_backers(&e, &b),
                    &mut held.arcs,
                    &mut held.seed,
                    pool.as_pool(),
                    &seeds,
                    d,
                    n,
                    1 + rng.below(5_000),
                    false,
                );
            }
        }
        saturated += held.arcs.iter().filter(|&(key, &r)| e.get(key) == Some(&r)).count();
        let maps = Maps::new(Graph::with_backers(&e, &b), &held.arcs, &held.seed, &pool.arcs, &seeds).expect("indexed");
        let index = CoverIndex::build(&maps, n);
        // An isolated target past every account: the pass never stops early.
        let target = n;
        for reverse in [false, true] {
            let load = Load { held: &held.arcs, held_seed: &held.seed, pool: &pool.arcs, reroute: reverse };
            let mut net = Network::build(Graph::whole(&e), load, &seeds, &[target], n + 1, false);
            if reverse {
                for i in 0..net.rev.len() {
                    let (a, r) = net.rev[i];
                    net.cap[a ^ 1] += r;
                }
            }
            let (mut level, mut q) = (Vec::new(), std::collections::VecDeque::new());
            assert!(!net.levels(&mut level, &mut q), "the target is reached by nothing");
            let slot = std::mem::take(&mut net.aux.slot_of);
            for v in 0..n {
                let want = match slot.get(v) {
                    Some(&s) if s != u32::MAX && level[s as usize] != u32::MAX => level[s as usize],
                    _ => UNREACHED,
                };
                let (f, p) = index.levels(v);
                assert_eq!(if reverse { p } else { f }, want, "account {v} (pooled {reverse})");
                reached += (want != UNREACHED) as usize;
            }
        }
    }
    assert!(reached > 500, "the communities must reach accounts, reached {reached}");
    assert!(saturated > 200, "and saturate arcs, or a residual read without its holds passes: {saturated}");
}

/// **A relabel after any write is a fresh pass**: random communities taken
/// through random sequences of pooled reservations, fixed holds, releases,
/// repayments (`withdraw`), new and raised stakes and new seed room, the
/// index relabelled after each from the keys that moved and held to a fresh
/// build, both levels, every account. The relabels must move levels up and
/// down, or the property says nothing.
///
/// Mutations that bite: skip the support pass (no account is ever raised);
/// skip the decrease propagation's seeds from the touched arcs (a freed arc
/// never lowers anything); compare the seed arcs' room by value rather than
/// reading it again.
#[test]
fn a_relabel_after_any_write_is_a_fresh_pass() {
    let mut rng = Rng(0x5EED_1DE5_0000_0002);
    let (mut raised, mut lowered, mut steps) = (0usize, 0usize, 0usize);
    for _ in 0..150 {
        let n = 8 + rng.below(40) as usize;
        let k = 1 + rng.below(4) as usize;
        let (mut e, mut seeds) = community(&mut rng, n, k);
        let (mut held, mut pool) = (Flow::default(), Flow::default());
        let mut fixed: Vec<crate::flow::Held> = Vec::new();
        let b = backers_of(&e);
        let mut index = {
            let maps =
                Maps::new(Graph::with_backers(&e, &b), &held.arcs, &held.seed, &pool.arcs, &seeds).expect("indexed");
            CoverIndex::build(&maps, n)
        };
        for _ in 0..30 {
            let (e0, r0, p0) = (e.clone(), held.arcs.clone(), pool.arcs.clone());
            let b = backers_of(&e);
            let g = Graph::with_backers(&e, &b);
            match rng.below(7) {
                0 | 1 => {
                    let d = rng.below(n as u64) as usize;
                    let _ = reserve_pooled_up_to(
                        g,
                        &mut held.arcs,
                        &mut held.seed,
                        pool.as_pool(),
                        &seeds,
                        d,
                        n,
                        1 + rng.below(1_500),
                        false,
                    );
                }
                2 => {
                    let d = rng.below(k as u64) as usize;
                    if let Some(h) = reserve(g, &mut held.arcs, &mut held.seed, &seeds, d, n, 1 + rng.below(400)) {
                        fixed.push(h);
                    }
                }
                3 => {
                    if let Some(h) = fixed.pop() {
                        release(&mut held.arcs, &mut held.seed, &h);
                    }
                }
                4 => {
                    let d = rng.below(n as u64) as usize;
                    let _ = withdraw(g, &mut held.arcs, &mut held.seed, pool.as_pool(), d, 1 + rng.below(600));
                }
                5 => {
                    let (c, d) = (rng.below(n as u64) as usize, rng.below(n as u64) as usize);
                    stake(&mut e, c, d, 1 + rng.below(2_000), u64::MAX);
                }
                _ => {
                    let s = rng.below(k as u64) as usize;
                    seeds[s].1 = seeds[s].1.saturating_add(rng.below(500));
                }
            }
            let mut arcs = BTreeSet::new();
            moved_keys(&e0, &e, &mut arcs);
            moved_keys(&r0, &held.arcs, &mut arcs);
            moved_keys(&p0, &pool.arcs, &mut arcs);
            let b = backers_of(&e);
            let maps =
                Maps::new(Graph::with_backers(&e, &b), &held.arcs, &held.seed, &pool.arcs, &seeds).expect("indexed");
            let was = index.clone();
            let moved = index.apply(&maps, n, &arcs).expect("a small community stays inside the budget");
            assert_eq!(index.first_difference(&maps, n), None, "after a write, the index is a fresh pass");
            index.certify_whole(&maps, n).expect("an exact index passes its certificate");
            index.certify_at(&maps, n, &arcs, &moved).expect("and its delta certificate");
            for v in 0..n {
                let (a, b) = (was.levels(v).0, index.levels(v).0);
                raised += (b > a) as usize;
                lowered += (b < a) as usize;
            }
            steps += 1;
        }
    }
    assert!(raised > 200 && lowered > 200, "levels moved both ways: raised {raised}, lowered {lowered} over {steps}");
}

/// A satellite of `size` accounts, four stakes each among themselves, hung
/// off seed member 0 by one stake of `bridge`.
fn satellite(size: usize, bridge: u64) -> (Edges, Vec<(usize, u64)>) {
    let mut e = Edges::new();
    e.insert((0, 1), bridge);
    for c in 1..=size {
        for j in 1..=4usize {
            let d = 1 + (c * 7 + j * 131) % size;
            if d != c {
                e.insert((c, d), 10_000);
            }
        }
    }
    (e, vec![(0, 1_000_000)])
}

/// **A relabel that would read past its budget gives up**: the reservation
/// that saturates the bridge to a satellite of 3,000 accounts takes every one
/// of them out of reach, a relabel the budget's floor does not cover, and
/// `apply` refuses it rather than leaving it half done; the same write on a
/// satellite of 30 relabels whole.
///
/// Mutation that bites: never return `Overflow` from `relabel`.
#[test]
fn a_relabel_that_would_read_past_its_budget_gives_up() {
    for (size, bounded) in [(3_000usize, true), (30, false)] {
        let (e, seeds) = satellite(size, 1_000);
        let n = size + 1;
        let b = backers_of(&e);
        let (mut held, mut pool) = (Flow::default(), Flow::default());
        let maps = Maps::new(Graph::with_backers(&e, &b), &held.arcs, &held.seed, &pool.arcs, &seeds).expect("indexed");
        let mut index = CoverIndex::build(&maps, n);
        assert!(index.levels(size).0 != UNREACHED, "the satellite is reached across its bridge");
        assert!(read_budget(e.len(), n) < 4 * size || !bounded, "the budget is under the satellite's relabel");
        let shift = reserve_pooled_up_to(
            Graph::with_backers(&e, &b),
            &mut held.arcs,
            &mut held.seed,
            pool.as_pool(),
            &seeds,
            1,
            n,
            1_000,
            false,
        )
        .expect("the bridge carries");
        let arcs: BTreeSet<(usize, usize)> = shift.arcs.iter().map(|&(k, _)| k).collect();
        let maps = Maps::new(Graph::with_backers(&e, &b), &held.arcs, &held.seed, &pool.arcs, &seeds).expect("indexed");
        let got = index.apply(&maps, n, &arcs);
        if bounded {
            assert_eq!(got, Err(Overflow), "a relabel of the whole satellite is past the budget");
        } else {
            got.expect("a small satellite relabels");
            assert_eq!(index.first_difference(&maps, n), None);
            assert_eq!(index.levels(1).0, UNREACHED, "the saturated bridge leaves the satellite unreached");
        }
    }
}

/// **The certificate catches a wrong level**, whole and where the wrong
/// account is one a block names: a level one too low, one too high, a level
/// given to an account nothing reaches, and two unreached accounts that hold
/// each other's finite levels up (a cycle no route from the source supports),
/// each on an otherwise exact index; and an exact index passes.
///
/// Mutation that bites: let `expected` take the least in-neighbour's level
/// without the one added.
#[test]
fn the_certificate_catches_a_wrong_level() {
    let mut rng = Rng(0x5EED_1DE5_0000_0003);
    let mut caught = 0usize;
    for _ in 0..100 {
        let n = 10 + rng.below(30) as usize;
        let (mut e, seeds) = community(&mut rng, n, 2);
        // Two accounts past the community that stake each other and nothing
        // else reaches.
        e.insert((n, n + 1), 50);
        e.insert((n + 1, n), 50);
        let n = n + 2;
        let b = backers_of(&e);
        let (held, pool) = (Flow::default(), Flow::default());
        let maps = Maps::new(Graph::with_backers(&e, &b), &held.arcs, &held.seed, &pool.arcs, &seeds).expect("indexed");
        let index = CoverIndex::build(&maps, n);
        index.certify_whole(&maps, n).expect("an exact index passes");
        let reached: Vec<usize> = (0..n)
            .filter(|&v| index.levels(v).0 != UNREACHED && index.levels(v).0 > 1)
            .collect();
        let Some(&v) = reached.first() else { continue };
        let l = index.levels(v).0;
        let cases: Vec<(&str, Vec<(usize, u32)>)> = vec![
            ("one too low", vec![(v, l - 1)]),
            ("one too high", vec![(v, l + 1)]),
            ("unreached given a level", vec![(n - 2, 3)]),
            ("a cycle holding itself up", vec![(n - 2, 7), (n - 1, 8)]),
        ];
        for (what, writes) in cases {
            let mut bad = index.clone();
            for &(a, lv) in &writes {
                bad.corrupt_forward(a, lv);
            }
            assert!(bad.certify_whole(&maps, n).is_err(), "{what}: the whole certificate");
            let moved = Moved { accounts: writes.iter().map(|&(a, _)| a).collect(), seeds: BTreeSet::new() };
            assert!(bad.certify_at(&maps, n, &BTreeSet::new(), &moved).is_err(), "{what}: the delta certificate");
            caught += 1;
        }
    }
    assert!(caught > 200, "enough cases ran: {caught}");
}

/// **A guided search answers what today's answers**: on random communities
/// taken through random draws, each guided pooled reservation (to an amount
/// and up to one) and each guided cover reading (with a random release of a
/// random debtor's pooled draw) on the same maps as today's, compared by its
/// own debug cross-check and again here: the same `Shift`, the same maps, the
/// same figure. The rounds must include searches that open the pool's reverse
/// arcs and releases that change the figure.
#[test]
fn a_guided_search_answers_what_todays_answers() {
    let mut rng = Rng(0x5EED_1DE5_0000_0004);
    let (mut answered, mut second, mut released) = (0usize, 0usize, 0usize);
    for _ in 0..400 {
        let n = 8 + rng.below(40) as usize;
        let k = 1 + rng.below(4) as usize;
        let (e, seeds) = community(&mut rng, n, k);
        let b = backers_of(&e);
        let g = Graph::with_backers(&e, &b);
        let (mut held, mut pool) = (Flow::default(), Flow::default());
        for _ in 0..12 {
            let maps = Maps::new(g, &held.arcs, &held.seed, &pool.arcs, &seeds).expect("indexed");
            let index = CoverIndex::build(&maps, n);
            let d = rng.below(n as u64) as usize;
            let amount = 1 + rng.below(1_500);
            let at_least = if rng.below(2) == 0 { 1 } else { amount };
            // The reading first, with a release.
            let from = rng.below(n as u64) as usize;
            let release = rng.below(3) * rng.below(700);
            let (mut h2, mut p2) = (held.clone(), pool.clone());
            let want = {
                let taken = if release > 0 {
                    withdraw(g, &mut h2.arcs, &mut h2.seed, p2.as_pool(), from, release)
                } else {
                    None
                };
                released += taken.is_some() as usize;
                capacity_in(g, h2.view(), &p2.arcs, &seeds, &[d], n, amount, false)
            };
            match cover_figure_guided(
                &index,
                g,
                &mut held.arcs,
                &mut held.seed,
                pool.as_pool(),
                &seeds,
                d,
                n,
                from,
                release,
                amount,
            ) {
                Guided::Answered(f) => assert_eq!(f, want, "the reading's figure"),
                Guided::Declined => {
                    assert!(seeds.iter().any(|&(u, _)| u == d), "only a seed member's reading is declined")
                }
            }
            // Then the reservation, guided on the live maps and today's on a copy.
            let (mut h3, mut p3) = (held.clone(), pool.clone());
            let today = crate::flow::reserve_pooled_tiered(
                g,
                &mut h3.arcs,
                &mut h3.seed,
                p3.as_pool(),
                &seeds,
                d,
                n,
                amount,
                at_least,
                false,
                crate::flow::Tiers::Whole,
            )
            .expect("the whole tier answers");
            let pooled_before = !pool.arcs.is_empty();
            match reserve_pooled_guided(
                &index,
                g,
                &mut held.arcs,
                &mut held.seed,
                pool.as_pool(),
                &seeds,
                d,
                n,
                amount,
                at_least,
            ) {
                Guided::Answered(s) => {
                    assert_eq!(s, today, "the reservation's shift");
                    assert_eq!((&held, &pool), (&h3, &p3), "the reservation's maps");
                    answered += 1;
                    let drew: u64 = s.as_ref().map_or(0, |s| s.seed.iter().map(|&(_, a)| a).sum());
                    second +=
                        (pooled_before && drew > 0 && s.as_ref().is_some_and(|s| s.arcs.iter().any(|&(_, m)| m < 0)))
                            as usize;
                }
                Guided::Declined => panic!("a small community never passes the budget"),
            }
        }
    }
    assert!(
        answered > 4_000 && second > 25 && released > 150,
        "answered {answered}, through reverse arcs {second}, released {released}"
    );
}
