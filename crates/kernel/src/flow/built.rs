//! One build, many readings: [`Built`] holds a network built once for a search and answers
//! each reading of it, the capacity and every release, on a fresh residual of the same
//! arcs.

use super::network::{Graph, Network};
use super::pooled::{may_reroute, restore, withdraw, Shift, Withdrawn};
use super::queries::value_limit;
use super::{Committed, Edges, FlowRef, Load, PoolMut, Reservations, SeedMembers};

/// A residual network built ONCE for one query's targets and read many times,
/// each reading with a different part of one debtor's pooled draw released:
/// what `sale::covered_after_release` asks, up to thirty-eight times a purchase,
/// of a network that differs between its readings only on the arcs the
/// release frees. Every reading paid the build, and the build is the part the
/// readings share, so it is what is taken out of the loop.
///
/// **A reading answers what the fresh path answers** — the release withdrawn
/// on the live maps ([`withdraw`]), [`capacity_in`](crate::flow::capacity_in) (or [`capacity`](crate::flow::capacity)) built
/// over them and searched to the reading's limit, the release put back
/// ([`restore`]) — the same flow value by the same augmenting paths, arc for
/// arc. A release only LOWERS what is held and what the pool carries, and only
/// on the keys [`Withdrawn`] names. So the network built with nothing released
/// has every arc the released one has, and on the named keys the reading
/// writes what the fresh build computes from the maps as they stand after the
/// withdrawal: `stake − held` on a stake arc and `seed − committed` on a seed
/// arc, both saturating as the build saturates, and the pool's flow on the
/// arc's reverse. Every other arc is what the fresh build builds.
///
/// What it may hold BESIDES is accounts the region walk reached only through a
/// pooled arc the release emptied. Such an account has no stake into the
/// region and no pooled arc out of it any longer, so it reaches no target: a
/// dead end the search may enter and leave having pushed nothing — the
/// argument that lets a region answer for the whole build ([`Graph`]), and the
/// whole build is the largest region. A reverse arc whose pooled flow the
/// release took to zero carries zero, and a second phase opened over nothing
/// finds nothing the first did not.
///
/// The reading logs every write it makes to the network, the release's and
/// the search's (`Network::search` with `LOG`), and undoes them in reverse, so
/// the next reading starts from the network as built, byte for byte; the
/// release is back in the maps before the reading returns. A reading costs
/// the walk [`withdraw`] already was, the search, and the undo of what the
/// search wrote — never the build. Its vectors are the per-thread ones every
/// query reuses, and the logs keep their capacity from one reading to the
/// next.
///
/// Measured A/B, interleaved and the least of five kept, on a loaded box.
/// Twenty readings limited at one cover, on the pool probe's graph
/// (`twenty_readings_on_one_build_against_twenty_builds`, two sittings): 3.0
/// to 3.3 times faster than twenty builds at 20,000 accounts, 2.1 to 2.6 times
/// at 100,000, where a reading is then mostly Dinic's first breadth-first
/// pass. A whole purchase from a seller listing a millionth, against the tree
/// that built per reading (`edet-state`'s
/// `a_purchase_from_a_seller_listing_a_millionth`): 1.7 times at 20,000 and
/// 1.5 at 100,000, since a reading short of its limit runs the whole search,
/// both phases, and the build was the smaller part of it.
///
/// # What the caller holds to
///
/// - **The ledger does not change between the build and its last reading**,
///   except inside [`Built::residual_with_release`], which leaves it as it
///   found it. Every reading passes the graph the build read and the same live
///   maps — `reserved` and `committed` the TOTAL, `pool` the pool — mutably,
///   since the release is taken out of them and put back. Debug builds check
///   the maps' sizes.
/// - **The targets, seeds, `n` and `own_seed` are the build's**: a different
///   buyer, or a different seed reading, is a different build.
/// - Nothing is borrowed between readings, so the caller reads the ledger
///   freely between them (what the seller directs, its pooled part).
///
/// `State::cover_network` builds it once per purchase, with
/// [`Built::capacity`] when the buyer is a seed member and
/// [`Built::capacity_in`] (`own_seed` false) otherwise, over `[buyer]`, the
/// edges' graph, the total, the pool and `seed_available()`; each reading
/// (`State::residual_after_pool_release`) passes the seller as `debtor`, the
/// release and the limit.
pub struct Built {
    pub(super) net: Option<Network>,
    /// `(seed member, its seed, its seed arc)` for every seed arc built,
    /// ordered by member: what a released seed arc is recomputed from.
    seed_of: Vec<(usize, u64, usize)>,
    /// **The nearest ball that settled the hint** ([`ball_reading`]), forward
    /// only, its `seed_of` and its members: a reading it carries to its limit
    /// answers the limit, which is what the whole network answers too, and so
    /// does a reading it runs out short of with the sink's side shut on the
    /// maps as the release leaves them (`Network::sink_side_closed`); only a
    /// reading it settles neither way builds the whole network (`net`, then
    /// built on first need).
    pub(super) ball: Option<(Network, SeedArcs, Vec<usize>)>,
    /// What the whole network is built from when a reading needs it.
    spec: Spec,
    /// No target, or no id space: every reading is nothing.
    empty: bool,
    /// What the build read, sized: `(edges, held arcs, held seeds)`.
    #[cfg(debug_assertions)]
    shape: (usize, usize, usize),
}

/// `(seed member, its seed, its seed arc)` for every seed arc a network
/// built, ordered by member: what a released seed arc is recomputed from.
type SeedArcs = Vec<(usize, u64, usize)>;

/// What a [`Built`] network is built from: the seeds, the targets, `n`,
/// `own_seed` and whether the pool may move.
type Spec = (Vec<(usize, u64)>, Vec<usize>, usize, bool, bool);

/// [`SeedArcs`] of `net`.
fn seed_arcs_of(net: &Network, seeds: &SeedMembers) -> SeedArcs {
    // A seed arc is built for a seeds entry under a condition on its member
    // alone, in seeds order, so walking the two together pairs them.
    let mut seed_of = Vec::with_capacity(net.seed_arc.len());
    let mut built = net.seed_arc.iter().peekable();
    for &(u, seed) in seeds {
        if let Some(&&(v, arc)) = built.peek() {
            if v == u {
                seed_of.push((u, seed, arc));
                built.next();
            }
        }
    }
    debug_assert!(built.peek().is_none(), "every seed arc paired with its seed");
    seed_of.sort_unstable();
    seed_of
}

impl Built {
    /// [`capacity`](crate::flow::capacity)'s network — forward only, the targets' own seed arcs left
    /// out — built once. `hint` is the limit the readings will mostly ask: a
    /// ball around the one target that carries it stands in for the whole
    /// network until a reading it cannot carry ([`Built::residual_with_release`]);
    /// `u64::MAX` asks for none.
    #[allow(clippy::too_many_arguments)]
    pub fn capacity<'a>(
        edges: impl Into<Graph<'a>>,
        reserved: &Reservations,
        committed: &Committed,
        seeds: &SeedMembers,
        targets: &[usize],
        n: usize,
        hint: u64,
    ) -> Self {
        Self::new(edges.into(), Load::fixed(reserved, committed), seeds, targets, n, false, hint, true)
            .expect("with the whole tier it builds")
    }

    /// [`capacity_in`](crate::flow::capacity_in)'s network — the pool movable where the targets allow
    /// it ([`may_reroute`]) — built once, with a ball for `hint` as
    /// [`Built::capacity`] takes one.
    #[allow(clippy::too_many_arguments)]
    pub fn capacity_in<'a>(
        edges: impl Into<Graph<'a>>,
        held: FlowRef<'_>,
        pool: &Reservations,
        seeds: &SeedMembers,
        targets: &[usize],
        n: usize,
        own_seed: bool,
        hint: u64,
    ) -> Self {
        let load = Load { held: held.0, held_seed: held.1, pool, reroute: may_reroute(seeds, targets, own_seed) };
        Self::new(edges.into(), load, seeds, targets, n, own_seed, hint, true).expect("with the whole tier it builds")
    }

    /// [`Built::capacity_in`] where its ball settles the hint, or the
    /// target's cut carries nothing; `None` where it would build the whole
    /// network instead: what a caller with something cheaper than the whole
    /// network asks first (`State`'s cover index). A `Built` it returns is
    /// the one [`Built::capacity_in`] returns, reading for reading.
    #[allow(clippy::too_many_arguments)]
    pub fn capacity_in_by_ball<'a>(
        edges: impl Into<Graph<'a>>,
        held: FlowRef<'_>,
        pool: &Reservations,
        seeds: &SeedMembers,
        targets: &[usize],
        n: usize,
        own_seed: bool,
        hint: u64,
    ) -> Option<Self> {
        let load = Load { held: held.0, held_seed: held.1, pool, reroute: may_reroute(seeds, targets, own_seed) };
        Self::new(edges.into(), load, seeds, targets, n, own_seed, hint, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn new(
        graph: Graph<'_>,
        load: Load<'_>,
        seeds: &SeedMembers,
        targets: &[usize],
        n: usize,
        own_seed: bool,
        hint: u64,
        whole: bool,
    ) -> Option<Self> {
        #[cfg(debug_assertions)]
        let shape = (graph.edges.len(), load.held.len(), load.held_seed.len());
        let spec = (seeds.to_vec(), targets.to_vec(), n, own_seed, load.reroute);
        let empty = targets.is_empty() || n == 0;
        let lazy = |spec| Built {
            net: None,
            seed_of: Vec::new(),
            ball: None,
            spec,
            empty,
            #[cfg(debug_assertions)]
            shape,
        };
        if empty {
            return Some(lazy(spec));
        }
        // **A cut that carries nothing builds nothing**: every reading of it
        // is nothing until a release opens it (`Built::reading`), which reads
        // the cut again and builds the network then. The ball's walk asks
        // nothing of a zero hint, and the whole build was paid for a figure
        // the cut answers alone (a purchase by a buyer whose in-stakes are
        // spent: one whole build each, 99 to 162 ms at 100,000 accounts,
        // 446 ms at a million on a loaded box, read on the cover index's
        // prototype, whose harness the tree does not keep).
        if let &[target] = targets {
            if graph.backers.is_some()
                && hint < u64::MAX
                && target < n
                && value_limit(graph, &load, seeds, targets, n, own_seed, hint) == 0
            {
                return Some(lazy(spec));
            }
        }
        // The ball: searched to the hint, no more than the target's cut
        // carries (`value_limit`), with every write logged, and the log
        // undone, so it stands as built for the readings.
        let mut kept = Vec::new();
        let ball = match (targets, graph.backers.is_some() && hint < u64::MAX) {
            (&[target], true) => {
                let hint = value_limit(graph, &load, seeds, targets, n, own_seed, hint);
                Network::ball(graph, load, seeds, target, n, own_seed, hint, |net, _, members| {
                    net.aux.undo.clear();
                    let got = net.search::<true>(hint);
                    let settled = got >= hint || net.sink_side_closed(members, graph, &load, n);
                    net.undo_log();
                    if settled {
                        kept = members.to_vec();
                    }
                    settled
                })
            }
            _ => None,
        };
        if let Some(ball) = ball {
            let seed_of = seed_arcs_of(&ball, seeds);
            return Some(Built {
                net: None,
                seed_of: Vec::new(),
                ball: Some((ball, seed_of, kept)),
                spec,
                empty,
                #[cfg(debug_assertions)]
                shape,
            });
        }
        if !whole {
            return None;
        }
        let mut built = lazy(spec);
        built.build_whole(graph, load);
        Some(built)
    }

    /// The whole network, built from the maps as `load` holds them: at the
    /// build, or at the first reading the ball could not carry, before its
    /// release is taken out.
    fn build_whole(&mut self, graph: Graph<'_>, load: Load<'_>) {
        let (seeds, targets, n, own_seed, _) = &self.spec;
        let net = Network::build(graph, load, seeds, targets, *n, *own_seed);
        // Both builds push these in ascending order, which the lookups below
        // binary-search on.
        debug_assert!(net.ledger_arc.windows(2).all(|w| w[0].0 < w[1].0), "ledger arcs in key order");
        debug_assert!(net.rev.windows(2).all(|w| w[0].0 < w[1].0), "reverse arcs in arc order");
        self.seed_of = seed_arcs_of(&net, seeds);
        self.net = Some(net);
    }

    /// What the build's targets could draw once `debtor` has paid `release`
    /// of its pooled draw down, stopping at `limit`: exactly what
    /// `withdraw`, the build's query over the maps it leaves, and `restore`
    /// answer, without the build.
    ///
    /// A release the pool does not carry into `debtor` ([`withdraw`] says
    /// `None`) releases nothing, and neither does a zero one: the reading is
    /// then of the maps as they stand, as the fresh path reads them. The maps
    /// are as they were when this returns.
    #[allow(clippy::too_many_arguments)]
    pub fn residual_with_release<'a>(
        &mut self,
        edges: impl Into<Graph<'a>>,
        reserved: &mut Reservations,
        committed: &mut Committed,
        pool: PoolMut<'_>,
        debtor: usize,
        release: u64,
        limit: u64,
    ) -> u64 {
        self.reading(edges.into(), reserved, committed, pool, debtor, release, limit, None)
    }

    /// [`Built::residual_with_release`], and, when `seen` asks, what the
    /// search moved: the signed change on each stake arc and what it drew on
    /// each seed arc, keyed by ledger id as [`reserve_pooled`] reports it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn reading(
        &mut self,
        graph: Graph<'_>,
        reserved: &mut Reservations,
        committed: &mut Committed,
        pool: PoolMut<'_>,
        debtor: usize,
        release: u64,
        limit: u64,
        seen: Option<&mut Shift>,
    ) -> u64 {
        if self.empty || limit == 0 {
            return 0;
        }
        #[cfg(debug_assertions)]
        debug_assert_eq!(
            self.shape,
            (graph.edges.len(), reserved.len(), committed.len()),
            "the ledger changed between the build and a reading"
        );
        let PoolMut { arcs: pool_arcs, seed: pool_seed } = pool;
        // A reading that wants only its figure asks no more than the target's
        // cut carries once the release is out (`value_limit`), on the ball and
        // on the whole network alike. One that asks what the search moved
        // asks its own limit, as a fresh query asked it would.
        let figure_only = seen.is_none();
        let cut = |spec: &Spec, held: FlowRef<'_>, pool: &Reservations| {
            let (seeds, targets, n, own_seed, reroute) = spec;
            let load = Load { held: held.0, held_seed: held.1, pool, reroute: *reroute };
            value_limit(graph, &load, seeds, targets, *n, *own_seed, limit)
        };
        // **The ball first**, for a reading that wants only its figure:
        // carried to the limit, the figure is the limit, whatever the whole
        // network would add; run out short of it with the sink's side shut on
        // the maps as the release leaves them, the figure is what it carried.
        // Settled neither way, the whole network answers, built from the maps
        // as they stand before this reading's release.
        if figure_only {
            let taken = if release > 0 {
                withdraw(
                    graph,
                    reserved,
                    committed,
                    PoolMut { arcs: &mut *pool_arcs, seed: &mut *pool_seed },
                    debtor,
                    release,
                )
            } else {
                None
            };
            let limit = cut(&self.spec, (reserved, committed), pool_arcs);
            let mut answer = None;
            if limit == 0 {
                // The cut carries nothing once the release is out: so is the
                // figure, ball or network, and nothing is built.
                answer = Some(0);
            } else if let Some((ball, seed_of, members)) = self.ball.as_mut() {
                let (_, _, n, _, reroute) = self.spec;
                let load = Load { held: reserved, held_seed: committed, pool: pool_arcs, reroute };
                let shut = |net: &mut Network| net.sink_side_closed(members, graph, &load, n);
                let (got, closed) = read_on(
                    ball,
                    seed_of,
                    graph.edges,
                    (reserved, committed),
                    pool_arcs,
                    taken.as_ref(),
                    limit,
                    None,
                    Some(&shut),
                );
                if got >= limit || closed {
                    answer = Some(got.min(limit));
                }
            }
            if let Some(w) = &taken {
                restore(reserved, committed, PoolMut { arcs: &mut *pool_arcs, seed: &mut *pool_seed }, w);
            }
            if let Some(a) = answer {
                return a;
            }
        }
        if self.net.is_none() {
            let (_, _, _, _, reroute) = self.spec;
            let load = Load { held: reserved, held_seed: committed, pool: pool_arcs, reroute };
            self.build_whole(graph, load);
        }
        let taken = if release > 0 {
            withdraw(
                graph,
                reserved,
                committed,
                PoolMut { arcs: &mut *pool_arcs, seed: &mut *pool_seed },
                debtor,
                release,
            )
        } else {
            None
        };
        let limit = if figure_only { cut(&self.spec, (reserved, committed), pool_arcs) } else { limit };
        let Some(net) = self.net.as_mut() else { unreachable!("built above") };
        let (got, _) = read_on(
            net,
            &self.seed_of,
            graph.edges,
            (reserved, committed),
            pool_arcs,
            taken.as_ref(),
            limit,
            seen,
            None,
        );
        if let Some(w) = &taken {
            restore(reserved, committed, PoolMut { arcs: pool_arcs, seed: pool_seed }, w);
        }
        got
    }
}

impl Network {
    /// Undo every write [`Network::search`] logged, in reverse, so each arc
    /// ends at the value it had before the search.
    pub(super) fn undo_log(&mut self) {
        let mut undo = std::mem::take(&mut self.aux.undo);
        while let Some((arc, old)) = undo.pop() {
            self.cap[arc] = old;
        }
        self.aux.undo = undo;
    }
}

/// One search over `net` as built with `released` applied: `after` and
/// `pool_after` are the maps as the withdrawal left them, `seed_of` the
/// network's seed arcs. Every write is undone before it returns. Beside the
/// figure, what `shut` reads of the residual the search left, when it ran
/// out short of `limit` (`Network::sink_side_closed`); `false` otherwise.
#[allow(clippy::too_many_arguments)]
fn read_on(
    net: &mut Network,
    seed_of: &[(usize, u64, usize)],
    edges: &Edges,
    after: FlowRef<'_>,
    pool_after: &Reservations,
    released: Option<&Withdrawn>,
    limit: u64,
    seen: Option<&mut Shift>,
    shut: Option<&dyn Fn(&mut Network) -> bool>,
) -> (u64, bool) {
    {
        let mut undo = std::mem::take(&mut net.aux.undo);
        let mut rev_undo = std::mem::take(&mut net.aux.rev_undo);
        undo.clear();
        rev_undo.clear();
        if let Some(w) = released {
            // A key may be named twice (on a route and on a circulation the
            // walk cancelled); the second write writes the same value.
            for &(key, _) in w.held.edges.iter().chain(&w.cancelled) {
                let Ok(i) = net.ledger_arc.binary_search_by_key(&key, |&(k, _)| k) else {
                    continue; // outside the region, in this build and the fresh one
                };
                let arc = net.ledger_arc[i].1;
                let stake = edges.get(&key).copied().unwrap_or(0);
                undo.push((arc, net.cap[arc]));
                net.cap[arc] = stake.saturating_sub(after.0.get(&key).copied().unwrap_or(0));
                if let Ok(j) = net.rev.binary_search_by_key(&arc, |&(a, _)| a) {
                    rev_undo.push((j, net.rev[j].1));
                    net.rev[j].1 = pool_after.get(&key).copied().unwrap_or(0);
                }
            }
            for &(u, _) in &w.held.seed {
                let from = seed_of.partition_point(|&(v, ..)| v < u);
                for &(v, seed, arc) in &seed_of[from..] {
                    if v != u {
                        break;
                    }
                    undo.push((arc, net.cap[arc]));
                    net.cap[arc] = seed.saturating_sub(after.1.get(&u).copied().unwrap_or(0));
                }
            }
        }
        net.aux.undo = undo;
        let before = seen.as_ref().map(|_| {
            let edges: Vec<u64> = net.ledger_arc.iter().map(|&(_, a)| net.cap[a]).collect();
            let seed: Vec<u64> = net.seed_arc.iter().map(|&(_, a)| net.cap[a]).collect();
            (edges, seed)
        });
        let got = net.search_all::<true>(limit);
        // Read on the residual the search left, before any of it is undone.
        let closed = got < limit && shut.is_some_and(|shut| shut(net));
        if let (Some(shift), Some((be, bs))) = (seen, before) {
            *shift = Shift::default();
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
        }
        // In reverse, so each arc ends at the value it was built with: the
        // first write logged for it is the last undone.
        let mut undo = std::mem::take(&mut net.aux.undo);
        while let Some((arc, old)) = undo.pop() {
            net.cap[arc] = old;
        }
        while let Some((j, old)) = rev_undo.pop() {
            net.rev[j].1 = old;
        }
        net.aux.undo = undo;
        net.aux.rev_undo = rev_undo;
        (got, closed)
    }
}
