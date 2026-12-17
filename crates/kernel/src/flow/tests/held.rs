//! Tests of the hold record: a reserved hold decomposes into routes and circulations and
//! back, and a hold that is no flow is refused.

use crate::flow::held::{decompose, from_parts, from_paths, Cycle, Held};
use crate::flow::{reserve, stake, Committed, Edges, Reservations};

use super::SEED;

#[test]
fn a_reserved_hold_decomposes_into_routes_and_back() {
    // A two-hop chain: the hold has to come apart into one route
    // 0 -> 1 -> 2 and go back together arc for arc.
    let seeds = vec![(0usize, SEED)];
    let mut e = Edges::new();
    stake(&mut e, 0, 1, u64::MAX, SEED);
    stake(&mut e, 1, 2, u64::MAX, SEED);
    let n = 8;
    let (mut r, mut c) = (Reservations::new(), Committed::new());
    let held = reserve(&e, &mut r, &mut c, &seeds, 2, n, SEED).expect("the chain carries it");

    let paths = decompose(&held, 2).expect("a reserved hold is a flow").paths;
    assert_eq!(paths.len(), 1, "one source, one route");
    assert_eq!(paths[0].source, 0);
    assert_eq!(paths[0].arcs, vec![(0, 1), (1, 2)], "source side first");
    assert_eq!(paths[0].value, SEED);
    assert_eq!(from_paths(&paths), held, "and the routes rebuild it exactly");
}

#[test]
fn two_seed_members_decompose_into_one_route_each() {
    let seeds = vec![(0usize, 100), (1usize, 100)];
    let mut e = Edges::new();
    stake(&mut e, 0, 5, u64::MAX, 100);
    stake(&mut e, 1, 5, u64::MAX, 100);
    let n = 8;
    let (mut r, mut c) = (Reservations::new(), Committed::new());
    let held = reserve(&e, &mut r, &mut c, &seeds, 5, n, 200).expect("both arcs carry it");

    let paths = decompose(&held, 5).expect("a reserved hold is a flow").paths;
    assert_eq!(paths.len(), 2);
    // Each route leaves ONE seed arc, which is what a proportional split
    // of the arcs cannot say: there, each piece holds a share of both.
    assert_eq!(paths.iter().map(|p| p.value).sum::<u64>(), 200);
    for pth in &paths {
        assert_eq!(pth.arcs.len(), 1);
        assert_eq!(pth.arcs[0].0, pth.source, "a route starts at its own seed member");
    }
    assert_eq!(from_paths(&paths), held);
}

/// The probe that fails without the check. A hold carrying flow on an arc
/// no source reaches is exactly what a proportional split produces once one
/// piece has been cured, and it is what `decompose` has to refuse.
#[test]
fn a_hold_that_is_not_a_flow_is_refused() {
    // Arc 7 -> 8 carries 50 with nothing arriving at 7.
    let orphan = Held { edges: vec![((7, 8), 50)], seed: vec![] };
    assert!(decompose(&orphan, 8).is_err(), "arc flow with no source behind it");

    // Seed that never reaches the debtor: 0 sources 50, the only arc
    // leaves 0 for 1, and the debtor is 9.
    let stranded = Held { edges: vec![((0, 1), 50)], seed: vec![(0, 50)] };
    assert!(decompose(&stranded, 9).is_err(), "the route strands at 1");

    // Conserved in total but not at the node: 0 sources 50 and 60 leaves 1.
    let broken = Held { edges: vec![((0, 1), 50), ((1, 2), 60)], seed: vec![(0, 50)] };
    assert!(decompose(&broken, 2).is_err(), "10 leaves 1 that never arrived");
}

/// **A hold with a circulation in it is a flow, and divides as one.** Two
/// flows into debtor 3 — one through 1 -> 2, one through 2 -> 1 — summed,
/// as a hold joining two claims sums them: conserved at every node,
/// so the audit passes it, and not a set of routes. Refused here, it sent
/// every division to the arc-by-arc split, and a partial netting of such a
/// hold failed the audit on a node the flow never touched unevenly: the
/// chain halted, in a swarm scene of honest members trading by purchase.
#[test]
fn a_hold_carrying_a_circulation_decomposes_into_routes_and_the_circulation() {
    let held = Held {
        edges: vec![((0, 1), 70), ((0, 2), 30), ((1, 2), 20), ((1, 3), 60), ((2, 1), 10), ((2, 3), 40)],
        seed: vec![(0, 100)],
    };
    let d = decompose(&held, 3).expect("a conserved hold with a circulation is a flow");
    assert_eq!(d.paths.iter().map(|p| p.value).sum::<u64>(), 100, "every unit of seed reaches the debtor");
    assert!(d
        .paths
        .iter()
        .all(|p| p.arcs.last().map(|a| a.1) == Some(3) && p.arcs[0].0 == 0));
    assert_eq!(d.cycles.len(), 1);
    assert_eq!(d.cycles[0].value, 10, "the 1 <-> 2 exchange");
    assert_eq!(from_parts(&d.paths, &d.cycles), held, "and the parts rebuild it exactly");

    // A pure circulation beside the routes, with no seed of its own.
    let ring = Held { edges: vec![((0, 3), 5), ((4, 5), 7), ((5, 4), 7)], seed: vec![(0, 5)] };
    let d = decompose(&ring, 3).expect("conserved");
    assert_eq!(d.cycles, vec![Cycle { arcs: vec![(4, 5), (5, 4)], value: 7 }]);
    assert_eq!(from_parts(&d.paths, &d.cycles), ring);
}

#[test]
fn decomposition_is_a_function_of_the_hold() {
    let seeds = vec![(0usize, 100), (1usize, 100)];
    let mut e = Edges::new();
    stake(&mut e, 0, 5, u64::MAX, 100);
    stake(&mut e, 1, 5, u64::MAX, 100);
    let n = 8;
    let (mut r, mut c) = (Reservations::new(), Committed::new());
    let held = reserve(&e, &mut r, &mut c, &seeds, 5, n, 200).expect("both arcs carry it");
    // Same input, same routes — the walk reads ordered maps, never history.
    assert_eq!(decompose(&held, 5).unwrap(), decompose(&held, 5).unwrap());
}
