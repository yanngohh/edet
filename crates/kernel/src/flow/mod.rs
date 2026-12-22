//! Capacity as a cut.
//!
//! An account's capacity is the maximum flow into it from the community's
//! seed members, across directed stakes of what creditors have placed, over a
//! residual that already has outstanding credit reserved out of it. Admission,
//! reputation, credit limits and Sybil resistance are all this one quantity.
//!
//! A seed member is any member who has declared a SEED: an accepted
//! liability, capped by their own capacity. Seed bounds not only what they
//! may confer on one member but the total across everyone they back, so a
//! seed member's worst case — folly, malice, or backing a coalition of
//! identities they control — is losing exactly what they declared.
//!
//! Everything here is **integer**, in minor units. Max-flow over floating
//! point puts branch decisions behind epsilon comparisons: two replicas can
//! agree on the value and still take different augmenting paths, which is a
//! consensus fault rather than a rounding one. Iteration order comes from
//! ordered maps, so the flow network is a function of state and not of the
//! order records happened to be inserted.
//!
//! # What an outstanding obligation holds
//!
//! An augmenting path runs from a seed member's SEED ARC, through stake
//! edges, to the debtor. **Both must be charged**, and the obligation must
//! remember exactly what it took.
//!
//! Charging only the stake edges leaves every seed arc at its full declared
//! value on the next query, so two debtors backed by the same seed member each
//! draw the whole seed and the overshoot is the number of debtors that
//! seed member backs — measured, before this was fixed, at 250,000 against a
//! true cut of 2,500 with a hundred of them.
//!
//! Releasing anything less than what was taken is the same error pointing the
//! other way. A release that walked only the edges incident to the debtor left
//! every upstream edge of a multi-hop path reserved forever, so settling an
//! obligation destroyed capacity that nothing was behind.
//!
//! [`Held`] is the fix for both: [`reserve()`] returns precisely the arcs it
//! consumed and [`release`] gives precisely those back. It is exact rather than
//! proportional, so no standing is created or destroyed and the release is the
//! inverse of the reservation rather than an approximation of it.

use std::collections::BTreeMap;

mod built;
mod held;
pub mod index;
mod network;
mod pool;
mod pooled;
mod queries;
mod reserve;
mod stake;
#[cfg(test)]
mod tests;

pub use built::Built;
pub use held::{decompose, from_parts, from_paths, Cycle, Decomposition, Held, Path};
pub use index::{CoverIndex, Guided};
pub use network::Graph;
pub use pool::{pooled_arcs, release_thread_scratch, POOL_KEEP_ARCS};
pub use pooled::{
    capacity_in, reserve_pooled, reserve_pooled_tiered, reserve_pooled_up_to, restore, withdraw, withdraw_preferring,
    NoBall, Shift, Tiers, Withdrawn,
};
pub use queries::{capacity, capacity_of, capacity_with_own_seed, conferrable};
pub use reserve::{release, reserve, reserve_preferring, reserve_up_to, reserve_with_own_seed};
pub use stake::{committed_total, decay, reserved_total, seed_floor, stake};

/// Directed stake, keyed `(creditor, debtor)`: "this creditor backs this
/// debtor, to this much".
///
/// Direction is load-bearing rather than bookkeeping. Backing is not a
/// symmetric relation: that A is willing to carry B says nothing about
/// whether anyone is willing to carry A. Held symmetrically, extending credit
/// would raise the LENDER's own limit, so a member could grow their capacity
/// by lending — which is backwards, and which a symmetric graph cannot
/// express its way out of.
pub type Edges = edet_chunked::ChunkMap<(usize, usize), u64>;

/// Flow currently held against outstanding credit, keyed like [`Edges`].
pub type Reservations = edet_chunked::ChunkMap<(usize, usize), u64>;

/// Sub-units of a minor unit a stake carries below the figure every query
/// reads: a millionth. What [`decay`]'s floor would otherwise throw away.
pub const STAKE_SUB_UNITS: u64 = 1_000_000;

/// **What each stake carries below its reading**, in [`STAKE_SUB_UNITS`],
/// keyed like [`Edges`]: absent where it is nothing, never a whole minor unit,
/// and never beside an edge that is not there. A stake is `w + part / 10^6`
/// minor units; every query reads `w`, and only the decay and a
/// re-denomination read the part.
pub type Remainders = edet_chunked::ChunkMap<(usize, usize), u32>;

/// What each edge holds, read in ONE pass beside the edge map.
///
/// Both maps are ordered on the same key and every reader here walks `edges`
/// in key order, so the reservation on an edge is the next entry of
/// `reserved` at or past it: one sequential walk over both maps, where a
/// lookup per edge descends the whole tree every time. The answer is the same
/// to the bit — a walk and a lookup read the same entry — and what changes is
/// that the build stops growing with how much of the graph is reserved.
/// Measured A/B on one box in one sitting, conditions interleaved and the
/// least of five rounds kept: with every edge reserved the build reads 81 ms
/// by lookup and 44 ms by this cursor at 100,000 accounts, 20 ms and 5.6 ms
/// at 20,000, against 33 ms and 4.4 ms with nothing reserved. Keys must be
/// asked in ascending order, which `debug_assert` holds.
struct ReservedCursor<'a> {
    next: std::iter::Peekable<edet_chunked::Iter<'a, (usize, usize), u64>>,
    #[cfg(debug_assertions)]
    last: Option<(usize, usize)>,
}

impl<'a> ReservedCursor<'a> {
    fn new(reserved: &'a Reservations) -> Self {
        Self {
            next: reserved.iter().peekable(),
            #[cfg(debug_assertions)]
            last: None,
        }
    }

    /// The reservation on `key`, or zero. Advances past every entry below it.
    fn at(&mut self, key: (usize, usize)) -> u64 {
        #[cfg(debug_assertions)]
        {
            debug_assert!(self.last.is_none_or(|l| l < key), "reservation cursor asked out of order");
            self.last = Some(key);
        }
        while let Some(&(&k, &v)) = self.next.peek() {
            if k < key {
                self.next.next();
            } else {
                return if k == key { v } else { 0 };
            }
        }
        0
    }
}

/// Flow currently drawn through each seed member's seed arc.
///
/// The seed arc is a real arc of the network and it is shared by every
/// debtor that seed member backs. Without this, reservations recorded against
/// distinct stake edges never see each other and one declared seed is lent
/// once per debtor.
pub type Committed = BTreeMap<usize, u64>;

/// A flow's two maps: what each stake arc carries and what each seed arc has
/// committed.
///
/// A ledger holds live covered credit as one such flow — `reserved` and
/// `committed`, the TOTAL, which every forward reading subtracts — and marks
/// a part of it as the **pool**: the live obligations of every debtor who
/// declares no seed, held as one flow that names no obligation. A later
/// request may REARRANGE the pool along reverse arcs, so no request is refused
/// that some arrangement of the live credit could carry. The rest of the total
/// is fixed holds that must not move: a seed member's own covered debt, whose
/// search excludes its own seed arc and which a reversal could feed from that
/// very arc ([`may_reroute`](pooled::may_reroute)), and every defaulted row, whose hold names who
/// absorbed the loss.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Flow {
    pub arcs: Reservations,
    pub seed: Committed,
}

impl Flow {
    /// Both maps, borrowed, in the shape the queries take.
    pub fn view(&self) -> FlowRef<'_> {
        (&self.arcs, &self.seed)
    }

    /// Both maps, borrowed mutably, in the shape a pool write takes.
    pub fn as_pool(&mut self) -> PoolMut<'_> {
        PoolMut { arcs: &mut self.arcs, seed: &mut self.seed }
    }
}

/// The pool's two maps, borrowed mutably — what [`reserve_pooled`] and
/// [`withdraw`] write, beside the total they write too.
pub struct PoolMut<'a> {
    pub arcs: &'a mut Reservations,
    pub seed: &'a mut Committed,
}

/// A flow's two maps, borrowed: `(arcs, seed)`. What a keeper that holds the
/// maps apart — in journals the root reads — hands a query.
pub type FlowRef<'a> = (&'a Reservations, &'a Committed);

static NO_ARCS: Reservations = edet_chunked::ChunkMap::new();

/// What a query subtracts from the graph, and what it may move.
///
/// Forward capacity is the stake less everything `held`; a reverse arc
/// carries the pool's part of it, and only when `reroute` holds.
#[derive(Clone, Copy)]
struct Load<'a> {
    held: &'a Reservations,
    held_seed: &'a Committed,
    pool: &'a Reservations,
    reroute: bool,
}

impl<'a> Load<'a> {
    /// Everything held, nothing movable: the forward reading.
    fn fixed(reserved: &'a Reservations, committed: &'a Committed) -> Self {
        Load { held: reserved, held_seed: committed, pool: &NO_ARCS, reroute: false }
    }

    fn seed_used(&self, u: usize) -> u64 {
        self.held_seed.get(&u).copied().unwrap_or(0)
    }
}

/// A seed member and the seed they declared, in minor units.
pub type SeedMembers = [(usize, u64)];

/// The stake graph read from the debtor's side: each debtor's creditors.
///
/// Kept beside [`Edges`] by a caller that can keep it EXACT OR LARGER: an
/// entry naming no edge is skipped where it is read, an edge with no entry
/// here is a node no query would find. So the one property a keeper must hold
/// is coverage, and a keeper that cannot vouch for it passes none.
pub type Backers = edet_chunked::ChunkMap<usize, Vec<usize>>;

/// The backers index of `arcs`, stakes keyed `(creditor, debtor)`: each
/// debtor's creditors in ascending order. Built from the pairs sorted by
/// debtor: written debtor by debtor in the arcs' order, each new debtor would
/// land inside the map and copy the chunk it lands in.
pub fn backers_of<'a>(arcs: impl IntoIterator<Item = &'a (usize, usize)>) -> Backers {
    let mut pairs: Vec<(usize, usize)> = arcs.into_iter().map(|&(c, d)| (d, c)).collect();
    pairs.sort_unstable();
    let mut runs: Vec<(usize, Vec<usize>)> = Vec::new();
    for (d, c) in pairs {
        match runs.last_mut() {
            Some((last, cs)) if *last == d => cs.push(c),
            _ => runs.push((d, vec![c])),
        }
    }
    runs.into_iter().collect()
}
