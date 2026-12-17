//! Kernel cross-pin: the Rust capacity model against an independent oracle.
//!
//! `sim/fixtures/kernel.json` is produced by `sim/edet_ref.py`, which computes
//! capacity with `scipy.sparse.csgraph.maximum_flow` — an implementation of
//! maximum flow written by people who had never heard of this project. So
//! agreement says the kernel computes the right MATHEMATICS, rather than that
//! two copies of one algorithm agree with each other.
//!
//! Agreement is demanded **bit-identical**. The whole capacity path is
//! integer, so two exact algorithms over the same integers have nothing to
//! disagree about, and a tolerance here would be hiding something rather than
//! accommodating anything.
//!
//! Regenerate with `python3 sim/gen_fixtures.py`.

use std::collections::BTreeMap;

use edet_kernel::flow::{
    capacity, capacity_with_own_seed, reserve, reserve_with_own_seed, Committed, Edges, Reservations,
};
use serde_json::Value;

fn load() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../sim/fixtures/kernel.json");
    let text = std::fs::read_to_string(path).expect("fixtures present — run python3 sim/gen_fixtures.py");
    serde_json::from_str(&text).expect("valid fixture json")
}

fn pairs(v: &Value) -> Vec<((usize, usize), u64)> {
    v.as_array()
        .expect("array")
        .iter()
        .map(|row| {
            let k = row[0].as_array().expect("key pair");
            ((k[0].as_u64().expect("c") as usize, k[1].as_u64().expect("d") as usize), row[1].as_u64().expect("v"))
        })
        .collect()
}

/// The two readings of the same scene: `own_seed` says whether the target's
/// own seed arc takes part, and both sides of the pin carry the flag.
#[allow(clippy::too_many_arguments)]
fn cut(
    case: &Value,
    edges: &Edges,
    reserved: &Reservations,
    committed: &Committed,
    seeds: &[(usize, u64)],
    targets: &[usize],
    n: usize,
    limit: u64,
) -> u64 {
    if case["own_seed"].as_bool().expect("own_seed") {
        capacity_with_own_seed(edges, reserved, committed, seeds, targets, n, limit)
    } else {
        capacity(edges, reserved, committed, seeds, targets, n, limit)
    }
}

fn singles(v: &Value) -> Vec<(usize, u64)> {
    v.as_array()
        .expect("array")
        .iter()
        .map(|row| (row[0].as_u64().expect("k") as usize, row[1].as_u64().expect("v")))
        .collect()
}

#[test]
fn the_kernel_agrees_with_an_independent_max_flow() {
    let fixtures = load();
    let cases = fixtures["cases"].as_array().expect("cases");
    assert!(!cases.is_empty(), "an empty fixture file would pass vacuously");

    for case in cases {
        let name = case["name"].as_str().expect("name");
        let why = case["why"].as_str().unwrap_or("");
        let n = case["n"].as_u64().expect("n") as usize;

        let edges: Edges = pairs(&case["edges"]).into_iter().collect();
        let reserved: Reservations = pairs(&case["reserved"]).into_iter().collect();
        let committed: Committed = singles(&case["committed"]).into_iter().collect::<BTreeMap<_, _>>();
        let seeds: Vec<(usize, u64)> = singles(&case["seed_members"]);
        let targets: Vec<usize> = case["targets"]
            .as_array()
            .expect("targets")
            .iter()
            .map(|t| t.as_u64().expect("t") as usize)
            .collect();
        let expected = case["capacity"].as_u64().expect("capacity");

        let got = cut(case, &edges, &reserved, &committed, &seeds, &targets, n, u64::MAX);
        assert_eq!(got, expected, "{name} ({why}): kernel {got} vs reference {expected}");

        // The early-exit path must answer the same question. It is an
        // optimisation, and an optimisation that changed the answer would be a
        // consensus fault rather than a slow path.
        for want in [1u64, expected / 2, expected, expected + 1] {
            let capped = cut(case, &edges, &reserved, &committed, &seeds, &targets, n, want);
            assert_eq!(capped, want.min(expected), "{name}: early exit at {want} disagrees with the full answer");
        }
    }
}

/// **What the answer depends on, and what it must not.**
///
/// The VALUE of a cut is unique — a maximum flow has one value however it is
/// found — so the seed members handed over in another order must give the
/// same capacity on every fixture. That half is checked first and it is the
/// weak one: only a broken max-flow fails it. The edge map cannot be permuted
/// at all, since `Edges` is a `BTreeMap` and iterates in key order whatever
/// order it was filled in.
///
/// What CAN differ is which arcs a reservation takes. The search walks the
/// network's arcs in the order they were created, and the seed members' order
/// is part of that, so two replicas hold the same `Held` only because
/// `State::seeds` hands the kernel its seed members in ascending id, off a
/// `BTreeMap`. So the hold is held to be a function of its inputs AS GIVEN —
/// the same inputs twice, the same arcs byte for byte, on every fixture that
/// has room — and one scene shows the order is load-bearing: two seed members
/// backing one debtor alike, and the hold lands on whichever is handed first.
#[test]
fn the_value_is_order_free_and_the_hold_follows_the_order_it_is_given() {
    for case in load()["cases"].as_array().expect("cases") {
        let name = case["name"].as_str().expect("name");
        let n = case["n"].as_u64().expect("n") as usize;
        let edges: Edges = pairs(&case["edges"]).into_iter().collect();
        let reserved: Reservations = pairs(&case["reserved"]).into_iter().collect();
        let committed: Committed = singles(&case["committed"]).into_iter().collect::<BTreeMap<_, _>>();
        let seeds: Vec<(usize, u64)> = singles(&case["seed_members"]);
        let targets: Vec<usize> = case["targets"]
            .as_array()
            .expect("targets")
            .iter()
            .map(|t| t.as_u64().expect("t") as usize)
            .collect();

        let a = cut(case, &edges, &reserved, &committed, &seeds, &targets, n, u64::MAX);
        let reversed: Vec<(usize, u64)> = seeds.iter().rev().copied().collect();
        let b = cut(case, &edges, &reserved, &committed, &reversed, &targets, n, u64::MAX);
        assert_eq!(a, b, "{name}: reordering the seed members changed the value");

        // The hold: everything the first target's own cut carries, taken
        // twice from the same inputs.
        let debtor = targets[0];
        let want = cut(case, &edges, &reserved, &committed, &seeds, &[debtor], n, u64::MAX);
        if want == 0 {
            continue;
        }
        let own = case["own_seed"].as_bool().expect("own_seed");
        let take = || {
            let (mut r, mut c) = (reserved.clone(), committed.clone());
            let held = if own {
                reserve_with_own_seed(&edges, &mut r, &mut c, &seeds, debtor, n, want)
            } else {
                reserve(&edges, &mut r, &mut c, &seeds, debtor, n, want)
            };
            (held.expect("the cut it just measured has room"), r, c)
        };
        let (first, second) = (take(), take());
        assert_eq!(first.0.amount(), want, "{name}: the hold is not the amount asked for");
        assert_eq!(first, second, "{name}: the same inputs took different arcs");
    }

    // The order is load-bearing: the same two seed members, handed over in
    // the two orders, and the same value held on different seed arcs.
    let edges: Edges = [((0, 2), 10_000), ((1, 2), 10_000)].into_iter().collect();
    let hold = |seeds: &[(usize, u64)]| {
        let (mut r, mut c) = (Reservations::new(), Committed::new());
        reserve(&edges, &mut r, &mut c, seeds, 2, 3, 5_000).expect("room");
        c
    };
    let forward = hold(&[(0, 10_000), (1, 10_000)]);
    let backward = hold(&[(1, 10_000), (0, 10_000)]);
    assert_eq!(forward.values().sum::<u64>(), backward.values().sum::<u64>());
    assert_ne!(forward, backward, "the seed members' order chose nothing — then this test's premise is stale");
}
