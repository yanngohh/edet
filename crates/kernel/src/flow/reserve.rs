//! Reserving and releasing flow for one obligation: [`reserve`] draws an amount into a
//! debtor and returns the [`Held`] it took, and [`release`] gives exactly that back.

use super::held::Held;
use super::network::{Graph, Network};
use super::queries::cut_cannot_carry;
use super::{Committed, Load, Reservations, SeedMembers};

/// Reserve `amount` of flow against `debtor`, returning exactly the arcs the
/// augmentation consumed. Returns `None` and changes nothing if the residual
/// cannot carry it.
///
/// Reservation is what holds the bound across *independent* creditors. Without
/// it each creditor evaluates a pristine graph and lends against the same
/// edges, and the community's total exposure overshoots by the number of
/// creditors — not by a little.
///
/// Both halves of the path are charged. The seed arcs are not bookkeeping:
/// they are the arcs every debtor of one seed member shares, and leaving them
/// uncharged is the difference between a bound and a suggestion.
pub fn reserve<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &mut Reservations,
    committed: &mut Committed,
    seeds: &SeedMembers,
    debtor: usize,
    n: usize,
    amount: u64,
) -> Option<Held> {
    reserve_inner(edges, reserved, committed, seeds, debtor, n, amount, amount, false)
}

/// [`reserve`] of AS MUCH of `amount` as the residual carries: the partly
/// covered claim's reading, one search and no second. `None`, changing
/// nothing, only if it carries nothing at all; otherwise the `Held` says how
/// much was taken, which may be less than asked.
#[allow(clippy::too_many_arguments)]
pub fn reserve_up_to<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &mut Reservations,
    committed: &mut Committed,
    seeds: &SeedMembers,
    debtor: usize,
    n: usize,
    amount: u64,
) -> Option<Held> {
    reserve_inner(edges, reserved, committed, seeds, debtor, n, amount, 1, false)
}

/// [`reserve`] with the debtor's own seed arc in the network.
///
/// The write layer's reading, paired with [`capacity_with_own_seed`](crate::flow::capacity_with_own_seed). The
/// `Held` it returns may name the debtor's own seed arc; [`release`] needs no
/// change for it.
pub fn reserve_with_own_seed<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &mut Reservations,
    committed: &mut Committed,
    seeds: &SeedMembers,
    debtor: usize,
    n: usize,
    amount: u64,
) -> Option<Held> {
    reserve_inner(edges, reserved, committed, seeds, debtor, n, amount, amount, true)
}

#[allow(clippy::too_many_arguments)]
fn reserve_inner<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &mut Reservations,
    committed: &mut Committed,
    seeds: &SeedMembers,
    debtor: usize,
    n: usize,
    amount: u64,
    at_least: u64,
    own_seed: bool,
) -> Option<Held> {
    if amount == 0 {
        return Some(Held::default());
    }
    let graph = edges.into();
    let load = Load::fixed(reserved, committed);
    if cut_cannot_carry(graph, &load, seeds, debtor, n, own_seed, at_least.max(1)) {
        return None;
    }
    // The nearest ball that carries all of it (`Network::ball`), else
    // the search over everything that reaches the debtor.
    let mut before = (Vec::new(), Vec::new());
    let ball = Network::ball(graph, load, seeds, debtor, n, own_seed, amount, |net, radius, _| {
        before = net.caps();
        net.carried_within(amount, radius)
    });
    let (net, (before_edges, before_seed)) = match ball {
        Some(net) => (net, before),
        None => {
            let mut net = Network::build(graph, load, seeds, &[debtor], n, own_seed);
            let before = net.caps();
            if net.flow(amount) < at_least.max(1) {
                return None;
            }
            (net, before)
        }
    };
    let mut held = Held::default();
    for (i, &(key, arc)) in net.ledger_arc.iter().enumerate() {
        let used = before_edges[i].saturating_sub(net.cap[arc]);
        if used > 0 {
            *reserved.entry(key).or_insert(0) += used;
            held.edges.push((key, used));
        }
    }
    for (i, &(u, arc)) in net.seed_arc.iter().enumerate() {
        let used = before_seed[i].saturating_sub(net.cap[arc]);
        if used > 0 {
            *committed.entry(u).or_insert(0) += used;
            held.seed.push((u, used));
        }
    }
    Some(held)
}

/// [`reserve_up_to`] drawing the seed arcs `prefer` names first, each up to
/// the amount named for it, and any seed arc only for what they cannot carry:
/// ONE search over one network, the other seed arcs closed until the
/// preferred ones are exhausted and then opened, the second phase continuing
/// on the first one's residual. Opening an arc adds paths and removes none, so
/// the two phases together reach what one search over every seed arc reaches,
/// and a path from the source never runs back through a seed arc, so what the
/// first phase drew from a preferred arc stays drawn. Forward only, like every
/// fixed hold: nothing pooled moves.
///
/// `None`, changing nothing, if it carries less than `at_least` (at least one
/// unit). What a pin re-takes, on the residual its own withdrawal left
/// (`State::pin`).
#[allow(clippy::too_many_arguments)]
pub fn reserve_preferring<'a>(
    edges: impl Into<Graph<'a>>,
    reserved: &mut Reservations,
    committed: &mut Committed,
    seeds: &SeedMembers,
    prefer: &[(usize, u64)],
    debtor: usize,
    n: usize,
    amount: u64,
    at_least: u64,
) -> Option<Held> {
    if amount == 0 {
        return Some(Held::default());
    }
    let graph = edges.into();
    let load = Load::fixed(reserved, committed);
    if cut_cannot_carry(graph, &load, seeds, debtor, n, false, at_least.max(1)) {
        return None;
    }
    let mut net = Network::build(graph, load, seeds, &[debtor], n, false);
    let before_edges: Vec<u64> = net.ledger_arc.iter().map(|&(_, a)| net.cap[a]).collect();
    let before_seed: Vec<u64> = net.seed_arc.iter().map(|&(_, a)| net.cap[a]).collect();
    let first: Vec<u64> = net
        .seed_arc
        .iter()
        .zip(&before_seed)
        .map(|(&(u, _), &free)| {
            prefer
                .iter()
                .filter(|&&(p, _)| p == u)
                .map(|&(_, a)| a)
                .fold(0u64, u64::saturating_add)
                .min(free)
        })
        .collect();
    for (i, &(_, arc)) in net.seed_arc.iter().enumerate() {
        net.cap[arc] = first[i];
    }
    let mut got = net.flow(amount);
    // Opened whether or not the second phase runs: what each seed arc gave is
    // read below as what it had less what it has.
    for (i, &(_, arc)) in net.seed_arc.iter().enumerate() {
        net.cap[arc] += before_seed[i] - first[i];
    }
    if got < amount {
        got += net.flow(amount - got);
    }
    if got < at_least.max(1) {
        return None;
    }
    let mut held = Held::default();
    for (i, &(key, arc)) in net.ledger_arc.iter().enumerate() {
        let used = before_edges[i].saturating_sub(net.cap[arc]);
        if used > 0 {
            *reserved.entry(key).or_insert(0) += used;
            held.edges.push((key, used));
        }
    }
    for (i, &(u, arc)) in net.seed_arc.iter().enumerate() {
        let used = before_seed[i].saturating_sub(net.cap[arc]);
        if used > 0 {
            *committed.entry(u).or_insert(0) += used;
            held.seed.push((u, used));
        }
    }
    Some(held)
}

/// Give back exactly what [`reserve`] took.
///
/// Exact rather than proportional, and that is the whole point: the flow an
/// obligation held ran along specific arcs, and every other rule for choosing
/// which arcs to credit is wrong somewhere. Crediting only the arcs incident to
/// the debtor stranded the upstream half of every multi-hop path.
///
/// **Only the keys the hold names are visited**, and an entry it empties is
/// removed where it is, as [`withdraw`](crate::flow::withdraw) removes one: a `retain` over both maps
/// made every partial payment on a fixed hold — a seed member's own debt, a
/// defaulted piece, a seat given back — a pass over every live reservation on
/// the ledger: a hold of three released beside 100,000 other reservations
/// read 0.29 ms and beside a million 4.4 ms, against a ten-thousandth of a
/// millisecond either way visiting its own keys
/// (`a_fixed_release_costs_its_own_arcs_and_not_the_reservation_map`). The maps hold no zero entry (the audit compares
/// them to sums that drop one), so nothing else was ever retained away.
pub fn release(reserved: &mut Reservations, committed: &mut Committed, held: &Held) {
    for &(key, amount) in &held.edges {
        if let Some(r) = reserved.get_mut(&key) {
            *r = r.saturating_sub(amount);
            if *r == 0 {
                reserved.remove(&key);
            }
        }
    }
    for &(u, amount) in &held.seed {
        if let Some(c) = committed.get_mut(&u) {
            *c = c.saturating_sub(amount);
            if *c == 0 {
                committed.remove(&u);
            }
        }
    }
}
