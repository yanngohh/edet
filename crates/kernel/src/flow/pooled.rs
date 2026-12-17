//! The pool: live covered credit held as one flow that a request may rearrange.
//! [`reserve_pooled`] and [`capacity_in`] read and write the pool along reverse arcs;
//! [`withdraw`] takes a debtor's routes out of it and [`restore`] puts them back.

use std::collections::{BTreeMap, BTreeSet};

use super::held::Held;
use super::network::{Graph, Network};
use super::queries::{cut_cannot_carry, figure_of};
use super::{Backers, Committed, Flow, FlowRef, Load, PoolMut, Reservations, SeedMembers};

/// Whether a query into `targets` may move the pool.
///
/// Not into a seed member on the credit reading. A reversal hands the
/// searching unit the IDENTITY of the flow it cancels: a path that arrives at
/// a seed member by cancelling flow on one of its own out-arcs delivers what
/// that arc carried, and what it carried may have left that member's own seed
/// arc — which the credit reading excludes, and which no single-commodity
/// search can tell apart from anybody else's flow. A seed member's own debt
/// is therefore a fixed hold, searched forward only, as every hold was before
/// the pool. The write reading counts the target's own seed anyway, so it
/// loses nothing by moving.
pub(super) fn may_reroute(seeds: &SeedMembers, targets: &[usize], own_seed: bool) -> bool {
    own_seed || !targets.iter().any(|t| seeds.iter().any(|&(u, _)| u == *t))
}

/// How a pooled reservation moved the flow: the signed change on each stake
/// arc it touched (negative where it cancelled pooled flow) and what it added
/// to each seed arc — every key a journal has to mark, in both maps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shift {
    pub arcs: Vec<((usize, usize), i64)>,
    pub seed: Vec<(usize, u64)>,
}

/// Capacity over what is held, rerouting the pool where the target allows it
/// ([`may_reroute`]).
///
/// With the pool movable this is the residual of the textbook: the most `T`
/// could draw given every other debtor keeps exactly what it has drawn,
/// however the pooled part of it is arranged. It is at least the forward
/// reading, [`capacity`](crate::flow::capacity), which is this with nothing movable.
#[allow(clippy::too_many_arguments)]
pub fn capacity_in<'a>(
    edges: impl Into<Graph<'a>>,
    held: FlowRef<'_>,
    pool: &Reservations,
    seeds: &SeedMembers,
    targets: &[usize],
    n: usize,
    limit: u64,
    own_seed: bool,
) -> u64 {
    if targets.is_empty() || n == 0 {
        return 0;
    }
    let load = Load { held: held.0, held_seed: held.1, pool, reroute: may_reroute(seeds, targets, own_seed) };
    figure_of(edges.into(), load, seeds, targets, n, own_seed, limit, |net, limit| net.flow_all(limit))
}

/// Draw `amount` into `debtor` on the pool, rearranging the pool if that is
/// what fits, and add it to both the total and the pool. `None`, changing
/// nothing, if no arrangement carries it — or if `debtor` is a seed member on
/// the credit reading, whose debt is a fixed hold ([`reserve`](crate::flow::reserve)).
///
/// No debtor's draw changes: a reverse arc moves flow into a node from one
/// creditor to another and the sink arcs are never reversed, so what reaches
/// each other debtor is what reached it before. What changes is which arcs
/// carry it, and the pool records no more than that — no obligation names
/// its arcs, so a reroute rewrites the arcs of its own augmenting path and no
/// row of anybody else's. A reversal only ever cancels POOLED flow, so the
/// fixed part of the total is untouched.
#[allow(clippy::too_many_arguments)]
pub fn reserve_pooled<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &mut Reservations,
    committed: &mut Committed,
    pool: PoolMut<'_>,
    seeds: &SeedMembers,
    debtor: usize,
    n: usize,
    amount: u64,
    own_seed: bool,
) -> Option<Shift> {
    reserve_pooled_inner(edges, reserved, committed, pool, seeds, debtor, n, amount, amount, own_seed)
}

/// [`reserve_pooled`] of as much of `amount` as any arrangement of the pool
/// carries: `None` only if that is nothing. What was drawn is the sum of
/// `Shift::seed`, since every unit delivered crosses exactly one seed arc.
#[allow(clippy::too_many_arguments)]
pub fn reserve_pooled_up_to<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &mut Reservations,
    committed: &mut Committed,
    pool: PoolMut<'_>,
    seeds: &SeedMembers,
    debtor: usize,
    n: usize,
    amount: u64,
    own_seed: bool,
) -> Option<Shift> {
    reserve_pooled_inner(edges, reserved, committed, pool, seeds, debtor, n, amount, 1, own_seed)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn reserve_pooled_inner<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &mut Reservations,
    committed: &mut Committed,
    pool: PoolMut<'_>,
    seeds: &SeedMembers,
    debtor: usize,
    n: usize,
    amount: u64,
    at_least: u64,
    own_seed: bool,
) -> Option<Shift> {
    match reserve_pooled_tiered(
        edges,
        reserved,
        committed,
        pool,
        seeds,
        debtor,
        n,
        amount,
        at_least,
        own_seed,
        Tiers::Both,
    ) {
        Ok(shift) => shift,
        Err(NoBall) => unreachable!("with both tiers the whole search answers"),
    }
}

/// Which of today's two tiers a pooled reservation may use: the nearest ball
/// that carries all of it, the whole search, or both in that order. Every
/// tier that answers answers alike (`Network::ball`), so the choice is one of
/// cost; what it lets a caller do is put something cheaper than the whole
/// search between the two (`State`'s cover index).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tiers {
    Both,
    /// The ball alone: `Err(NoBall)` where none carries it.
    Ball,
    /// The whole search alone, the balls not tried.
    Whole,
}

/// A reservation the ball tier alone could not answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoBall;

/// [`reserve_pooled_up_to`] (`at_least` 1) or [`reserve_pooled`] (`at_least`
/// the amount), restricted to `tiers`.
#[allow(clippy::too_many_arguments)]
pub fn reserve_pooled_tiered<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &mut Reservations,
    committed: &mut Committed,
    pool: PoolMut<'_>,
    seeds: &SeedMembers,
    debtor: usize,
    n: usize,
    amount: u64,
    at_least: u64,
    own_seed: bool,
    tiers: Tiers,
) -> Result<Option<Shift>, NoBall> {
    let PoolMut { arcs: pool_arcs, seed: pool_seed } = pool;
    if amount == 0 {
        return Ok(Some(Shift::default()));
    }
    if !may_reroute(seeds, &[debtor], own_seed) {
        return Ok(None);
    }
    let load = Load { held: reserved, held_seed: committed, pool: pool_arcs, reroute: true };
    let graph = edges.into();
    if cut_cannot_carry(graph, &load, seeds, debtor, n, own_seed, at_least.max(1)) {
        return Ok(None);
    }
    // The nearest ball that carries all of it on the forward residual
    // (`Network::ball`), moving nobody; else the search over everything
    // that reaches the debtor, the pool's reverse arcs opened if the forward
    // residual falls short.
    let mut before = (Vec::new(), Vec::new());
    let ball = if tiers == Tiers::Whole {
        None
    } else {
        Network::ball(graph, load, seeds, debtor, n, own_seed, amount, |net, radius, _| {
            before = net.caps();
            net.carried_within(amount, radius)
        })
    };
    let (net, (before_edges, before_seed)) = match ball {
        Some(net) => (net, before),
        None if tiers == Tiers::Ball => return Err(NoBall),
        None => {
            let mut net = Network::build(graph, load, seeds, &[debtor], n, own_seed);
            let before = net.caps();
            if net.flow_all(amount) < at_least.max(1) {
                return Ok(None);
            }
            (net, before)
        }
    };
    let mut arcs: Vec<((usize, usize), i64)> = Vec::new();
    for (i, &(key, arc)) in net.ledger_arc.iter().enumerate() {
        let moved = before_edges[i] as i128 - net.cap[arc] as i128;
        if moved != 0 {
            let Ok(moved) = i64::try_from(moved) else { return Ok(None) };
            arcs.push((key, moved));
        }
    }
    let mut used_seed: Vec<(usize, u64)> = Vec::new();
    for (i, &(u, arc)) in net.seed_arc.iter().enumerate() {
        let used = before_seed[i].saturating_sub(net.cap[arc]);
        if used > 0 {
            used_seed.push((u, used));
        }
    }
    Ok(write_shift(reserved, committed, pool_arcs, pool_seed, arcs, used_seed))
}

/// **A reservation's writes, every new value computed and checked before the
/// first**: a change the maps cannot carry — a cancellation below zero, a sum
/// past a `u64` — refuses the reservation with both maps as they were, never
/// wraps into one of them. Forward capacity rises where a reverse arc was
/// used, so the change is signed; on a pool that is a flow it never cancels
/// more than the pool carried there. `arcs` ascending by key, `seeds` in seed
/// member order, as a search reads them off its network.
pub(super) fn write_shift(
    reserved: &mut Reservations,
    committed: &mut Committed,
    pool_arcs: &mut Reservations,
    pool_seed: &mut Committed,
    moves: Vec<((usize, usize), i64)>,
    draws: Vec<(usize, u64)>,
) -> Option<Shift> {
    let moved_to = |map: &Reservations, key: (usize, usize), moved: i128| -> Option<u64> {
        u64::try_from(map.get(&key).copied().unwrap_or(0) as i128 + moved).ok()
    };
    let mut arcs: Vec<((usize, usize), i64, u64, u64)> = Vec::new();
    for (key, moved) in moves {
        arcs.push((key, moved, moved_to(reserved, key, moved as i128)?, moved_to(pool_arcs, key, moved as i128)?));
    }
    let mut seeds: Vec<(usize, u64, u64, u64)> = Vec::new();
    for (u, used) in draws {
        let total = committed.get(&u).copied().unwrap_or(0).checked_add(used)?;
        let pooled = pool_seed.get(&u).copied().unwrap_or(0).checked_add(used)?;
        seeds.push((u, used, total, pooled));
    }
    let mut shift = Shift::default();
    let set = |map: &mut Reservations, key: (usize, usize), v: u64| {
        if v == 0 {
            map.remove(&key);
        } else {
            map.insert(key, v);
        }
    };
    for (key, moved, total, pooled) in arcs {
        set(reserved, key, total);
        set(pool_arcs, key, pooled);
        shift.arcs.push((key, moved));
    }
    for (u, used, total, pooled) in seeds {
        committed.insert(u, total);
        pool_seed.insert(u, pooled);
        shift.seed.push((u, used));
    }
    Some(shift)
}

/// What [`withdraw`] took out: the routes, and any circulation it cancelled.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Withdrawn {
    pub held: Held,
    pub cancelled: Vec<((usize, usize), u64)>,
}

/// Take `amount` of the pool's flow into `debtor` out of the pool AND the
/// total, as explicit routes: what a repayment releases and what a default
/// pins (the caller adds the routes back to the total as a fixed hold).
///
/// Any source-to-debtor route along arcs the pool carries can be taken:
/// subtracting a route keeps the rest a flow, with the debtor's draw lower by
/// what it carried and every other node's balance unchanged. So the walk goes
/// BACKWARD from the debtor, at each node ending on its pooled seed arc if it
/// has one and otherwise stepping to its lowest-numbered creditor still
/// carrying pooled flow into it; conservation says one always exists, since a
/// node passes on no more than it receives. A walk that comes back to a node
/// has found a circulation, which carries nothing to anybody and is
/// cancelled where it is found. Deterministic, a function of the pool.
///
/// A node's creditors are read off the graph's backers when it keeps them
/// (every pooled arc is a stake, so they cover it), and off the pool itself
/// otherwise — a pass over every pooled arc, which is what a caller without
/// an index pays. Either way the lowest qualifying creditor is taken, so the
/// answer does not depend on the order an index was filled in.
///
/// `None`, with both flows as they were, if the pool does not carry `amount`
/// into `debtor` — which is a pool that is not a flow, since what it delivers
/// there is the debtor's pooled draw.
///
/// What comes back is the routes taken and the arcs of every circulation
/// cancelled on the way, which a journal has to mark as written too.
pub fn withdraw<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &mut Reservations,
    committed: &mut Committed,
    pool: PoolMut<'_>,
    debtor: usize,
    amount: u64,
) -> Option<Withdrawn> {
    withdraw_preferring(edges, reserved, committed, pool, debtor, amount, &[])
}

/// [`withdraw`], taking routes from the seed members `prefer` names first, up
/// to the amount named for each, and the backward walk only for the rest.
///
/// A route from a preferred seed member is found FORWARD, from its pooled seed
/// arc along arcs the pool carries to the debtor, lowest-numbered arc first,
/// never through an account twice; each one found empties an arc, the seed
/// arc or the member's share, so the pass ends. Subtracting it leaves the rest
/// a flow, as any route does. A preferred member the pool no longer carries to
/// the debtor gives nothing, and the walk takes that part from any route.
/// Both walks spend ONE step budget, so the preference list, which is the
/// caller's, cannot buy unbounded work: a search that runs it out refuses the
/// withdrawal, `None` and both flows as they were.
/// What a pin takes, so a claim's routes come from the seed arcs its admitting
/// search drew wherever the pool still carries them there (`State::pin`).
pub fn withdraw_preferring<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &mut Reservations,
    committed: &mut Committed,
    pool: PoolMut<'_>,
    debtor: usize,
    amount: u64,
    prefer: &[(usize, u64)],
) -> Option<Withdrawn> {
    let pool = &mut { pool };
    if amount == 0 {
        return Some(Withdrawn::default());
    }
    let graph: Graph<'a> = edges.into();
    let built: Backers;
    let into: &Backers = match graph.backers {
        Some(b) => b,
        None => {
            let mut b = Backers::new();
            for &(c, d) in pool.arcs.keys() {
                b.entry(d).or_default().push(c);
            }
            built = b;
            &built
        }
    };
    let mut undo_arcs: Vec<((usize, usize), u64)> = Vec::new();
    let mut undo_seed: Vec<(usize, u64)> = Vec::new();
    let mut taken = Flow::default();
    let mut cancelled: Reservations = BTreeMap::new();
    let budget = (pool.arcs.len() + pool.seed.len() + 2).saturating_mul(pool.arcs.len() + 2);
    let mut steps = 0usize;
    let mut left = amount;
    // The preferred sources first, each up to its share, forward along what
    // the pool carries. A depth-first search per route, lowest arc first,
    // each of its steps counted against the budget the backward walk spends.
    let mut over = false;
    'prefer: for &(src, share) in prefer {
        let mut want = share.min(left);
        while want > 0 && src != debtor && pool.seed.get(&src).copied().unwrap_or(0) > 0 {
            let mut path: Vec<usize> = vec![src];
            let mut seen: BTreeSet<usize> = BTreeSet::from([src]);
            let mut next: Vec<usize> = vec![src];
            let mut found = false;
            while let Some(&v) = path.last() {
                steps += 1;
                if steps > budget {
                    over = true;
                    break 'prefer;
                }
                if v == debtor {
                    found = true;
                    break;
                }
                let from = *next.last().expect("one cursor per node on the path");
                let step = pool
                    .arcs
                    .range((v, from)..=(v, usize::MAX))
                    .find(|(&(_, w), &f)| f > 0 && !seen.contains(&w))
                    .map(|(&(_, w), _)| w);
                match step {
                    Some(w) => {
                        *next.last_mut().expect("the cursor of v") = w + 1;
                        seen.insert(w);
                        path.push(w);
                        next.push(0);
                    }
                    None => {
                        path.pop();
                        next.pop();
                    }
                }
            }
            if !found {
                break;
            }
            let mut take = want.min(pool.seed[&src]);
            for hop in path.windows(2) {
                take = take.min(pool.arcs[&(hop[0], hop[1])]);
            }
            for hop in path.windows(2) {
                let key = (hop[0], hop[1]);
                *pool.arcs.get_mut(&key).expect("walked") -= take;
                undo_arcs.push((key, take));
                *taken.arcs.entry(key).or_insert(0) += take;
            }
            *pool.seed.get_mut(&src).expect("read above") -= take;
            undo_seed.push((src, take));
            *taken.seed.entry(src).or_insert(0) += take;
            want -= take;
            left -= take;
        }
    }
    let failed = 'walk: loop {
        if over {
            break 'walk true;
        }
        if left == 0 {
            break 'walk false;
        }
        // Nodes from the debtor backward; `(path[k+1], path[k])` is an arc.
        let mut path: Vec<usize> = vec![debtor];
        let mut on: BTreeMap<usize, usize> = BTreeMap::from([(debtor, 0)]);
        loop {
            steps += 1;
            if steps > budget {
                break 'walk true;
            }
            let v = *path.last().expect("the path starts at the debtor");
            let arc_of = |k: usize| (path[k + 1], path[k]);
            if v != debtor && pool.seed.get(&v).copied().unwrap_or(0) > 0 {
                let mut take = left.min(pool.seed[&v]);
                for k in 0..path.len() - 1 {
                    take = take.min(pool.arcs[&arc_of(k)]);
                }
                for k in 0..path.len() - 1 {
                    let key = arc_of(k);
                    *pool.arcs.get_mut(&key).expect("walked") -= take;
                    undo_arcs.push((key, take));
                    *taken.arcs.entry(key).or_insert(0) += take;
                }
                *pool.seed.get_mut(&v).expect("read above") -= take;
                undo_seed.push((v, take));
                *taken.seed.entry(v).or_insert(0) += take;
                left -= take;
                break;
            }
            let from = into.get(&v).and_then(|cs| {
                cs.iter()
                    .copied()
                    .filter(|&c| pool.arcs.get(&(c, v)).copied().unwrap_or(0) > 0)
                    .min()
            });
            let Some(c) = from else {
                break 'walk true;
            };
            if let Some(&i) = on.get(&c) {
                // A circulation: c → v and back along the path to c. It
                // leaves the pool, and — once the walk succeeds — the total.
                let mut ring: Vec<(usize, usize)> = vec![(c, v)];
                for k in i..path.len() - 1 {
                    ring.push(arc_of(k));
                }
                let value = ring.iter().map(|k| pool.arcs[k]).min().unwrap_or(0);
                for key in ring {
                    *pool.arcs.get_mut(&key).expect("walked") -= value;
                    undo_arcs.push((key, value));
                    *cancelled.entry(key).or_insert(0) += value;
                }
                path.truncate(i + 1);
                on.retain(|_, &mut j| j <= i);
                continue;
            }
            on.insert(c, path.len());
            path.push(c);
        }
    };
    if failed {
        for (key, a) in undo_arcs {
            *pool.arcs.entry(key).or_insert(0) += a;
        }
        for (u, a) in undo_seed {
            *pool.seed.entry(u).or_insert(0) += a;
        }
        return None;
    }
    // What was taken, and every circulation cancelled on the way, leaves the
    // total as it left the pool.
    // Only the keys this walk emptied are dropped: a `retain` over either map
    // would make every repayment a pass over all live credit.
    for (&key, &a) in taken.arcs.iter().chain(&cancelled) {
        let r = reserved.get_mut(&key).expect("the pool is part of the total");
        *r -= a;
        if *r == 0 {
            reserved.remove(&key);
        }
        if pool.arcs.get(&key) == Some(&0) {
            pool.arcs.remove(&key);
        }
    }
    for (&u, &a) in &taken.seed {
        let c = committed.get_mut(&u).expect("the pool is part of the total");
        *c -= a;
        if *c == 0 {
            committed.remove(&u);
        }
        if pool.seed.get(&u) == Some(&0) {
            pool.seed.remove(&u);
        }
    }
    Some(Withdrawn {
        held: Held { edges: taken.arcs.into_iter().collect(), seed: taken.seed.into_iter().collect() },
        cancelled: cancelled.into_iter().collect(),
    })
}

/// Put back exactly what [`withdraw`] took — its routes and every circulation
/// it cancelled, into the pool and the total alike, keys it emptied included —
/// so a question asked on the live maps leaves them as it found them.
pub fn restore(reserved: &mut Reservations, committed: &mut Committed, pool: PoolMut<'_>, withdrawn: &Withdrawn) {
    for &(key, a) in withdrawn.held.edges.iter().chain(&withdrawn.cancelled) {
        *reserved.entry(key).or_insert(0) += a;
        *pool.arcs.entry(key).or_insert(0) += a;
    }
    for &(u, a) in &withdrawn.held.seed {
        *committed.entry(u).or_insert(0) += a;
        *pool.seed.entry(u).or_insert(0) += a;
    }
}
