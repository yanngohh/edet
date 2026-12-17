//! Tests of reserving and releasing: independent creditors cannot draw twice on one cut,
//! and a release gives back exactly what was held.

use crate::flow::held::Held;
use crate::flow::queries::capacity_of;
use crate::flow::reserve::release;
use crate::flow::stake::{committed_total, reserved_total};
use crate::flow::{reserve, stake, Committed, Edges, Reservations};

use super::{back, cap, cut, founded, SEED};

#[test]
fn reservation_stops_independent_creditors_double_drawing() {
    let (mut e, seeds) = founded(6);
    let (mut r, mut c) = (Reservations::new(), Committed::new());
    let (n, debtor) = (60, 10);
    back(&mut e, &seeds, 0, debtor, n);
    let bound = capacity_of(&e, &r, &c, &seeds, debtor, n);
    assert_eq!(bound, SEED);
    let mut lent = 0;
    for _ in 0..50 {
        if reserve(&e, &mut r, &mut c, &seeds, debtor, n, 100).is_some() {
            lent += 100;
        }
    }
    assert_eq!(lent, bound, "total lent equals the cut, not a multiple of it");
    assert_eq!(capacity_of(&e, &r, &c, &seeds, debtor, n), 0);
}

#[test]
fn releasing_gives_back_the_whole_path() {
    // A multi-hop path reserves the upstream edges too. Crediting only the
    // arcs incident to the debtor stranded them forever, so settling an
    // obligation destroyed capacity nothing was behind.
    let seeds = vec![(0usize, SEED)];
    let mut e = Edges::new();
    stake(&mut e, 0, 1, u64::MAX, SEED);
    stake(&mut e, 1, 2, u64::MAX, SEED);
    let n = 8;
    let (mut r, mut c) = (Reservations::new(), Committed::new());
    let held = reserve(&e, &mut r, &mut c, &seeds, 2, n, SEED).expect("the chain carries it");
    assert_eq!(r.len(), 2, "both hops are held");
    assert_eq!(held.amount(), SEED);
    release(&mut r, &mut c, &held);
    assert_eq!(reserved_total(&r), 0, "and both hops come back");
    assert_eq!(committed_total(&c), 0);
    assert_eq!(cap(&e, &seeds, 2, n), SEED);
}

#[test]
fn releasing_restores_exactly_what_was_held() {
    let (mut e, seeds) = founded(6);
    let (mut r, mut c) = (Reservations::new(), Committed::new());
    let (n, debtor) = (60, 10);
    back(&mut e, &seeds, 0, debtor, n);
    let held = reserve(&e, &mut r, &mut c, &seeds, debtor, n, 2000).expect("within the cut");
    assert_eq!(reserved_total(&r), 2000);
    assert_eq!(committed_total(&c), 2000);
    assert_eq!(capacity_of(&e, &r, &c, &seeds, debtor, n), 500);
    release(&mut r, &mut c, &held);
    assert_eq!(reserved_total(&r), 0);
    assert_eq!(capacity_of(&e, &r, &c, &seeds, debtor, n), SEED);
}

#[test]
fn reserving_more_than_the_cut_changes_nothing() {
    let (mut e, seeds) = founded(6);
    let (mut r, mut c) = (Reservations::new(), Committed::new());
    let (n, debtor) = (60, 10);
    back(&mut e, &seeds, 0, debtor, n);
    assert!(reserve(&e, &mut r, &mut c, &seeds, debtor, n, SEED + 1).is_none());
    assert_eq!(reserved_total(&r), 0, "a refused reservation must not half-apply");
    assert_eq!(committed_total(&c), 0);
}

/// **One hold can strand `k` times its own amount, until it is released.**
/// A hold is never rerouted for a later one, and the search takes the
/// shortest route, so a debtor whose shortest route crosses `k` arcs that
/// are each another debtor's only way in shuts all of them out, although
/// it had a longer route of its own. Y borrowing `a` first leaves the
/// region at `a`; the X's first reach the whole cut of `(k + 1) a`. The
/// ratio is `1 / (k + 1)`, so what the order decides has no constant
/// bound — only the cut above and the release below: repaying Y's hold
/// gives every stranded unit back.
///
/// Mutation that bites: give the reverse arc in `build_whole` the
/// reservation on its edge (a rerouting residual) — the X's then fit by
/// moving Y's hold onto its longer route.
#[test]
fn one_hold_can_strand_a_region_many_times_its_own_amount() {
    const K: usize = 4;
    const A: u64 = 10_000;
    let u = 0;
    let mut next = 1;
    let mut id = || {
        next += 1;
        next - 1
    };
    let mut e = Edges::new();
    // The crossings: U→P1→Q1→P2→Q2→…→Qk→Y, the shortest route into Y
    // (Y at level 2k + 2 from the source).
    let (p, q): (Vec<usize>, Vec<usize>) = (0..K).map(|_| (id(), id())).unzip();
    let (xs, y): (Vec<usize>, usize) = ((0..K).map(|_| id()).collect(), id());
    e.insert((u, p[0]), A);
    for i in 0..K {
        e.insert((p[i], q[i]), A);
        e.insert((q[i], xs[i]), A);
        if i + 1 < K {
            e.insert((q[i], p[i + 1]), A);
        }
    }
    e.insert((q[K - 1], y), A);
    // X_i's own entry to P_i, one level LONGER than the chain's, so it is
    // never Y's shortcut: U → 2i+1 private accounts → P_i (i from 0).
    let chain = |e: &mut Edges, from: usize, to: usize, len: usize, id: &mut dyn FnMut() -> usize| {
        let mut at = from;
        for _ in 0..len {
            let hop = id();
            e.insert((at, hop), A);
            at = hop;
        }
        e.insert((at, to), A);
    };
    for (i, &entry) in p.iter().enumerate() {
        chain(&mut e, u, entry, 2 * i + 1, &mut id);
    }
    // Y's own route, longer than the crossings.
    chain(&mut e, u, y, 2 * K + 1, &mut id);
    let n = next;
    let seeds = [(u, (K as u64 + 1) * A)];
    let region: Vec<usize> = xs.iter().copied().chain([y]).collect();
    assert_eq!(cut(&e, &seeds, &region, n), (K as u64 + 1) * A, "the gross cut into the region");

    let drawn = |order: &[usize]| {
        let (mut r, mut c) = (Reservations::new(), Committed::new());
        let holds: Vec<(usize, Option<Held>)> = order
            .iter()
            .map(|&d| (d, reserve(&e, &mut r, &mut c, &seeds, d, n, A)))
            .collect();
        (holds, r, c)
    };
    let total = |holds: &[(usize, Option<Held>)]| holds.iter().filter(|(_, h)| h.is_some()).count() as u64 * A;

    let (x_first, ..) = drawn(&region);
    assert_eq!(total(&x_first), (K as u64 + 1) * A, "X's first: the region reaches its cut");

    let mut y_order = vec![y];
    y_order.extend(&xs);
    let (y_first, mut r, mut c) = drawn(&y_order);
    assert_eq!(total(&y_first), A, "Y first: its hold crosses every X's only arc");
    assert!(y_first[1..].iter().all(|(_, h)| h.is_none()), "every X refused");

    // Stranded, not lost: releasing Y's hold gives the crossings back.
    release(&mut r, &mut c, y_first[0].1.as_ref().unwrap());
    for &x in &xs {
        assert!(reserve(&e, &mut r, &mut c, &seeds, x, n, A).is_some(), "X {x} fits once Y has repaid");
    }
    assert!(reserve(&e, &mut r, &mut c, &seeds, y, n, A).is_some(), "and Y along its own route");
}
