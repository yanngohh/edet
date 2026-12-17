//! Capacity readings: the maximum flow into an account, and the bounds that answer without
//! a build. [`capacity`], [`conferrable`] and [`capacity_of`] read the cut into an account
//! from the seed members over a residual that already has credit reserved out of it; the
//! bounds let a query refuse, or answer, before it builds a network.

use super::network::{Graph, Network};
use super::{Committed, Load, Reservations, SeedMembers};

/// **What the cut around `target` carries**, from its in-arcs alone and
/// without a build: the cut that separates `target` (and the sink) from
/// everything else.
///
/// A flow into `target` crosses that cut, so it is at most what the cut
/// carries: the free capacity of every stake into `target` from another
/// account, the free seed arc of `target` itself where `own_seed` counts it,
/// and, where the pool may move (`Load::reroute`), the pooled flow on every
/// stake OUT of `target`, since a reverse arc hands exactly that back as
/// capacity into it. The search only ever reads capacity on those arcs, so no
/// network built for `target` carries more.
///
/// Only a bound, never a promise: the graph behind the in-arcs may carry less.
/// `None` without the debtor-side index, which is what finds the stakes into
/// `target`. Accounts at or past `n` are not in the network and are not
/// counted, an index entry naming no stake adds nothing, and one named twice
/// is counted twice, which only loosens the bound. The sum stops as soon as it
/// reaches `enough`: a caller asking about one amount needs no more of it.
fn inflow_bound(
    graph: Graph<'_>,
    load: &Load<'_>,
    seeds: &SeedMembers,
    target: usize,
    n: usize,
    own_seed: bool,
    enough: u64,
) -> Option<u64> {
    let backers = graph.backers?;
    if target >= n {
        return Some(0);
    }
    let mut room = 0u64;
    if own_seed {
        for &(u, seed) in seeds {
            if u == target {
                room = room.saturating_add(seed.saturating_sub(load.seed_used(u)));
            }
        }
    }
    if room >= enough {
        return Some(room);
    }
    for &c in backers.get(&target).map(Vec::as_slice).unwrap_or(&[]) {
        if c == target || c >= n {
            continue;
        }
        if let Some(&w) = graph.edges.get(&(c, target)) {
            let held = load.held.get(&(c, target)).copied().unwrap_or(0);
            room = room.saturating_add(w.saturating_sub(held));
            if room >= enough {
                return Some(room);
            }
        }
    }
    if load.reroute {
        for (&(_, w), &p) in load.pool.range((target, 0)..=(target, usize::MAX)) {
            if w != target && w < n {
                room = room.saturating_add(p);
                if room >= enough {
                    return Some(room);
                }
            }
        }
    }
    Some(room)
}

/// Whether the cut around `target` PROVES a reservation of at least `need`
/// cannot succeed ([`inflow_bound`]): a request above what it carries is
/// refused by the build too, and the answer is the same `None` with nothing
/// written. A request at or below it is the build's to answer, and a graph
/// that keeps no index is built whole as ever.
pub(super) fn cut_cannot_carry(
    graph: Graph<'_>,
    load: &Load<'_>,
    seeds: &SeedMembers,
    target: usize,
    n: usize,
    own_seed: bool,
    need: u64,
) -> bool {
    inflow_bound(graph, load, seeds, target, n, own_seed, need).is_some_and(|room| room < need)
}

/// **A reading that returns only a figure asks no more than its target's cut
/// carries** ([`inflow_bound`]). The figure is the least of the limit and the
/// maximum flow, and the cut is at or above the maximum flow, so the least of
/// the limit and the cut answers the same figure; what it changes is the
/// question a ball is asked ([`ball_reading`]), which is otherwise a limit no
/// target could ever draw — a purchase past capacity asks its whole amount,
/// and no ball is tried for more than its seed members' free seed. Of one
/// target, where the graph keeps its index; any other limit is as asked.
///
/// **Never a reservation's**: what a reservation holds is the arcs its search
/// wrote, and those are the whole search's to choose.
#[allow(clippy::too_many_arguments)]
pub(super) fn value_limit(
    graph: Graph<'_>,
    load: &Load<'_>,
    seeds: &SeedMembers,
    targets: &[usize],
    n: usize,
    own_seed: bool,
    limit: u64,
) -> u64 {
    match targets {
        &[target] => inflow_bound(graph, load, seeds, target, n, own_seed, limit).map_or(limit, |cut| cut.min(limit)),
        _ => limit,
    }
}

/// Capacity of an account set: the maximum flow the seed members can push into
/// it, over what is left after outstanding credit.
///
/// The set form is the security statement. Because this is a cut, a coalition
/// gains nothing by splitting across identities — edges internal to the set
/// never cross its boundary, so wash trading between members of the set is
/// arithmetically worthless rather than merely detectable.
///
/// `limit` stops the search early; pass `u64::MAX` for the true maximum. A
/// transaction only ever needs to know whether room exists for one amount.
pub fn capacity<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &Reservations,
    committed: &Committed,
    seeds: &SeedMembers,
    targets: &[usize],
    n: usize,
    limit: u64,
) -> u64 {
    capacity_inner(edges, reserved, committed, seeds, targets, n, limit, false)
}

/// [`capacity`] with the target's own seed arc in the network.
///
/// The write layer's reading. Credit must keep the exclusion — a member may
/// not seed their own borrowing — but a member's own declaration is
/// already part of what they may SPEND, and a founding seed member with seed
/// and no in-stakes has to be able to bring the first members in.
pub fn capacity_with_own_seed<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &Reservations,
    committed: &Committed,
    seeds: &SeedMembers,
    targets: &[usize],
    n: usize,
    limit: u64,
) -> u64 {
    capacity_inner(edges, reserved, committed, seeds, targets, n, limit, true)
}

#[allow(clippy::too_many_arguments)]
fn capacity_inner<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &Reservations,
    committed: &Committed,
    seeds: &SeedMembers,
    targets: &[usize],
    n: usize,
    limit: u64,
    own_seed: bool,
) -> u64 {
    if targets.is_empty() || n == 0 {
        return 0;
    }
    let (graph, load) = (edges.into(), Load::fixed(reserved, committed));
    figure_of(graph, load, seeds, targets, n, own_seed, limit, |net, limit| net.flow(limit))
}

/// **A reading that returns only a figure**, by the cheapest network that
/// answers it: none where the target's cut carries nothing, the nearest ball
/// that settles it ([`ball_reading`]), else the build. `search` is the
/// reading's own search on whichever network answers.
#[allow(clippy::too_many_arguments)]
pub(super) fn figure_of(
    graph: Graph<'_>,
    load: Load<'_>,
    seeds: &SeedMembers,
    targets: &[usize],
    n: usize,
    own_seed: bool,
    limit: u64,
    search: impl Fn(&mut Network, u64) -> u64,
) -> u64 {
    let asked = limit;
    let limit = value_limit(graph, &load, seeds, targets, n, own_seed, limit);
    if limit == 0 && asked > 0 {
        return 0;
    }
    if let Some(figure) = ball_reading(graph, load, seeds, targets, n, own_seed, limit) {
        return figure;
    }
    search(&mut Network::build(graph, load, seeds, targets, n, own_seed), limit)
}

/// **The figure a ball around the one target settles**, for a reading that
/// returns only a figure, `None` where none does. A ball settles it two ways.
/// It carries `limit`: the figure is then `limit`, what the whole search
/// answers too, since a ball's forward residual is part of every residual the
/// whole search reads. Or its search runs out short of it with the sink's side
/// shut ([`Network::sink_side_closed`]): the ball's flow is then the maximum
/// flow of the whole network, and the figure. A cost and never a rule, so it
/// is asked only where the graph keeps its index, of one target, and below an
/// unbounded limit, which no ball proves.
#[allow(clippy::too_many_arguments)]
fn ball_reading(
    graph: Graph<'_>,
    load: Load<'_>,
    seeds: &SeedMembers,
    targets: &[usize],
    n: usize,
    own_seed: bool,
    limit: u64,
) -> Option<u64> {
    let &[target] = targets else { return None };
    if graph.backers.is_none() || limit == u64::MAX {
        return None;
    }
    let mut figure = 0;
    Network::ball(graph, load, seeds, target, n, own_seed, limit, |net, _, members| {
        figure = net.flow(limit);
        figure >= limit || net.sink_side_closed(members, graph, &load, n)
    })?;
    Some(figure)
}

/// What a member may confer on somebody else: their declared seed if they
/// are a seed member, otherwise their own capacity.
///
/// The two are different quantities and must not be conflated. Capacity is how
/// much the community will carry YOU; seed is how much you have promised to
/// carry others. Seed is not re-derived at read time — it is the
/// declaration a ceremony seated and stands until its declarer lowers it,
/// because a promise that silently shrank would not be one. Nor is it netted against what the
/// seed member has already committed: what they may confer is a limit, and
/// limits propagate freely. Only simultaneous use is bounded.
pub fn conferrable<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &Reservations,
    committed: &Committed,
    seeds: &SeedMembers,
    member: usize,
    n: usize,
) -> u64 {
    if let Some(&(_, seed)) = seeds.iter().find(|&&(u, _)| u == member) {
        return seed;
    }
    capacity(edges, reserved, committed, seeds, &[member], n, u64::MAX)
}

/// Capacity of one account.
pub fn capacity_of<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &Reservations,
    committed: &Committed,
    seeds: &SeedMembers,
    account: usize,
    n: usize,
) -> u64 {
    capacity(edges, reserved, committed, seeds, &[account], n, u64::MAX)
}
