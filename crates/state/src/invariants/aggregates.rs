//! The aggregates the audit recomputes from the rows, and the journal delta
//! that carries them forward from one block to the next.

use crate::state::State;
use crate::types::{ContractStatus, MemberId};

use super::capacity::{cover_row, holds_are_flows, pooled_row};
use super::corridors::{corridor_member_row, heights_hold};
use super::rows::{
    amounts_row, balance_row, bought_by_index, carried_row, count_row, drawn_is_recorded, drawn_names_its_seats,
    exit_row, guarantee_row, legs_row, sold_row, stood_row, tallies_row, wait_row,
};
use super::{
    corridors_hold_for, id_space_holds, pauses_hold, proposals_hold, seed_roll_fits, validator_power, AuditCache,
    Violation,
};

/// What the whole audit SUMS over the ledger, kept so the delta path can move
/// it by a written row's before and after instead of summing again.
#[derive(Default, Clone)]
pub(super) struct Aggregates {
    /// Outstanding of every live obligation, per debtor — the book `debt_out`
    /// caches.
    book: std::collections::BTreeMap<MemberId, u128>,
    /// Outstanding of every expired obligation, per debtor — what
    /// `open_default` caches.
    in_default: std::collections::BTreeMap<MemberId, u128>,
    /// What the live covered holds put on each arc, and through each seed.
    reserved: edet_kernel::flow::Reservations,
    committed: edet_kernel::flow::Committed,
    /// Outstanding of every live covered obligation.
    covered: u128,
    /// What the live seats put on each arc, and through each seed.
    seat_reserved: edet_kernel::flow::Reservations,
    seat_committed: edet_kernel::flow::Committed,
    /// Who names each consensus key.
    consensus: std::collections::BTreeMap<crate::types::Key, std::collections::BTreeSet<MemberId>>,
    /// The two heights each corridor follows as the last clean audit saw
    /// them, `(partner_height, unit_height)`: what `heights_hold` compares the
    /// next block's corridors with, the one fact the delta path asks of a
    /// row against the row as it was.
    heights: std::collections::BTreeMap<String, (u64, u64)>,
    /// What each debtor draws on the pool: `Contract.pooled`, summed.
    pooled: std::collections::BTreeMap<usize, u128>,
    /// A mirror of the pool as the last audit saw it, and each node's balance
    /// in it — pooled seed in, plus pooled arcs in, minus pooled arcs out. The
    /// pool is a flow exactly when every node's balance is what it draws, and
    /// a block moves the balance only at the ends of the arcs it wrote and
    /// the seeds whose pooled flow changed.
    pool_arcs: edet_kernel::flow::Reservations,
    pool_seed: edet_kernel::flow::Committed,
    pool_balance: std::collections::BTreeMap<usize, i128>,
    /// Σ positive balances.
    positive: u128,
    /// Σ what live rows owe the community.
    community: u128,
}

/// **Which ids name a member**, read once for the whole audit's walk of the
/// stake graph, where a lookup per end descended the members' tree twice a
/// stake: a bit per id where the ids up to the last member's are no more
/// 64-bit words than there are members, else the members' ids in order. Either
/// answers for every id exactly what `state.members.contains_key` answers, and
/// holds no more than a word a member, however sparse the id space.
pub(super) enum Known {
    Bits(Vec<u64>),
    Ids(Vec<MemberId>),
}

impl Known {
    pub(super) fn of(state: &State) -> Self {
        let span = state.members.last_key_value().map_or(0, |(&id, _)| id.saturating_add(1));
        let words = span.div_ceil(64);
        if words <= state.members.len() as u64 {
            let mut bits = vec![0u64; words as usize];
            for &id in state.members.keys() {
                bits[(id / 64) as usize] |= 1 << (id % 64);
            }
            Known::Bits(bits)
        } else {
            Known::Ids(state.members.keys().copied().collect())
        }
    }

    pub(super) fn holds(&self, id: usize) -> bool {
        match self {
            Known::Bits(bits) => bits.get(id / 64).is_some_and(|w| w >> (id % 64) & 1 == 1),
            Known::Ids(ids) => ids.binary_search(&(id as MemberId)).is_ok(),
        }
    }
}

pub(super) fn live(c: &crate::types::Contract) -> bool {
    matches!(c.status, ContractStatus::Active | ContractStatus::Expired)
}

/// A live row that still owes: what keeps a leg's pair standing
/// (`apply::drop_settled_legs`), read the same way here.
pub(super) fn owes(c: &crate::types::Contract) -> bool {
    live(c) && c.outstanding > 0
}

/// Move one entry by `amount`, up or down. `None` is an aggregate that no
/// longer matches the rows it sums — a record this cache cannot read, never a
/// verdict — and a key that reaches zero is dropped, as the ledger's own maps
/// drop it.
fn shift<K, N>(map: &mut impl Slots<K, N>, key: K, amount: N, up: bool) -> Option<()>
where
    N: Copy + Default + PartialEq + num::Checked,
{
    let slot = map.slot(key);
    *slot = if up { slot.add(amount)? } else { slot.sub(amount)? };
    Some(())
}

mod num {
    pub trait Checked: Sized {
        fn add(self, o: Self) -> Option<Self>;
        fn sub(self, o: Self) -> Option<Self>;
    }
    impl Checked for u64 {
        fn add(self, o: Self) -> Option<Self> {
            self.checked_add(o)
        }
        fn sub(self, o: Self) -> Option<Self> {
            self.checked_sub(o)
        }
    }
    impl Checked for u128 {
        fn add(self, o: Self) -> Option<Self> {
            self.checked_add(o)
        }
        fn sub(self, o: Self) -> Option<Self> {
            self.checked_sub(o)
        }
    }
}

impl Aggregates {
    pub(super) fn build(state: &State) -> Option<Self> {
        let mut agg = Aggregates::default();
        for c in state.contracts.values() {
            agg.contract(c, true)?;
        }
        for (&id, m) in state.members.iter() {
            agg.member(id, m, true)?;
        }
        for (&key, &f) in state.pool_reserved.iter() {
            agg.pool_arc(key, f);
        }
        for (&u, &f) in &state.pool_committed {
            agg.pool_seed_to(u, f);
        }
        for (partner, c) in state.corridors.iter() {
            agg.heights.insert(partner.clone(), (c.partner_height, c.unit_height));
        }
        Some(agg)
    }

    /// Move the mirror of one pooled arc to `now`, and the balances at its
    /// ends with it.
    fn pool_arc(&mut self, (c, d): (usize, usize), now: u64) {
        let was = self.pool_arcs.get(&(c, d)).copied().unwrap_or(0);
        let moved = now as i128 - was as i128;
        *self.pool_balance.entry(d).or_insert(0) += moved;
        *self.pool_balance.entry(c).or_insert(0) -= moved;
        prune(&mut self.pool_balance, &d);
        prune(&mut self.pool_balance, &c);
        if now == 0 {
            self.pool_arcs.remove(&(c, d));
        } else {
            self.pool_arcs.insert((c, d), now);
        }
    }

    /// Move the mirror of one seed's pooled flow to `now`.
    fn pool_seed_to(&mut self, u: usize, now: u64) {
        let was = self.pool_seed.get(&u).copied().unwrap_or(0);
        *self.pool_balance.entry(u).or_insert(0) += now as i128 - was as i128;
        prune(&mut self.pool_balance, &u);
        if now == 0 {
            self.pool_seed.remove(&u);
        } else {
            self.pool_seed.insert(u, now);
        }
    }

    fn contract(&mut self, c: &crate::types::Contract, up: bool) -> Option<()> {
        if !live(c) {
            return Some(());
        }
        shift(&mut self.book, c.debtor, c.outstanding as u128, up)?;
        prune(&mut self.book, &c.debtor);
        if c.status == ContractStatus::Expired {
            shift(&mut self.in_default, c.debtor, c.outstanding as u128, up)?;
            prune(&mut self.in_default, &c.debtor);
        }
        self.community = if up {
            self.community.checked_add(c.community_part() as u128)?
        } else {
            self.community.checked_sub(c.community_part() as u128)?
        };
        if c.covered {
            self.covered = if up {
                self.covered.checked_add(c.covered_part() as u128)?
            } else {
                self.covered.checked_sub(c.covered_part() as u128)?
            };
            hold(&mut self.reserved, &mut self.committed, &c.held, up)?;
            if c.pooled > 0 {
                shift(&mut self.pooled, c.debtor as usize, c.pooled as u128, up)?;
                prune(&mut self.pooled, &(c.debtor as usize));
            }
        }
        Some(())
    }

    fn member(&mut self, id: MemberId, m: &crate::types::Member, up: bool) -> Option<()> {
        self.positive =
            if up { self.positive.checked_add(m.pos as u128)? } else { self.positive.checked_sub(m.pos as u128)? };
        if let Some(seat) = &m.seat {
            hold(&mut self.seat_reserved, &mut self.seat_committed, &seat.held, up)?;
        }
        if let Some(ck) = m.consensus_key {
            let who = self.consensus.entry(ck).or_default();
            if up {
                who.insert(id);
            } else if !who.remove(&id) {
                return None;
            }
            if who.is_empty() {
                self.consensus.remove(&ck);
            }
        }
        Some(())
    }
}

fn prune<K, N: Default + PartialEq>(map: &mut impl Slots<K, N>, key: &K) {
    if map.at(key).is_some_and(|v| *v == N::default()) {
        map.drop_key(key);
    }
}

/// The two kinds of map an aggregate is kept in, read and written alike by
/// [`shift`] and [`prune`]: the ledger's own (`flow::Reservations`) and the
/// cache's.
trait Slots<K, N> {
    /// The entry at `key`, inserted at zero if absent.
    fn slot(&mut self, key: K) -> &mut N;
    fn at(&self, key: &K) -> Option<&N>;
    fn drop_key(&mut self, key: &K);
}

impl<K: Ord, N: Default> Slots<K, N> for std::collections::BTreeMap<K, N> {
    fn slot(&mut self, key: K) -> &mut N {
        self.entry(key).or_default()
    }
    fn at(&self, key: &K) -> Option<&N> {
        self.get(key)
    }
    fn drop_key(&mut self, key: &K) {
        self.remove(key);
    }
}

impl<K: Ord + Clone, N: Default + Clone> Slots<K, N> for edet_chunked::ChunkMap<K, N> {
    fn slot(&mut self, key: K) -> &mut N {
        self.entry(key).or_default()
    }
    fn at(&self, key: &K) -> Option<&N> {
        self.get(key)
    }
    fn drop_key(&mut self, key: &K) {
        self.remove(key);
    }
}

fn hold(
    reserved: &mut edet_kernel::flow::Reservations,
    committed: &mut edet_kernel::flow::Committed,
    held: &edet_kernel::flow::Held,
    up: bool,
) -> Option<()> {
    for &(key, amount) in &held.edges {
        shift(reserved, key, amount, up)?;
        prune(reserved, &key);
    }
    for &(u, amount) in &held.seed {
        shift(committed, u, amount, up)?;
        prune(committed, &u);
    }
    Some(())
}

pub(super) mod delta {
    use super::{live, AuditCache, Violation};
    use crate::journal::Delta;
    use crate::shared::Shared;
    use crate::state::State;
    use crate::types::{Contract, ContractId, Corridor, Key, Member, MemberId, MemberStatus};
    use std::collections::{BTreeMap, BTreeSet};

    /// The audit's channel of every journal it reads, drained together.
    pub(in crate::invariants) struct Drained {
        members: Delta<MemberId, Shared<Member>>,
        contracts: Delta<ContractId, Shared<Contract>>,
        key_index: Delta<Key, MemberId>,
        edges: Delta<(usize, usize), u64>,
        reserved: Delta<(usize, usize), u64>,
        pool_reserved: Delta<(usize, usize), u64>,
        seat_reserved: Delta<(usize, usize), u64>,
        pub(in crate::invariants) corridors: Delta<String, Corridor>,
        pub(in crate::invariants) tokens: [u64; 8],
        pub(in crate::invariants) next_tokens: [u64; 8],
    }

    /// The rows one block wrote, with a before-image where the journal keeps
    /// one.
    pub(in crate::invariants) struct Rows {
        members: BTreeMap<MemberId, Option<Shared<Member>>>,
        contracts: BTreeMap<ContractId, Option<Shared<Contract>>>,
        key_index: BTreeMap<Key, Option<MemberId>>,
        edges: BTreeSet<(usize, usize)>,
        reserved: BTreeSet<(usize, usize)>,
        pool_reserved: BTreeSet<(usize, usize)>,
        seat_reserved: BTreeSet<(usize, usize)>,
        /// The corridors a block moved, by partner id: each is read whole,
        /// and a block that moved a corridor it then repointed away names an
        /// id the registry no longer holds, which is nothing to read.
        corridors: BTreeSet<String>,
    }

    impl Drained {
        pub(in crate::invariants) fn take(state: &mut State) -> Self {
            let m = state.members.take_delta();
            let c = state.contracts.take_delta();
            let k = state.key_index.take_delta();
            let e = state.edges.take_delta();
            let r = state.reserved.take_delta();
            let p = state.pool_reserved.take_delta();
            let s = state.seat_reserved.take_delta();
            let co = state.corridors.take_delta();
            Drained {
                tokens: [m.token, c.token, k.token, e.token, r.token, p.token, s.token, co.token],
                next_tokens: [
                    m.next_token,
                    c.next_token,
                    k.next_token,
                    e.next_token,
                    r.next_token,
                    p.next_token,
                    s.next_token,
                    co.next_token,
                ],
                members: m.delta,
                contracts: c.delta,
                key_index: k.delta,
                edges: e.delta,
                reserved: r.delta,
                pool_reserved: p.delta,
                seat_reserved: s.delta,
                corridors: co.delta,
            }
        }

        /// `None` when any journal lost track of what it recorded.
        pub(in crate::invariants) fn rows(&self) -> Option<Rows> {
            fn rows<K: Ord + Clone, V: Clone>(d: &Delta<K, V>) -> Option<BTreeMap<K, Option<V>>> {
                match d {
                    Delta::Clean => Some(BTreeMap::new()),
                    Delta::Rows(r) => Some(r.clone()),
                    Delta::All => None,
                }
            }
            fn keys<K: Ord + Clone, V>(d: &Delta<K, V>) -> Option<BTreeSet<K>> {
                match d {
                    Delta::Clean => Some(BTreeSet::new()),
                    Delta::Rows(r) => Some(r.keys().cloned().collect()),
                    Delta::All => None,
                }
            }
            Some(Rows {
                members: rows(&self.members)?,
                contracts: rows(&self.contracts)?,
                key_index: rows(&self.key_index)?,
                edges: keys(&self.edges)?,
                reserved: keys(&self.reserved)?,
                pool_reserved: keys(&self.pool_reserved)?,
                seat_reserved: keys(&self.seat_reserved)?,
                corridors: keys(&self.corridors)?,
            })
        }
    }

    impl Rows {
        /// Every stake key whose stake, reservation or pooled flow the block
        /// may have moved: what the cover index's certificate reads its delta
        /// from.
        pub(in crate::invariants) fn cover_arcs(&self) -> BTreeSet<(usize, usize)> {
            let mut arcs = self.edges.clone();
            arcs.extend(self.reserved.iter().copied());
            arcs.extend(self.pool_reserved.iter().copied());
            arcs
        }
    }

    pub(in crate::invariants) enum Outcome {
        Checked(Result<(), Violation>),
        /// The delta cannot be read as a proof here; run the whole audit.
        Whole,
    }

    macro_rules! fail {
        ($($t:tt)*) => { return Outcome::Checked(Err(Violation(format!($($t)*)))) };
    }
    macro_rules! whole {
        ($e:expr) => {
            match $e {
                Some(v) => v,
                None => return Outcome::Whole,
            }
        };
    }

    /// Every atom a written row names, re-checked on the state after the
    /// block; the aggregates moved by each row's before and after.
    pub(in crate::invariants) fn audit(state: &State, rows: &Rows, cache: &mut AuditCache) -> Outcome {
        if let Err(e) = super::id_space_holds(state) {
            fail!("{e}");
        }
        if let Err(e) = super::pauses_hold(state) {
            fail!("{e}");
        }
        if let Err(e) = super::proposals_hold(state) {
            fail!("{e}");
        }
        // The corridors the block moved, each whole, and the send in flight
        // of every contract row it wrote, indexed where it should be.
        if let Err(e) = super::corridors_hold_for(state, rows.corridors.iter(), rows.contracts.keys().copied()) {
            fail!("{e}");
        }
        let agg = &mut cache.agg;
        if let Err(e) = super::heights_hold(state, rows.corridors.iter(), &mut agg.heights) {
            fail!("{e}");
        }
        let mut examined: u64 = 0;
        let mut debtors: BTreeSet<MemberId> = BTreeSet::new();
        let mut arcs: BTreeSet<(usize, usize)> = rows.reserved.clone();
        let mut seat_arcs: BTreeSet<(usize, usize)> = rows.seat_reserved.clone();

        // --- obligations ------------------------------------------------
        for (id, before) in &rows.contracts {
            examined += 1;
            if let Some(b) = before {
                whole!(agg.contract(b, false));
                debtors.insert(b.debtor);
                arcs.extend(b.held.edges.iter().map(|&(k, _)| k));
            }
            let Some(c) = state.contracts.get(id) else { continue };
            if c.debtor == c.creditor && !matches!(c.owed, crate::types::Owed::Community | crate::types::Owed::Levy) {
                fail!("contract {} has member {} on both sides", c.id, c.debtor);
            }
            if let Err(v) = super::guarantee_row(state, c)
                .and_then(|()| super::carried_row(state, c))
                .and_then(|()| super::amounts_row(c))
            {
                return Outcome::Checked(Err(v));
            }
            // A purchase from the debtor's side of its window: the row was not
            // written, and the window is spent by its first purchase.
            if c.owed == crate::types::Owed::Purchase {
                if let Some(m) = state.members.get(&c.debtor) {
                    if let Err(e) = super::stood_row(state, c.debtor, m, true) {
                        fail!("{e}");
                    }
                }
            }
            if !live(c) && c.outstanding != 0 {
                fail!("closed contract {} carries outstanding {}", c.id, c.outstanding);
            }
            match &c.arb {
                Some(t) => {
                    if c.arb_attestations.keys().any(|a| !t.arbiters.contains(a)) {
                        fail!("contract {}: non-panel attestation", c.id);
                    }
                }
                None => {
                    if !c.arb_attestations.is_empty() {
                        fail!("contract {}: attestations without terms", c.id);
                    }
                }
            }
            if let Err(v) = super::pooled_row(state, c).and_then(|()| super::cover_row(state, c)) {
                return Outcome::Checked(Err(v));
            }
            whole!(agg.contract(c, true));
            debtors.insert(c.debtor);
            arcs.extend(c.held.edges.iter().map(|&(k, _)| k));
            // A hold that is not a flow withdraws the witness, and with it
            // the only proof of invariant 1 this path has.
            if c.covered && live(c) && !super::holds_are_flows(&[(c.debtor, &c.held)]) {
                return Outcome::Whole;
            }
        }

        // --- accounts -----------------------------------------------------
        let mut consensus_touched: BTreeSet<Key> = BTreeSet::new();
        for (&id, before) in &rows.members {
            examined += 1;
            let now = state.members.get(&id);
            let Some(m) = now else {
                if before.is_some() {
                    // Edges, seats and obligations name members from the
                    // other side, and nothing indexes them that way.
                    return Outcome::Whole;
                }
                continue;
            };
            if let Some(b) = before {
                whole!(agg.member(id, b, false));
            }
            whole!(agg.member(id, m, true));
            debtors.insert(id);
            if let Err(e) = super::balance_row(state, id, m) {
                fail!("{e}");
            }
            if let Err(e) = super::legs_row(state, id, m) {
                fail!("{e}");
            }
            if let Err(e) = super::sold_row(state, id, m) {
                fail!("{e}");
            }
            if let Err(e) = super::corridor_member_row(state, id, m) {
                fail!("{e}");
            }
            if let Err(e) = super::tallies_row(state, id, m) {
                fail!("{e}");
            }
            if let Err(e) = super::count_row(state, id, m) {
                fail!("{e}");
            }
            if let Err(e) = super::exit_row(state, id, m) {
                fail!("{e}");
            }
            if let Err(e) = super::wait_row(state, id, m) {
                fail!("{e}");
            }
            if m.seat.as_ref().is_some_and(|s| s.stood.is_some()) {
                let bought = whole!(super::bought_by_index(state, id));
                if let Err(e) = super::stood_row(state, id, m, bought) {
                    fail!("{e}");
                }
            }
            // The keys this row held before the block and holds after: each is
            // asked of the aggregate once every written row has moved it, since
            // two rows that swap a key stand on one between the two.
            consensus_touched.extend(before.iter().flat_map(|b| b.consensus_key));
            consensus_touched.extend(m.consensus_key);
            // A pair this row forgot, from its leg's side: a leg owed back to
            // the levy keeps its pair while it owes (`cover_row`), and the leg
            // was not written.
            for &(leg, _) in before.iter().flat_map(|b| b.legs.iter()) {
                if m.legs.iter().any(|&(l, _)| l == leg) {
                    continue;
                }
                if let Some(c) = state.contracts.get(&leg) {
                    if let Err(v) = super::cover_row(state, c) {
                        return Outcome::Checked(Err(v));
                    }
                }
            }

            // Listing symmetry. A: `y` in x's beneficiaries (y != x) needs x
            // in y's supporters. B: `y` in x's supporters needs x in y's
            // beneficiaries. The atoms naming `id` are its own, over its
            // lists now, and the other side's, which — true before, with the
            // other row unwritten — can only name `id` through its lists
            // before.
            let was = before.as_ref();
            for y in m.beneficiaries.keys() {
                if *y != id && !supports(state, *y, id) {
                    fail!("listing edge {id}->{y} missing reverse");
                }
            }
            for y in &m.supporters_of {
                if !lists(state, *y, id) {
                    fail!("reverse edge {y}->{id} missing listing");
                }
            }
            for y in was.iter().flat_map(|b| b.supporters_of.iter()) {
                if *y != id && lists(state, *y, id) && !m.supporters_of.contains(y) {
                    fail!("listing edge {y}->{id} missing reverse");
                }
            }
            for y in was.iter().flat_map(|b| b.beneficiaries.keys()) {
                if supports(state, *y, id) && !m.beneficiaries.contains_key(y) {
                    fail!("reverse edge {id}->{y} missing listing");
                }
            }

            // The key index, from this row's side: every key it holds is
            // indexed to it, and every key it held that the index still
            // names it for, it still holds.
            if m.retired_keys.iter().any(|k| m.has_key(k)) {
                fail!("member {id} signs with a key it retired");
            }
            if m.status != MemberStatus::Exited {
                for key in m.keys.iter().chain(m.retired_keys.iter()) {
                    match state.key_index.get(key) {
                        Some(owner) if *owner == id => {}
                        Some(owner) => fail!("key held by member {id} is indexed to member {owner}"),
                        None => fail!("member {id} holds a key absent from the index"),
                    }
                }
            }
            for key in was
                .iter()
                .flat_map(|b| b.keys.iter().chain(b.retired_keys.iter()))
                .chain(m.keys.iter())
                .chain(m.retired_keys.iter())
            {
                if state.key_index.get(key) == Some(&id) && !m.holds_key(key) {
                    fail!("key index stale for member {id}");
                }
            }
            // The address is fixed at seating: no transition moves it.
            if let Some(b) = was {
                if b.address != m.address {
                    fail!("member {id}'s address moved");
                }
            }
            if let Some(ck) = m.consensus_key {
                if let Some(owner) = state.key_index.get(&ck) {
                    fail!("validator {id}'s consensus key is member {owner}'s member key");
                }
            }

            if let Some(seat) = &m.seat {
                if !state.members.contains_key(&seat.sponsor) {
                    fail!("invariant 7: a seat names sponsor {}, who is not a member", seat.sponsor);
                }
                if !super::holds_are_flows(&[(seat.sponsor, &seat.held)]) {
                    fail!("invariant 7: a seat's hold is not a flow to its sponsor");
                }
                seat_arcs.extend(seat.held.edges.iter().map(|&(k, _)| k));
            }
            // A row's seat never changes sponsor, and a row that goes takes
            // the whole audit, so the buyer's side is the one to read here.
            if let Err(e) = super::drawn_names_its_seats(state, m) {
                fail!("{e}");
            }
            // And the sponsor's record from this row's side: a seat that
            // forgot its seller leaves the buyer recording a row that is
            // no longer drawn, and the buyer was not written.
            // One entry, the one naming this row, and never the whole map.
            for seat in m.seat.iter().chain(was.and_then(|b| b.seat.as_ref())) {
                let Some(seller) = seat.drawn_for else { continue };
                let names_this = state.members.get(&seat.sponsor).and_then(|b| b.drawn.get(&seller)) == Some(&id);
                let carries = m
                    .seat
                    .as_ref()
                    .is_some_and(|s| s.sponsor == seat.sponsor && s.drawn_for == Some(seller));
                if names_this && !carries {
                    fail!(
                        "invariant 7: member {} records a seat drawn for {seller} on row {id}, which it does not carry",
                        seat.sponsor
                    );
                }
            }
            // And what this row's record NAMED before the block, from the
            // rows it named: a record dropped while its seat stands is the
            // pair cap lifted.
            for (_, row) in was.iter().flat_map(|b| b.drawn.iter()) {
                if let Some(r) = state.members.get(row) {
                    if let Err(e) = super::drawn_is_recorded(state, r) {
                        fail!("{e}");
                    }
                }
            }
            if let Some(seat) = was.and_then(|b| b.seat.as_ref()) {
                seat_arcs.extend(seat.held.edges.iter().map(|&(k, _)| k));
            }
        }

        for ck in &consensus_touched {
            let mut who = agg.consensus.get(ck).into_iter().flatten();
            if let (Some(first), Some(second)) = (who.next(), who.next()) {
                fail!("members {first} and {second} hold the same consensus key");
            }
        }

        // --- the key index, from the key's side -----------------------------
        for (key, before) in &rows.key_index {
            examined += 1;
            let now = state.key_index.get(key);
            if let Some(id) = now {
                if !state.members.get(id).is_some_and(|m| m.has_key(key)) {
                    fail!("key index stale for member {id}");
                }
                if let Some(owner) = agg.consensus.get(key).and_then(|who| who.iter().next()) {
                    fail!("validator {owner}'s consensus key is member {id}'s member key");
                }
            }
            // The member the key used to be indexed to, if it still holds it.
            if let Some(old) = before {
                if now != Some(old) {
                    if let Some(m) = state.members.get(old) {
                        if m.status != MemberStatus::Exited && m.keys.contains(key) {
                            match now {
                                Some(owner) => fail!("key held by member {old} is indexed to member {owner}"),
                                None => fail!("member {old} holds a key absent from the index"),
                            }
                        }
                    }
                }
            }
        }

        // --- the stake graph --------------------------------------------------
        for &(c, d) in &rows.edges {
            examined += 1;
            if let Some(&p) = state.edges.parts().get(&(c, d)) {
                if p == 0 || p as u64 >= edet_kernel::flow::STAKE_SUB_UNITS || !state.edges.contains_key(&(c, d)) {
                    fail!("invariant 3: stake part {p} below {c}->{d}, which cannot carry it");
                }
            }
            if let Some(&w) = state.edges.get(&(c, d)) {
                if w == 0 {
                    fail!("invariant 3: empty stake edge {c}->{d}");
                }
                if c == d {
                    fail!("invariant 3: self-stake at {c}");
                }
                for x in [c, d] {
                    if !state.members.contains_key(&(x as MemberId)) {
                        fail!("invariant 3: stake edge {c}->{d} names unknown account {x}");
                    }
                }
            }
            arcs.insert((c, d));
        }
        // --- the pool: its mirror moved by what the block wrote -------------
        let mut nodes: BTreeSet<usize> = debtors.iter().map(|&d| d as usize).collect();
        for &key in &rows.pool_reserved {
            examined += 1;
            agg.pool_arc(key, state.pool_reserved.get(&key).copied().unwrap_or(0));
            nodes.insert(key.0);
            nodes.insert(key.1);
            arcs.insert(key);
        }
        let seeds: BTreeSet<usize> = state.pool_committed.keys().chain(agg.pool_seed.keys()).copied().collect();
        for u in seeds {
            let now = state.pool_committed.get(&u).copied().unwrap_or(0);
            if agg.pool_seed.get(&u).copied().unwrap_or(0) != now {
                agg.pool_seed_to(u, now);
                nodes.insert(u);
            }
        }
        for v in nodes {
            examined += 1;
            let balance = agg.pool_balance.get(&v).copied().unwrap_or(0);
            let draws = agg.pooled.get(&v).copied().unwrap_or(0) as i128;
            if balance != draws {
                fail!("invariant 2: the pool delivers {balance} at {v}, whose claims draw {draws}");
            }
        }
        for key in &arcs {
            examined += 1;
            let fixed = agg.reserved.get(key).copied().unwrap_or(0);
            let pooled = state.pool_reserved.get(key).copied().unwrap_or(0);
            let want = fixed.checked_add(pooled);
            if state.reserved.get(key).copied().unwrap_or(0) != whole!(want) {
                fail!(
                    "invariant 2: arc {}->{} reserves {:?} where the obligations hold {fixed} and the pool {pooled}",
                    key.0,
                    key.1,
                    state.reserved.get(key)
                );
            }
            let r = state.reserved.get(key).copied().unwrap_or(0);
            let stake = state.edges.get(key).copied().unwrap_or(0);
            if r > stake {
                fail!("invariant 4: {}->{} reserves {r} against a stake of {stake}", key.0, key.1);
            }
        }
        for key in &seat_arcs {
            examined += 1;
            if state.seat_reserved.get(key) != agg.seat_reserved.get(key) {
                fail!("invariant 7: seat arc {}->{} does not match the seats that hold it", key.0, key.1);
            }
        }

        // --- conservation, per debtor the block moved ---------------------------
        for d in &debtors {
            examined += 1;
            let book = agg.book.get(d).copied().unwrap_or(0);
            match state.members.get(d) {
                Some(m) if m.debt_out as u128 == book => {}
                Some(m) => fail!("member {d}: cached debt {} vs book {book}", m.debt_out),
                None if book == 0 => {}
                None => fail!("conservation: {book} owed by {d}, who is not a member"),
            }
            let defaulted = agg.in_default.get(d).copied().unwrap_or(0);
            if let Some(m) = state.members.get(d) {
                if m.rep.open_default as u128 != defaulted {
                    fail!("member {d}: open default {} vs {defaulted} the book has expired", m.rep.open_default);
                }
            }
        }

        // --- what is sized by the seed members and the validators, whole -------
        for (id, &forfeit) in &state.forfeit_reserve {
            if !state.members.contains_key(id) {
                fail!("forfeit reserve for unknown member {id}");
            }
            if forfeit == 0 {
                fail!("forfeit reserve of nothing kept for member {id}");
            }
        }
        for id in state.seed_members.keys() {
            if !state.members.contains_key(id) {
                fail!("seed member {id} is not a member");
            }
        }
        if let Err(e) = super::seed_roll_fits(state) {
            fail!("{e}");
        }
        for (v, &power) in &state.validators {
            if let Err(e) = super::validator_power(*v, power) {
                fail!("{e}");
            }
            match state.members.get(v) {
                Some(m) if m.status == MemberStatus::Active && m.consensus_key.is_some() => {}
                Some(m) if m.status != MemberStatus::Active => fail!("validator {v} not an active member"),
                Some(_) => fail!("validator {v} has no consensus key"),
                None => fail!("validator {v} not an active member"),
            }
        }
        let seeds: BTreeSet<usize> = state
            .committed
            .keys()
            .chain(agg.committed.keys())
            .chain(state.pool_committed.keys())
            .copied()
            .collect();
        for u in seeds {
            let fixed = agg.committed.get(&u).copied().unwrap_or(0);
            let pooled = state.pool_committed.get(&u).copied().unwrap_or(0);
            if state.committed.get(&u).copied().unwrap_or(0) != whole!(fixed.checked_add(pooled)) {
                fail!("invariant 2: committed does not match what the obligations and the pool hold");
            }
        }
        for u in state.seed_members.keys() {
            if agg.pooled.get(&(*u as usize)).is_some_and(|&d| d > 0) {
                fail!("seed member {u} draws on the pool");
            }
        }
        let committed_total: u128 = state.committed.values().map(|&v| v as u128).sum();
        if committed_total != agg.covered {
            fail!("invariant 2: {committed_total} committed against {} covered", agg.covered);
        }
        let lifted = state.lifted_by_seed();
        for (&u, &drawn) in &state.committed {
            let seed = state.seed_members.get(&(u as MemberId)).copied().unwrap_or(0);
            let drawn = drawn.saturating_sub(lifted.get(&u).copied().unwrap_or(0));
            if drawn > seed {
                fail!("invariant 5: {drawn} committed through seed member {u} against a seed of {seed}");
            }
        }
        if state.seat_committed != agg.seat_committed {
            fail!("invariant 7: seat_committed does not match what the seats hold");
        }
        let positive = agg.positive + state.recovered as u128;
        if positive != agg.community {
            fail!("balances: {} held against {} owed to the community", positive, agg.community);
        }
        cache.rows += examined;
        Outcome::Checked(Ok(()))
    }

    /// Whether `y` is a member listing `x` among its supporters.
    fn supports(state: &State, y: MemberId, x: MemberId) -> bool {
        state.members.get(&y).is_some_and(|m| m.supporters_of.contains(&x))
    }

    /// Whether `y` is a member listing `x` among its beneficiaries.
    fn lists(state: &State, y: MemberId, x: MemberId) -> bool {
        state.members.get(&y).is_some_and(|m| m.beneficiaries.contains_key(&x))
    }
}
