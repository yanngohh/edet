//! The exact record of what an obligation holds, and its division into routes: [`Held`]
//! names the stake edges and seed arcs one obligation took and how much on each.
//! [`decompose`] divides a hold into the seed-to-debtor routes and the circulations it
//! carries, and [`from_paths`] and [`from_parts`] put them back.

use std::collections::BTreeMap;

/// Exactly what one outstanding obligation holds: which stake edges, which
/// seed arcs, and how much on each.
///
/// Stored with the obligation, and handed back verbatim at settlement. The
/// alternative — releasing proportionally across arcs incident to the debtor —
/// is not the inverse of anything and was measurably wrong in both directions.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Held {
    /// `((creditor, debtor), amount)`, in [`Edges`](crate::flow::Edges) key order.
    pub edges: Vec<((usize, usize), u64)>,
    /// `(seed_member, amount)`, in seed member order.
    pub seed: Vec<(usize, u64)>,
}

impl Held {
    /// The obligation this covers. Every unit crosses exactly one seed arc,
    /// so the seed side is the total.
    pub fn amount(&self) -> u64 {
        self.seed.iter().map(|&(_, a)| a).sum()
    }
}

/// One source-to-debtor route of a [`Held`], and what it carries.
///
/// A `Held` is stored as arc totals because that is what `reserved` and
/// `committed` cache. It is a FLOW, though, and the difference shows the
/// moment anything divides one: an arc total can be split proportionally and
/// the pieces are no longer routes, while a path can be split at any value and
/// every piece still is one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Path {
    /// The seed member whose seed arc this route leaves.
    pub source: usize,
    /// Stake arcs in order, source side first.
    pub arcs: Vec<(usize, usize)>,
    /// Minor units carried, the same on every arc of the route.
    pub value: u64,
}

/// A circulation inside a [`Held`]: a closed walk of stake arcs carrying the
/// same value on each, reaching no debtor and leaving no seed arc.
///
/// A hold can contain one without being wrong. The union of two flows into one
/// debtor is a flow, and it can carry `a -> b` from one and `b -> a` from the
/// other. It is conserved at every node, so the audit passes
/// it; what it is NOT is a set of source-to-debtor routes, and a division that
/// knew only routes fell back to splitting arc by arc, which does not conserve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cycle {
    /// Stake arcs in order; the last arc ends where the first begins.
    pub arcs: Vec<(usize, usize)>,
    /// Minor units carried, the same on every arc.
    pub value: u64,
}

/// A [`Held`] taken apart: its routes, and the circulations beside them.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Decomposition {
    pub paths: Vec<Path>,
    pub cycles: Vec<Cycle>,
}

/// Decompose a [`Held`] into the routes and circulations it is made of, or say
/// it is not a flow.
///
/// **This is the conservation check, and it is the same operation as the
/// decomposition.** A conserved flow always decomposes: at any node that is
/// not the debtor, whatever arrived has to leave, so a forward walk can never
/// be stranded. One that is not conserved strands the walk, and that is the
/// `Err`. Nothing else has to compare inflow against outflow separately.
///
/// A walk that comes back to a node it has passed has found a circulation: it
/// is cut out at its smallest arc and the walk goes on from that node, and
/// whatever arc flow is left once every seed is placed must be circulations
/// too, or it is flow with no source behind it.
///
/// Deterministic: sources are taken in seed member order and each step takes
/// the lowest-numbered arc still carrying something, so the decomposition is a
/// function of the `Held` and never of how it was built. Every value is an
/// exact integer partition of what the arcs already carried, so the routes and
/// circulations sum back to the input arc for arc with no rounding anywhere.
pub fn decompose(held: &Held, debtor: usize) -> Result<Decomposition, String> {
    let mut edge_left: BTreeMap<(usize, usize), u64> = held.edges.iter().copied().collect();
    let mut seed_left: BTreeMap<usize, u64> = held.seed.iter().copied().collect();
    let mut out = Decomposition::default();

    // Cut the circulation `arcs[from..]` out of the walk at its smallest arc.
    fn cut(edge_left: &mut BTreeMap<(usize, usize), u64>, arcs: &mut Vec<(usize, usize)>, from: usize) -> Cycle {
        let ring = arcs.split_off(from);
        let value = ring.iter().map(|k| edge_left[k]).min().unwrap_or(0);
        for k in &ring {
            *edge_left.get_mut(k).expect("arc was just walked") -= value;
        }
        Cycle { arcs: ring, value }
    }
    let next = |edge_left: &BTreeMap<(usize, usize), u64>, node: usize| {
        edge_left.range((node, 0)..(node + 1, 0)).find(|(_, &w)| w > 0).map(|(&k, _)| k)
    };

    // Bounded by the arc count: every completed route empties at least one arc
    // or one seed entry, every circulation cut out empties at least one arc,
    // and neither is ever refilled. A walk between two of those events visits
    // each node at most once.
    let budget = (held.edges.len() + held.seed.len() + 1) * (held.edges.len() + 2);
    let mut steps = 0usize;
    'routes: while let Some((&src, _)) = seed_left.iter().find(|(_, &v)| v > 0) {
        let mut node = src;
        let mut arcs: Vec<(usize, usize)> = Vec::new();
        let mut at: BTreeMap<usize, usize> = BTreeMap::from([(src, 0)]);
        while node != debtor {
            steps += 1;
            if steps > budget {
                return Err("held is not a flow: the walk did not terminate".into());
            }
            let Some((a, b)) = next(&edge_left, node) else {
                return Err(format!("held is not a flow: route from {src} stranded at {node}"));
            };
            arcs.push((a, b));
            node = b;
            if let Some(&i) = at.get(&node) {
                let ring = cut(&mut edge_left, &mut arcs, i);
                if ring.value > 0 {
                    out.cycles.push(ring);
                }
                at.retain(|_, &mut j| j <= i);
                continue;
            }
            at.insert(node, arcs.len());
        }
        let value = arcs.iter().map(|k| edge_left[k]).fold(seed_left[&src], u64::min);
        if value == 0 {
            // Unreachable for a conserved hold; refused rather than looped on.
            break 'routes;
        }
        *seed_left.get_mut(&src).expect("source was just read") -= value;
        for key in &arcs {
            *edge_left.get_mut(key).expect("arc was just walked") -= value;
        }
        out.paths.push(Path { source: src, arcs, value });
    }
    if seed_left.values().any(|&v| v > 0) {
        return Err("held is not a flow: seed left unplaced".into());
    }

    // What is left carries no seed, so it must be closed: walk it until a
    // node repeats, or it is flow with no source behind it.
    while let Some((&(start, _), _)) = edge_left.iter().find(|(_, &w)| w > 0) {
        let mut node = start;
        let mut arcs: Vec<(usize, usize)> = Vec::new();
        let mut at: BTreeMap<usize, usize> = BTreeMap::from([(start, 0)]);
        loop {
            steps += 1;
            if steps > budget {
                return Err("held is not a flow: the walk did not terminate".into());
            }
            let Some((a, b)) = next(&edge_left, node) else {
                return Err("held is not a flow: arc flow with no source behind it".into());
            };
            arcs.push((a, b));
            node = b;
            if let Some(&i) = at.get(&node) {
                let ring = cut(&mut edge_left, &mut arcs, i);
                if ring.value > 0 {
                    out.cycles.push(ring);
                }
                break;
            }
            at.insert(node, arcs.len());
        }
    }
    Ok(out)
}

/// Rebuild a [`Held`] from routes: arc totals are the sum of what crosses them.
///
/// Exact by construction, which is the point of doing every division at the
/// route level. `reserved` and `committed` are compared to these sums for
/// EQUALITY (§Verification invariant 2), and a sum of integers cannot round.
pub fn from_paths(paths: &[Path]) -> Held {
    from_parts(paths, &[])
}

/// Rebuild a [`Held`] from routes and circulations, exact for the same reason.
pub fn from_parts(paths: &[Path], cycles: &[Cycle]) -> Held {
    let mut edges: BTreeMap<(usize, usize), u64> = BTreeMap::new();
    let mut seed: BTreeMap<usize, u64> = BTreeMap::new();
    for p in paths {
        if p.value == 0 {
            continue;
        }
        *seed.entry(p.source).or_insert(0) += p.value;
        for &key in &p.arcs {
            *edges.entry(key).or_insert(0) += p.value;
        }
    }
    for c in cycles {
        if c.value == 0 {
            continue;
        }
        for &key in &c.arcs {
            *edges.entry(key).or_insert(0) += c.value;
        }
    }
    Held { edges: edges.into_iter().collect(), seed: seed.into_iter().collect() }
}
