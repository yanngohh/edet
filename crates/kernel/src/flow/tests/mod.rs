//! The flow module's tests: the helpers they share, and one file for each of its files.

use super::network::{Network, BUILDS};
use super::pooled::may_reroute;
use super::*;

mod built;
mod held;
mod index;
mod network;
mod pool;
mod pooled;
mod queries;
mod reserve;
mod stake;

const SEED: u64 = 2500;

/// `k` founding seed members, each declaring `SEED`. No stakes yet: a
/// community begins with people willing to stand behind it, not with a
/// graph.
fn founded(k: usize) -> (Edges, Vec<(usize, u64)>) {
    (Edges::new(), (0..k).map(|i| (i, SEED)).collect())
}

/// `creditor` backs `debtor` for everything they may confer.
fn back(e: &mut Edges, seeds: &SeedMembers, creditor: usize, debtor: usize, n: usize) {
    let c = conferrable(&*e, &Reservations::new(), &Committed::new(), seeds, creditor, n);
    stake(e, creditor, debtor, u64::MAX, c);
}

fn cap(e: &Edges, seeds: &SeedMembers, x: usize, n: usize) -> u64 {
    capacity_of(e, &Reservations::new(), &Committed::new(), seeds, x, n)
}

/// Capacity of a set on a pristine residual — the gross cut, which is what
/// invariant 1 compares outstanding credit against.
fn cut(e: &Edges, seeds: &SeedMembers, set: &[usize], n: usize) -> u64 {
    capacity(e, &Reservations::new(), &Committed::new(), seeds, set, n, u64::MAX)
}

/// A deterministic generator for the properties below.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn backers_of(e: &Edges) -> Backers {
    let mut b = Backers::new();
    for &(c, d) in e.keys() {
        b.entry(d).or_default().push(c);
    }
    b
}

/// Everything a search reads or writes in a network but its scratch: what
/// "byte for byte as built" compares. `aux` is scratch, cleared and
/// refilled by whatever takes it, and never read before it is written.
#[allow(clippy::type_complexity)]
fn image(
    net: &Network,
) -> (
    Vec<usize>,
    Vec<u64>,
    Vec<u32>,
    Vec<u32>,
    Vec<u32>,
    Vec<((usize, usize), usize)>,
    Vec<(usize, usize)>,
    Vec<(usize, u64)>,
    (usize, usize),
) {
    (
        net.to.clone(),
        net.cap.clone(),
        net.tail.clone(),
        net.head_start.clone(),
        net.head_arcs.clone(),
        net.ledger_arc.clone(),
        net.seed_arc.clone(),
        net.rev.clone(),
        (net.src, net.snk),
    )
}

/// Which query a [`Built`] stands for: [`capacity`], or [`capacity_in`]
/// with `own_seed`.
#[derive(Clone, Copy, Debug)]
enum Reading {
    Forward,
    Movable(bool),
}

impl Reading {
    fn build(self, g: Graph<'_>, held: &Flow, pool: &Flow, seeds: &SeedMembers, t: &[usize], n: usize) -> Built {
        match self {
            Reading::Forward => Built::capacity(g, &held.arcs, &held.seed, seeds, t, n, u64::MAX),
            Reading::Movable(own) => Built::capacity_in(g, held.view(), &pool.arcs, seeds, t, n, own, u64::MAX),
        }
    }
}

/// The fresh path, as `State::residual_after_pool_release` takes it:
/// withdraw on the live maps, build, search to the limit, restore. Returns
/// the value, what the search moved, and how many nodes the build built.
#[allow(clippy::too_many_arguments)]
fn fresh_reading(
    g: Graph<'_>,
    held: &mut Flow,
    pool: &mut Flow,
    seeds: &SeedMembers,
    t: &[usize],
    n: usize,
    how: Reading,
    debtor: usize,
    release: u64,
    limit: u64,
) -> (u64, Shift, usize) {
    let taken =
        if release > 0 { withdraw(g, &mut held.arcs, &mut held.seed, pool.as_pool(), debtor, release) } else { None };
    let (load, own) = match how {
        Reading::Forward => (Load::fixed(&held.arcs, &held.seed), false),
        Reading::Movable(own) => (
            Load { held: &held.arcs, held_seed: &held.seed, pool: &pool.arcs, reroute: may_reroute(seeds, t, own) },
            own,
        ),
    };
    let public = match how {
        Reading::Forward => capacity(g, &held.arcs, &held.seed, seeds, t, n, limit),
        Reading::Movable(own) => capacity_in(g, held.view(), &pool.arcs, seeds, t, n, limit, own),
    };
    let mut shift = Shift::default();
    let (got, nodes) = if t.is_empty() || n == 0 {
        (0, 0)
    } else {
        let mut net = Network::build(g, load, seeds, t, n, own);
        let be: Vec<u64> = net.ledger_arc.iter().map(|&(_, a)| net.cap[a]).collect();
        let bs: Vec<u64> = net.seed_arc.iter().map(|&(_, a)| net.cap[a]).collect();
        let got = net.flow_all(limit);
        for (i, &(key, arc)) in net.ledger_arc.iter().enumerate() {
            let moved = be[i] as i64 - net.cap[arc] as i64;
            if moved != 0 {
                shift.arcs.push((key, moved));
            }
        }
        for (i, &(u, arc)) in net.seed_arc.iter().enumerate() {
            let used = bs[i].saturating_sub(net.cap[arc]);
            if used > 0 {
                shift.seed.push((u, used));
            }
        }
        (got, net.head_start.len() - 1)
    };
    assert_eq!(got, public, "the fresh helper is the public query");
    if let Some(w) = &taken {
        restore(&mut held.arcs, &mut held.seed, pool.as_pool(), w);
    }
    (got, shift, nodes)
}

/// Networks built by `f` on this thread.
fn builds_in<T>(f: impl FnOnce() -> T) -> (T, u64) {
    let before = BUILDS.with(|b| b.get());
    let out = f();
    (out, BUILDS.with(|b| b.get()) - before)
}
