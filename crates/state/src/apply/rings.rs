//! The ring sweep: the cycles of obligations that net to nothing, found by a
//! bounded search from a start order that changes each epoch.

use std::collections::{BTreeMap, BTreeSet};

use edet_kernel::constants as k;

use crate::state::State;
use crate::types::*;

/// **Net rings of defaulted obligations by their minimum, with no signature.**
///
/// A ring is A owing B owing C owing A, each hop an IOU in default. Netting the
/// smallest of the three relieves each party of exactly as much debt as claim,
/// so nobody loses — and the paper already states the rule for the bilateral
/// case a sale runs (`sale::net_mutual`); this is the same act over a longer
/// cycle, paid in kind by the same code (`sale::net_hop`), and staking nobody:
/// nobody on the ring signed it. A debt to the community
/// never enters a ring: nobody holds it, and any balance its debtor receives
/// already pays it.
///
/// **Why no consent is needed, and why it is needed for nothing shorter.**
/// Every hop is a DEFAULT, so every party is due now: nobody is being paid
/// early, nobody loses time value, and each is relieved of a debt they did not
/// pay against a claim they could not collect. That argument does not survive
/// dropping the default condition — netting a live obligation would hand its
/// creditor an early payment they never agreed to take — which is why
/// `eligible` insists on it rather than treating it as a heuristic.
///
/// A claim under an arbitration window is the panel's and not the sweep's, and
/// a party who is not Active cannot originate or discharge, so both are
/// excluded. A seed member's subrogated claim is eligible: netting cures it and
/// `rehold` releases exactly what it pinned, which is the one thing a default
/// does not do on its own.
///
/// Discovery is a function of state: the eligible book as a graph of members,
/// one hop to a (debtor, creditor) pair and only the hops inside a strongly
/// connected component, the walk taking the smallest id at each step, bounded
/// at `NETTING_MAX_RING` hops to a ring, `NETTING_MAX_RINGS_PER_EPOCH` rings
/// and `NETTING_MAX_VISITS_PER_EPOCH` hop examinations to a sweep.
/// Zero-priced and permissionless, so it must destroy its own precondition —
/// and it does: every ring netted closes at least one hop, so no sweep can
/// find the same ring twice.
///
/// **The eligible hops are indexed once a sweep** (`eligible_hops`): one hop
/// to a pair, the lowest eligible contract id, and of those only the ones
/// inside a strongly connected component of the members they join
/// (`cyclic_hops`). A simple cycle lies wholly inside one component, so the
/// filter loses no ring, and a book with no cycle in it costs one linear pass
/// and no search. A pair's other rows are seen by a later sweep, once this one
/// has closed the row the pair stands on: were every parallel row a hop of its
/// own, the walk would branch as many ways as there are rows at each of its
/// steps, and a DAG of parallel defaults, which holds no ring, would cost the
/// product. The index is kept as each ring nets: netting pays its own hops in
/// kind and moves no balance, so no leg moves, no status moves and no row
/// outside the ring changes whether it is a hop; a hop of the ring that is no
/// longer one is dropped, and its pair has no hop for the rest of the sweep.
/// Rebuilt per ring, the index would be a walk of the whole book with
/// `in_kind_part` per row, up to `NETTING_MAX_RINGS_PER_EPOCH` times a
/// boundary. **The next ring is searched from the start the last one was found
/// from**: a start that closed no ring then closes none once hops have only
/// gone, so the ring found is the one a search from the first start would
/// find, and the starts before it are not walked again.
///
/// **The walk follows only a hop that can still close.** Before the walk from
/// a start, a breadth-first search backwards from the start's debtor reads how
/// far each member is from it (`distances_to`), and the walk takes a hop only
/// where the ring it would close is within `NETTING_MAX_RING` even by the
/// shortest way back. What it leaves out holds no ring within the bound, so
/// the ring found is the one the unbounded walk finds; a component with no
/// short ring, which held the whole search at every boundary, costs each
/// start its backward search and the first hop's examinations, since any
/// member the walk could reach with a short way back closes a short cycle
/// through it. The distances are kept per debtor for the sweep: a ring netted
/// only removes hops, which only lengthens a way back, so a distance read
/// earlier is never longer than the one in force and leaves out nothing that
/// closes.
///
/// **The search is spent, and the sweep stops with it.** Every start, every hop
/// the backward search reads and every hop the walk examines costs one of
/// `NETTING_MAX_VISITS_PER_EPOCH`, across every ring of the sweep, so the
/// search a boundary runs is a constant number of examinations at most,
/// whatever the arrangement of the rows. No cursor is kept, since a cursor
/// would be state: the starts are searched in an order the epoch draws afresh
/// at every boundary (`start_order`), so a component that spends the budget
/// stands before a given ring at one boundary and not at the next, and what
/// a sweep did not reach waits a few boundaries at most.
pub(super) fn net_rings(state: &mut State) -> u64 {
    let mut out = eligible_hops(state);
    let mut into = hops_into(&out);
    let mut starts: BTreeSet<ContractId> = out.values().flatten().map(|&(cid, _)| cid).collect();
    let order = start_order(&starts, state.epoch);
    let mut distances: BTreeMap<MemberId, Distances> = BTreeMap::new();
    let mut from = 0usize;
    let mut left = k::NETTING_MAX_VISITS_PER_EPOCH;
    for _ in 0..k::NETTING_MAX_RINGS_PER_EPOCH {
        let mut search = Sweep { out: &out, into: &into, distances: &mut distances, left: &mut left };
        let (at, ring) = match find_ring(state, &mut search, &order, &starts, from) {
            Search::Found(at, ring) => (at, ring),
            Search::Clear | Search::Spent => break,
        };
        from = at;
        let Some(take) = ring.iter().map(|cid| state.contracts[cid].creditor_part()).min() else { break };
        let hops: Vec<(ContractId, MemberId)> = ring.iter().map(|cid| (*cid, state.contracts[cid].debtor)).collect();
        for &cid in &ring {
            // A hop that will not discharge leaves the rest of the ring
            // half-netted, which is still a legal state — each hop is its own
            // discharge and the conservation sum holds per row — and the audit
            // on the commit path is what says otherwise.
            let _ = crate::sale::net_hop(state, cid, take);
        }
        for (cid, debtor) in hops {
            if state.contracts.get(&cid).is_some_and(|c| eligible_hop(state, c)) {
                continue;
            }
            starts.remove(&cid);
            let Some(list) = out.get_mut(&debtor) else { continue };
            let Some(creditor) = list.iter().find(|&&(h, _)| h == cid).map(|&(_, c)| c) else { continue };
            list.retain(|&(h, _)| h != cid);
            if list.is_empty() {
                out.remove(&debtor);
            }
            if let Some(back) = into.get_mut(&creditor) {
                back.retain(|&d| d != debtor);
                if back.is_empty() {
                    into.remove(&creditor);
                }
            }
        }
    }
    k::NETTING_MAX_VISITS_PER_EPOCH - left
}

/// **The hop examinations one ring sweep over this book spends**, counted on a
/// copy: the state is read and nothing in it is written. Nothing in the state
/// machine calls it; it is how a probe reads the work the sweep's bound is a
/// claim about.
pub fn ring_sweep_visits(state: &State) -> u64 {
    net_rings(&mut state.clone())
}

/// The hops the sweep may net, as a graph of members: by debtor, each list in
/// ascending contract id, each entry a hop and the creditor it reaches.
type Hops = BTreeMap<MemberId, Vec<(ContractId, MemberId)>>;

/// The same hops read backwards: by creditor, the debtors that owe it, in
/// ascending debtor id.
type Into = BTreeMap<MemberId, Vec<MemberId>>;

/// How many hops each member is from one member, by the shortest way along
/// the hops, for the members within `NETTING_MAX_RING - 2` of it: the farthest
/// a walk's next member may be from its start (`walk_ring`).
type Distances = BTreeMap<MemberId, usize>;

/// What one sweep's search reads and spends: the hops both ways, the
/// distances read so far, and the examinations left.
struct Sweep<'a> {
    out: &'a Hops,
    into: &'a Into,
    distances: &'a mut BTreeMap<MemberId, Distances>,
    left: &'a mut u64,
}

impl Sweep<'_> {
    /// One examination, or none left.
    fn spend(&mut self) -> bool {
        if *self.left == 0 {
            return false;
        }
        *self.left -= 1;
        true
    }
}

/// The hops read backwards, one walk of them.
fn hops_into(out: &Hops) -> Into {
    let mut into: Into = BTreeMap::new();
    for (&d, hops) in out {
        for &(_, c) in hops {
            into.entry(c).or_default().push(d);
        }
    }
    into
}

/// **The order one boundary's sweep searches its starts in**, drawn from the
/// epoch: each start's contract id is mixed with a key the epoch gives
/// (`mix`, a bijection of a `u64`, so no two starts tie) and the starts are
/// taken in the order of what that gives. A function of state, the same on
/// every replica, and another at every boundary: a component that spends the
/// sweep's examinations stands before an honest ring at one boundary and, with
/// a chance as large as the share of starts the examinations reach, after it
/// at the next.
fn start_order(starts: &BTreeSet<ContractId>, epoch: u64) -> Vec<ContractId> {
    let key = mix(epoch);
    let mut order: Vec<ContractId> = starts.iter().copied().collect();
    order.sort_by_key(|&cid| mix(cid ^ key));
    order
}

/// SplitMix64's finalizer: a bijection of a `u64` whose outputs read as
/// unrelated for neighbouring inputs. Wrapping integer arithmetic, so every
/// replica computes it alike.
fn mix(z: u64) -> u64 {
    let z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// **How far each member is from `start`**, backwards along the hops,
/// breadth first, as far as `NETTING_MAX_RING - 2` hops: a walk's next member
/// is a hop past at least the start's own, so a ring through one farther than
/// that is longer than the bound. Every hop read costs an examination; `None`
/// where they ran out.
fn distances_to(search: &mut Sweep<'_>, start: MemberId) -> Option<Distances> {
    let mut dist: Distances = BTreeMap::from([(start, 0)]);
    let mut frontier = vec![start];
    for d in 1..=k::NETTING_MAX_RING - 2 {
        let mut next = Vec::new();
        for &v in &frontier {
            for &u in search.into.get(&v).map_or(&[][..], Vec::as_slice) {
                if !search.spend() {
                    return None;
                }
                if let std::collections::btree_map::Entry::Vacant(e) = dist.entry(u) {
                    e.insert(d);
                    next.push(u);
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    Some(dist)
}

/// Every hop the sweep may net, one to a (debtor, creditor) pair, the lowest
/// eligible contract id, and only those inside a strongly connected component:
/// one walk of the book.
fn eligible_hops(state: &State) -> Hops {
    let mut out: Hops = BTreeMap::new();
    let mut pairs: BTreeSet<(MemberId, MemberId)> = BTreeSet::new();
    for c in state.contracts.values() {
        // A member cannot owe themselves — the audit refuses it — and an edge
        // to oneself closes no ring. A pair that already has its hop is not
        // asked again: the book iterates in ascending id, so that hop is the
        // lowest.
        if c.debtor == c.creditor || pairs.contains(&(c.debtor, c.creditor)) || !eligible_hop(state, c) {
            continue;
        }
        pairs.insert((c.debtor, c.creditor));
        out.entry(c.debtor).or_default().push((c.id, c.creditor));
    }
    for hops in out.values() {
        debug_assert!(hops.windows(2).all(|w| w[0].0 < w[1].0), "the book iterates in ascending id");
    }
    cyclic_hops(out)
}

/// Is this contract a hop the sweep may net?
fn eligible_hop(state: &State, c: &Contract) -> bool {
    let active = |id: MemberId| state.members.get(&id).is_some_and(|m| m.status == MemberStatus::Active);
    // An IOU in default, owed wholly to its creditor: a debt to the
    // community is nobody's to net, and any receipt already pays it.
    c.status == ContractStatus::Expired
        && c.community_part() == 0
        && crate::sale::in_kind_part(state, c) > state.params.dust_minor()
        && c.arb.is_none()
        && active(c.debtor)
        && active(c.creditor)
}

/// **The hops that lie on a cycle of members**: those whose two ends are in
/// one strongly connected component. A ring is a simple cycle and a simple
/// cycle lies wholly inside one component, so every hop a ring can use is kept
/// and the walk is spared the rest, which is every hop of an acyclic book.
///
/// Tarjan's algorithm over the members in ascending id, with an explicit stack
/// (no recursion to bound), each member's hops in the order they are held, so
/// the components are a function of the graph alone. Linear in the members and
/// the hops.
fn cyclic_hops(out: Hops) -> Hops {
    let nodes: Vec<MemberId> = out
        .iter()
        .flat_map(|(&d, hops)| std::iter::once(d).chain(hops.iter().map(|&(_, c)| c)))
        .collect::<BTreeSet<MemberId>>()
        .into_iter()
        .collect();
    // Every member named below is one of `nodes`.
    let at = |id: MemberId| nodes.binary_search(&id).unwrap_or(0);
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (&d, hops) in &out {
        adj[at(d)] = hops.iter().map(|&(_, c)| at(c)).collect();
    }

    const UNSEEN: usize = usize::MAX;
    let mut order = vec![UNSEEN; nodes.len()];
    let mut low = vec![0usize; nodes.len()];
    let mut component = vec![UNSEEN; nodes.len()];
    let mut open: Vec<usize> = Vec::new();
    let (mut counter, mut components) = (0usize, 0usize);
    for root in 0..nodes.len() {
        if order[root] != UNSEEN {
            continue;
        }
        order[root] = counter;
        low[root] = counter;
        counter += 1;
        open.push(root);
        // A frame is a member and the position of the next hop to take.
        let mut frames: Vec<(usize, usize)> = vec![(root, 0)];
        while let Some(&(v, next)) = frames.last() {
            if let Some(&w) = adj[v].get(next) {
                if let Some(frame) = frames.last_mut() {
                    frame.1 += 1;
                }
                if order[w] == UNSEEN {
                    order[w] = counter;
                    low[w] = counter;
                    counter += 1;
                    open.push(w);
                    frames.push((w, 0));
                } else if component[w] == UNSEEN {
                    // On the stack: reached and not yet placed in a component.
                    low[v] = low[v].min(order[w]);
                }
                continue;
            }
            frames.pop();
            if low[v] == order[v] {
                while let Some(w) = open.pop() {
                    component[w] = components;
                    if w == v {
                        break;
                    }
                }
                components += 1;
            }
            if let Some(&(parent, _)) = frames.last() {
                low[parent] = low[parent].min(low[v]);
            }
        }
    }

    let mut kept: Hops = BTreeMap::new();
    for (d, hops) in out {
        let home = component[at(d)];
        let inside: Vec<(ContractId, MemberId)> = hops.into_iter().filter(|&(_, c)| component[at(c)] == home).collect();
        if !inside.is_empty() {
            kept.insert(d, inside);
        }
    }
    kept
}

/// What a search over the starts came to.
enum Search {
    /// The lowest ring from the first start that closes one: the start's
    /// place in the sweep's order and the hops, in order.
    Found(usize, Vec<ContractId>),
    /// Every start from the cursor on was walked and none closes a ring.
    Clear,
    /// The sweep's examinations ran out before the search finished.
    Spent,
}

/// What a walk from one hop came to.
enum Walk {
    Closed,
    Open,
    Spent,
}

/// The lowest ring the eligible book contains, or what stopped the search.
///
/// A bounded depth-first walk from each eligible hop in the sweep's order,
/// from the place `from` on, skipping a start a ring has closed since, taking
/// the smallest id at every step and never revisiting a member — so the cycle
/// it returns is simple, and which cycle it is depends on the state and on
/// nothing else. Each start costs one examination, and its debtor's distances,
/// read once a sweep, cost theirs.
fn find_ring(
    state: &State,
    search: &mut Sweep<'_>,
    order: &[ContractId],
    starts: &BTreeSet<ContractId>,
    from: usize,
) -> Search {
    for (at, &cid) in order.iter().enumerate().skip(from) {
        if !starts.contains(&cid) {
            continue;
        }
        if !search.spend() {
            return Search::Spent;
        }
        let c = &state.contracts[&cid];
        if !search.distances.contains_key(&c.debtor) {
            let Some(dist) = distances_to(search, c.debtor) else { return Search::Spent };
            search.distances.insert(c.debtor, dist);
        }
        let mut path = vec![cid];
        let mut seen = BTreeSet::from([c.debtor, c.creditor]);
        match walk_ring(search, c.debtor, c.creditor, &mut path, &mut seen) {
            Walk::Closed => return Search::Found(at, path),
            Walk::Open => {}
            Walk::Spent => return Search::Spent,
        }
    }
    Search::Clear
}

/// One step of `find_ring`'s walk. Recursive, and bounded by
/// `NETTING_MAX_RING`: a constant depth is not the unbounded recursion the
/// kernel's own search refuses. A hop is followed only where the ring it would
/// close is within the bound by the shortest way back from its member to the
/// start (`distances_to`); a member farther than that, or with no way back
/// within the bound, closes no ring the walk may find. How many hops the walk
/// examines is bounded by the sweep's examinations, and the walk ends with
/// them.
fn walk_ring(
    search: &mut Sweep<'_>,
    start: MemberId,
    at: MemberId,
    path: &mut Vec<ContractId>,
    seen: &mut BTreeSet<MemberId>,
) -> Walk {
    let Some(hops) = search.out.get(&at) else { return Walk::Open };
    for &(cid, next) in hops {
        if !search.spend() {
            return Walk::Spent;
        }
        if next == start {
            path.push(cid);
            return Walk::Closed;
        }
        let back = search.distances.get(&start).and_then(|dist| dist.get(&next)).copied();
        if seen.contains(&next) || back.is_none_or(|d| path.len() + 1 + d > k::NETTING_MAX_RING) {
            continue;
        }
        path.push(cid);
        seen.insert(next);
        match walk_ring(search, start, next, path, seen) {
            Walk::Open => {}
            done => return done,
        }
        seen.remove(&next);
        path.pop();
    }
    Walk::Open
}
