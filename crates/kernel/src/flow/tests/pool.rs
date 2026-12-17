//! Tests of the per-thread pool: a network keeps no more room than the threshold, and a
//! thread that searches no more gives back all it keeps.

use crate::flow::network::{Graph, Scratch, BALL, BALLS, REGION};
use crate::flow::pool::{pooled_arcs, release_thread_scratch, Pooled, POOL, POOL_KEEP_ARCS};
use crate::flow::queries::capacity;
use crate::flow::{Committed, Edges, Reservations};

use super::{backers_of, SEED};

/// **A pooled network keeps no more room than the threshold gives it.** A
/// network grown past `keep` arcs comes back from the pool at `keep` or
/// below, in every vector the pool holds, and the region scratch the same;
/// a network inside `keep` keeps all of its room, which is what the pool
/// is for.
///
/// Mutation that bites: push `spent` in `Pooled::retire` without `trim`,
/// or drop one vector from `trim`'s list; the grown network keeps its room.
#[test]
fn a_pooled_network_keeps_no_more_room_than_the_threshold() {
    let keep = 64;
    let grown = |arcs: usize| {
        let mut p = Pooled::default();
        p.to.resize(arcs, 0);
        p.cap.resize(arcs, 0);
        p.tail.resize(arcs, 0);
        p.head_start.resize(arcs, 0);
        p.head_arcs.resize(arcs, 0);
        p.ledger_arc.resize(arcs / 2, ((0, 0), 0));
        p.seed_arc.resize(arcs, (0, 0));
        p.rev.resize(arcs / 2, (0, 0));
        p.aux.mark.resize(arcs, false);
        p.aux.slot_of.resize(arcs, 0);
        p.aux.cursor.resize(arcs, 0);
        p.aux.level.resize(arcs, 0);
        p.aux.next_arc.resize(arcs, 0);
        p.aux.queue.extend(std::iter::repeat_n(0usize, arcs));
        p.aux.path.resize(arcs, 0);
        p.aux.undo.resize(arcs, (0, 0));
        p.aux.rev_undo.resize(arcs, (0, 0));
        p
    };
    let mut pool = Vec::new();
    grown(10_000).retire(&mut pool, keep);
    assert_eq!(pool.len(), 1, "a network above the threshold is still pooled");
    assert!(pool[0].room() <= keep, "but at the threshold: {} arcs of room", pool[0].room());

    let small = grown(keep / 2);
    let room = small.room();
    small.retire(&mut pool, keep);
    assert_eq!(pool[1].room().max(room), room, "a network inside the threshold keeps its room");
    assert!(pool[1].room() >= keep / 2, "all of it: {}", pool[1].room());
    grown(10_000).retire(&mut pool, keep);
    assert_eq!(pool.len(), 2, "two networks at most");

    let mut scratch = Scratch::default();
    scratch.begin(10_000);
    scratch.nodes.extend(0..10_000);
    scratch.trim(keep);
    assert!(scratch.room() <= keep, "the scratch is cut to the threshold: {} ids", scratch.room());
    let mark = scratch.begin(10_000);
    assert!(scratch.stamp.iter().all(|&s| s != mark), "and grows back unvisited");
}

/// **A region query over an id space past the threshold gives its scratch
/// back.** Two stakes in a ledger whose ids run past `POOL_KEEP_ARCS`: the
/// region is built over a handful of accounts, and the arrays the id space
/// sized come back to the threshold when it returns.
///
/// Mutation that bites: drop the `trim` after the region build; the stamp
/// and slot arrays keep the whole id space.
#[test]
fn a_region_query_gives_back_the_scratch_an_id_space_past_the_threshold_grew() {
    let n = POOL_KEEP_ARCS + 1_000;
    let seeds = vec![(0, SEED)];
    let e: Edges = [((0, 1), 100), ((1, 2), 100)].into();
    let b = backers_of(&e);
    assert_eq!(pooled_arcs(), 0, "a fresh thread holds nothing");
    let got = capacity(Graph::with_backers(&e, &b), &Reservations::new(), &Committed::new(), &seeds, &[2], n, u64::MAX);
    assert_eq!(got, 100, "the query answers");
    assert!(pooled_arcs() <= POOL_KEEP_ARCS, "the scratch holds {} ids of room", pooled_arcs());
}

/// **A ball gives back the scratch an id space past the threshold grew**,
/// as the region does: a query with a limit, answered by a ball around its
/// target in a ledger whose ids run past `POOL_KEEP_ARCS`, leaves the
/// thread no array with more room than the threshold. A member stakes the
/// seed member, so the walk goes on past the ball of two stakes, which
/// holds the seed and carries the amount.
///
/// Mutation that bites: drop the `trim` after the ball; the stamp, place
/// and slot arrays keep the whole id space.
#[test]
fn a_ball_gives_back_the_scratch_an_id_space_past_the_threshold_grew() {
    let n = POOL_KEEP_ARCS + 1_000;
    let seeds = vec![(0, SEED)];
    let e: Edges = [((0, 1), 100), ((1, 2), 100), ((3, 0), 100)].into();
    let b = backers_of(&e);
    assert_eq!(pooled_arcs(), 0, "a fresh thread holds nothing");
    let balls = BALLS.with(|c| c.get());
    let got = capacity(Graph::with_backers(&e, &b), &Reservations::new(), &Committed::new(), &seeds, &[2], n, 50);
    assert_eq!(got, 50, "the query answers");
    assert!(BALLS.with(|c| c.get()) > balls, "a ball answered it, with no network built");
    assert!(pooled_arcs() <= POOL_KEEP_ARCS, "the ball's scratch holds {} ids of room", pooled_arcs());
}

/// **A thread that will search no more gives back all it keeps**: after a
/// region query and a ball, each leaving its scratch and a pooled network
/// at the threshold's size or under, `release_thread_scratch` leaves the
/// thread nothing, and the next query still answers.
///
/// Mutation that bites: leave the pool, the region or the ball out of the
/// release.
#[test]
fn a_thread_that_will_search_no_more_gives_back_all_it_keeps() {
    let seeds = vec![(0, SEED)];
    let e: Edges = [((0, 1), 100), ((1, 2), 100)].into();
    let b = backers_of(&e);
    let ask =
        |limit| capacity(Graph::with_backers(&e, &b), &Reservations::new(), &Committed::new(), &seeds, &[2], 3, limit);
    assert_eq!(ask(u64::MAX), 100, "the whole search: a network and the region scratch");
    assert_eq!(ask(50), 50, "a ball: its scratch");
    assert!(
        POOL.with(|p| !p.borrow().is_empty())
            && REGION.with(|r| r.borrow().room() > 0)
            && BALL.with(|r| r.borrow().room() > 0),
        "each kept something"
    );
    release_thread_scratch();
    assert_eq!(pooled_arcs(), 0, "nothing kept");
    assert!(POOL.with(|p| p.borrow().is_empty()), "and no network pooled");
    assert_eq!(ask(u64::MAX), 100, "the next query allocates afresh and answers");
}
