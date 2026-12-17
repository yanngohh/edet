//! The read generation: the address index, the cached copy of the ledger a read is served
//! from, and the base a handler reads it through.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::serve::views::{member_address_bytes, NetworkAggregates};

use super::Carried;

/// (the paper's §Implementation Part 2):
/// caches `views::whois`'s address→member reverse lookup so it's O(1)
/// amortized instead of an O(members) scan on every call. **Built from the
/// address each row was given when it was seated** (`Member.address`), which
/// no transition moves, so the map goes stale only when a row is seated or
/// retired: keyed on the member count and the next id the ledger will issue
/// (`State::next_member`), since a seating moves the second and a retirement
/// the first, and one of each between two reads moves the second. Node-local
/// only — never serialized, never touches the replicated `State`/snapshot
/// format.
#[derive(Default)]
pub(super) struct AddressIndex {
    built_at: (usize, u64),
    map: HashMap<[u8; 20], u64>,
}

impl AddressIndex {
    /// Rebuild from `state` if a row was seated or retired since the last
    /// build, then look up `addr`. Takes `&mut self` behind the `RefCell`
    /// on `NodeCore` so a shared `&NodeCore` (every read handler's
    /// signature) can still populate/refresh it.
    pub(super) fn resolve(&mut self, state: &edet_state::State, addr: &[u8; 20]) -> Option<u64> {
        let at = (state.members.len(), state.next_member);
        if self.built_at != at {
            self.map.clear();
            // A corridor row holds no key and was given no address: it is
            // named by its partner and kept out of the index.
            self.map.extend(
                state
                    .members
                    .values()
                    .filter(|m| m.corridor.is_none())
                    .filter_map(|m| member_address_bytes(m).map(|a| (a, m.id))),
            );
            self.built_at = at;
        }
        self.map.get(addr).copied()
    }
}

/// **The ledger at one generation, shared by every read and dry run at it**
/// (`NodeCore::generation_copy`), with what reads derive from it kept beside
/// it.
///
/// A block applies to the ledger in place, under the node lock, so a read
/// serves the ledger from under that lock or from a copy. A page is up to
/// `MAX_VIEW_ITEMS` rows — a `/contracts` row reads its creditor's legs for
/// the in-kind part, a `/members` row the member's carried credit and cached
/// cut — and built under the lock a commit needs, every anonymous read held
/// the next block behind a page. So the first read or dry run after a block
/// that wrote copies the ledger under the lock, and every other one at the
/// same generation shares the copy and builds its answer OFF the lock: the
/// lock pays one whole-ledger copy per generation, never a page per read
/// (`one_read_does_not_hold_the_node_lock_for_long`).
///
/// **What a read derives from the copy is kept with it**, computed off the
/// lock by the first read that needs it and shared by the rest: the raw cut
/// into each member a read computed (`capacity`), the covered credit each
/// debtor carries (`covered_carried`) and `/network`'s sums over the book
/// (`network_aggregates`). Each is exact for the copy and goes with it, so no
/// answer is served past the generation it was computed at.
///
/// **A capacity query is a max-flow over the whole edge map**, and the list
/// view answers one per member it serves — up to `MAX_VIEW_ITEMS` of them.
/// Measured on a release build: 500 queries cost 0.3 s at 1,000 accounts,
/// 2.3 s at 5,000 and 5.0 s at 10,000. Under the node lock one source at the
/// allowed read rate held it continuously and the validator missed its
/// rounds. Three things bound it: an anonymous caller is served no capacity,
/// what a read at this generation computed is answered from here, and a read
/// computes at most `MAX_COLD_CAPACITY_PER_READ` more, on this copy.
///
/// **Keyed on the node's generation (`NodeCore::generation`), never on the
/// height and never on the maps.** Everything a read serves moves only where a
/// committed block carries a transition or closes an epoch, which is what
/// moves the generation. An empty block inside an epoch moves none of it, and
/// heights change every second on an idle chain, so a height key would copy
/// the ledger once a second for nothing. Coarser than the inputs, never
/// staler: a block carrying a transition that touches no cut input (a
/// proposal, an assent) drops answers that were still exact, and the next read
/// recomputes them within its budget.
///
/// A capacity answer is the RAW cut into one member, with no status gate: a
/// member detail reads it for `conferrable` whatever the member's status, and
/// a row answers a member who may not originate with zero before it asks here.
pub struct Generation {
    pub(super) number: u64,
    state: edet_state::State,
    capacities: std::sync::Mutex<BTreeMap<u64, f64>>,
    carried: std::sync::OnceLock<Carried>,
    network: std::sync::OnceLock<NetworkAggregates>,
}

impl Generation {
    pub(super) fn of(number: u64, state: edet_state::State) -> Generation {
        Generation {
            number,
            state,
            capacities: Default::default(),
            carried: Default::default(),
            network: Default::default(),
        }
    }

    /// The ledger as it stood at this generation.
    pub fn state(&self) -> &edet_state::State {
        &self.state
    }

    /// The answers computed so far. A poisoned table is still a table of
    /// exact answers: an insert either happened or did not.
    fn answers(&self) -> std::sync::MutexGuard<'_, BTreeMap<u64, f64>> {
        self.capacities.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The raw cut into `id`, if a read at this generation computed it.
    pub fn capacity_cached(&self, id: u64) -> Option<f64> {
        self.answers().get(&id).copied()
    }

    /// The cached raw cuts into `ids`, one lookup each under one hold of the
    /// table, so a page's rows are built without it.
    pub fn capacities_cached(&self, ids: impl Iterator<Item = u64>) -> BTreeMap<u64, f64> {
        let answers = self.answers();
        ids.filter_map(|id| answers.get(&id).map(|&c| (id, c))).collect()
    }

    /// The raw cut into `id` (`State::capacity_raw`), computed on this copy if
    /// no read at this generation has, and kept for every later one. A
    /// max-flow: a read computes at most `MAX_COLD_CAPACITY_PER_READ`.
    pub fn capacity(&self, id: u64) -> f64 {
        if let Some(c) = self.capacity_cached(id) {
            return c;
        }
        let c = self.state.capacity_raw(id);
        self.answers().insert(id, c);
        c
    }

    /// **The covered credit each debtor carries that the seed still stands
    /// behind** (`disclose::covered_carried`), one pass over the book per
    /// generation rather than one per `/members` page a viewer reads.
    pub fn covered_carried(&self) -> Carried {
        self.carried
            .get_or_init(|| Arc::new(edet_view::disclose::covered_carried(&self.state)))
            .clone()
    }

    /// **`/network`'s sums over the book**, computed once per generation:
    /// every one of them walks the contracts or the members, and `/network` is
    /// the anonymous read every wallet makes of every declared node each poll,
    /// at the price of one token.
    pub fn network_aggregates(&self) -> &NetworkAggregates {
        self.network.get_or_init(|| NetworkAggregates::compute(&self.state))
    }
}

/// What a read builds its answer from, taken under a short lock
/// (`NodeCore::read_base`): the generation's copy of the ledger, and the few
/// figures beside it that move with every block, an empty one included.
pub struct ReadBase {
    pub copy: Arc<Generation>,
    /// The copy this read replaced, when it made one: dropped with the base,
    /// after the lock is released, since freeing a whole ledger is a pass over
    /// it too.
    pub(super) _retired: Option<Arc<Generation>>,
    pub index: usize,
    pub height: u64,
    /// The height of the last block that moved the generation, the head where
    /// the store was opened (`NodeCore::moved_at`).
    pub moved_at: u64,
    pub committed: u64,
    pub app_hash: [u8; 32],
    pub mempool: usize,
    /// Peers that reached the consensus port unlisted, as the engine counted
    /// them when the read began (`engine_unlisted_peers`).
    pub unlisted_peers: u64,
}

/// **The engine's count of peers at the consensus port that are neither
/// validators the ledger names nor configured peers**
/// (`engine_halt::unlisted_peers`), and zero in a build that runs no engine.
pub(super) fn engine_unlisted_peers() -> u64 {
    #[cfg(feature = "malachite")]
    {
        crate::engine_halt::unlisted_peers()
    }
    #[cfg(not(feature = "malachite"))]
    {
        0
    }
}

impl ReadBase {
    /// The ledger the read serves.
    pub fn state(&self) -> &edet_state::State {
        self.copy.state()
    }
}
