//! The capacity invariants: holds are flows, and the pooled and cover rows
//! route through the pool.

use crate::state::State;
use crate::types::{ContractStatus, MemberId, Owed};

use super::aggregates::{live, owes, Known};
use super::rows::drawn_names_its_seats;
use super::{AuditCache, Violation};

/// The invariants of the paper's §Verification that one replica can check —
/// the capacity model's own audit.
///
/// **Invariant 6, determinism, is not among them**, because one replica
/// re-running a query compares itself with itself: the clause that stood here
/// rebuilt the edge map "in reverse" into a `BTreeMap`, which is the same map,
/// and ran one query twice for two full maximum flows a block. Determinism is
/// a claim about two replicas, and the state root is where it is enforced:
/// a hold is stored, so a replica whose search took another path holds another
/// root, and the next proposal's `app_hash` stops it.
///
/// **Invariant 1 is evaluated over SETS, not singletons**, and that is not a
/// refinement. Every defect this model has carried was a bound asserted over a
/// set and tested over a singleton: one seed drawn by several debtors, a
/// reservation held along several hops, a seed withdrawn while several
/// obligations stood on it. A per-account check passes in every one of them —
/// one seed member of 2500 backing a hundred debtors lent 250,000 against a
/// true cut of 2500, and each debtor individually looked perfectly legal.
/// Test at the quantifier the theorem uses.
/// Is every outstanding hold a flow in its own right?
///
/// **This is what lets invariant 1 skip the family.** The clause asks
/// `drawn_into(S) <= GrossCapa(S)`, and `GrossCapa` is a MAXIMUM flow, so a
/// feasible flow of that value settles it without computing anything. Every
/// obligation already stores one. Feasibility needs arc usage inside the stake
/// (invariant 4), seed usage inside the declaration once the flow lifted from
/// each seed arc is taken from the holds (invariant 5, `State::lifted`), and
/// conservation, which is this.
///
/// **Per hold, not in aggregate, and the difference is load-bearing.** A
/// balanced aggregate does not attribute routes to obligations: two holds could
/// each mis-state which seed member reaches them and cancel each other out,
/// and `drawn_into` reads the per-obligation claim. Checked per hold, each
/// one's seed entries really are the sources of its own routes, so the
/// sub-flow sourced outside any `S`, less what is lifted, has exactly the value
/// `drawn_into(S)` reports.
///
/// Cheap: one pass over the arcs each obligation holds, which is the same data
/// invariant 2 has already walked. No query, and nothing that grows with `U`.
pub(super) fn holds_are_flows(live: &[(MemberId, &edet_kernel::flow::Held)]) -> bool {
    use std::collections::BTreeMap;
    for (debtor, h) in live {
        // Inflow positive, outflow negative; the debtor absorbs the whole
        // amount. A node left non-zero is flow that arrived and never left, or
        // left without arriving.
        let mut bal: BTreeMap<usize, i128> = BTreeMap::new();
        for &(u, a) in &h.seed {
            *bal.entry(u).or_insert(0) += a as i128;
        }
        for &((c, d), a) in &h.edges {
            *bal.entry(c).or_insert(0) -= a as i128;
            *bal.entry(d).or_insert(0) += a as i128;
        }
        *bal.entry(*debtor as usize).or_insert(0) -= h.amount() as i128;
        if bal.values().any(|&v| v != 0) {
            return false;
        }
    }
    true
}

/// The atoms of one row's pooled draw: only a live covered claim of a debtor
/// who declares no seed draws on the pool, and such a claim holds no arcs of
/// its own. A seed member drawing on the pool is the self-seeding a reroute
/// could reach (`flow::may_reroute`), so it is refused here as well as never
/// written.
pub(super) fn pooled_row(state: &State, c: &crate::types::Contract) -> Result<(), Violation> {
    // **The record of who stands behind a pooled claim** (`Contract.sources`):
    // the seed arcs its admitting search drew, ascending, each something,
    // summing to what the claim draws, and on no other row. What a pin takes
    // first is read off it, so a record that drifted from the draw would move
    // a loss as surely as a reroute did.
    let named: u128 = c.sources.iter().map(|&(_, a)| a as u128).sum();
    if named != c.pooled as u128
        || c.sources.iter().any(|&(_, a)| a == 0)
        || !c.sources.windows(2).all(|w| w[0].0 < w[1].0)
    {
        return Err(Violation(format!(
            "contract {} draws {} on the pool and records its sources as {:?}",
            c.id, c.pooled, c.sources
        )));
    }
    if c.pooled == 0 {
        return Ok(());
    }
    if !(c.covered && c.status == ContractStatus::Active) {
        return Err(Violation(format!("contract {} draws {} on the pool and is not live and covered", c.id, c.pooled)));
    }
    if !c.held.edges.is_empty() || !c.held.seed.is_empty() {
        return Err(Violation(format!("contract {} holds arcs of its own and draws on the pool", c.id)));
    }
    if c.pooled != c.covered_part() {
        return Err(Violation(format!(
            "contract {} covers {} and draws {} on the pool",
            c.id,
            c.covered_part(),
            c.pooled
        )));
    }
    if state.is_seed_member(c.debtor) {
        return Err(Violation(format!("contract {}: seed member {} draws on the pool", c.id, c.debtor)));
    }
    Ok(())
}

/// The atoms of one row's cover: **a live row holds exactly the part of
/// what it owes that is not the creditor's own**, `outstanding − uncovered`,
/// in integers; it is covered exactly when that is positive, and an uncovered
/// row holds nothing and is the creditor's in full. The per-row form of what
/// invariant 2 sums, so a hold that drifted from its debt is named at its row
/// rather than cancelled against another in the total.
pub(super) fn cover_row(state: &State, c: &crate::types::Contract) -> Result<(), Violation> {
    if c.uncovered > c.outstanding {
        return Err(Violation(format!("contract {}: {} uncovered of {} owed", c.id, c.uncovered, c.outstanding)));
    }
    // A leg is owed to the community and to nobody else: it holds nothing and
    // names its own debtor where a creditor would stand.
    if c.owed == Owed::Community && (c.covered || c.uncovered != c.outstanding || c.debtor != c.creditor) {
        return Err(Violation(format!("contract {} is owed to the community and holds or names a creditor", c.id)));
    }
    // A debt owed back to the levy is a seed member's leg the levy lent
    // (`sale::levy_legs`): the same shape, owed to the holders the levy took
    // from rather than to the community, so it names its own debtor, holds
    // nothing and is uncovered; and while it still owes it is the leg of a
    // pair its debtor keeps, so no row owed back to the levy, wholly or in
    // part, names a debtor that stood behind nobody.
    if c.owed == Owed::Levy && (c.covered || c.uncovered != c.outstanding || c.debtor != c.creditor) {
        return Err(Violation(format!("contract {} is owed back to the levy and holds or names a creditor", c.id)));
    }
    // **What the levy lent is part of a leg past its date** (`Contract.lent`,
    // `sale::levy_legs`): never more than the leg owes, on no row but a leg,
    // only once the leg is in default, and all of it on a row owed back to
    // the levy, which is a leg lent whole.
    if c.lent > c.outstanding {
        return Err(Violation(format!("contract {} has {} lent of {} owed", c.id, c.lent, c.outstanding)));
    }
    if c.lent > 0 && !(matches!(c.owed, Owed::Community | Owed::Levy) && c.status == ContractStatus::Expired) {
        return Err(Violation(format!(
            "contract {} has {} lent and is no leg past its date ({:?}, {:?})",
            c.id, c.lent, c.owed, c.status
        )));
    }
    if c.owed == Owed::Levy && c.lent != c.outstanding {
        return Err(Violation(format!(
            "contract {} is owed back to the levy with {} of {} lent",
            c.id, c.lent, c.outstanding
        )));
    }
    // **A row owed to the community, or back to the levy, is a leg**: while it
    // owes, the pair of a leg and the piece it answers that its debtor keeps
    // (`Member.legs`). A purchase's cover is the other thing owed to the
    // community, and it holds its reservation (below); a row owed to the
    // community that is neither would be negative debt whose debt nothing
    // reserves and no default of a seed member answers for.
    if matches!(c.owed, Owed::Community | Owed::Levy)
        && owes(c)
        && !state
            .members
            .get(&c.debtor)
            .is_some_and(|m| m.legs.iter().any(|&(leg, _)| leg == c.id))
    {
        return Err(Violation(format!(
            "contract {} is owed to the community or back to the levy and is no leg member {} keeps",
            c.id, c.debtor
        )));
    }
    // A record of a purchase paid from a balance owes nothing and never did:
    // closed as written, holding nothing.
    if c.owed == Owed::Paid && (c.outstanding != 0 || c.covered || live(c) || c.held.amount() + c.pooled != 0) {
        return Err(Violation(format!("contract {} records a paid purchase and owes or holds", c.id)));
    }
    if !live(c) {
        return Ok(());
    }
    let holds = c.held.amount() + c.pooled;
    if c.covered {
        if holds == 0 || holds != c.covered_part() {
            return Err(Violation(format!(
                "contract {} covers {} of {} owed and holds {}",
                c.id,
                c.covered_part(),
                c.outstanding,
                holds
            )));
        }
    } else if holds != 0 || c.uncovered != c.outstanding {
        return Err(Violation(format!(
            "contract {} is uncovered, holds {} and leaves {} of {} to its creditor",
            c.id, holds, c.uncovered, c.outstanding
        )));
    }
    Ok(())
}

/// The pool as one hold per debtor, or the reason it is not a flow.
///
/// Each debtor's draw — the sum of `Contract.pooled` over its claims — is
/// taken out of a copy by `flow::withdraw`, debtors in ascending order.
/// Subtracting any route of a flow leaves a flow for what remains, so on a
/// pool that IS one every withdrawal succeeds and what is left carries no
/// seed and is conserved at every node: circulations, which reach nobody.
/// On a pool that is not one, some withdrawal fails or the rest is not
/// closed. Deterministic, like the withdrawal.
fn pool_routes(state: &State) -> Result<std::collections::BTreeMap<MemberId, edet_kernel::flow::Held>, Violation> {
    use edet_kernel::flow;
    use std::collections::BTreeMap;
    let mut drawn: BTreeMap<MemberId, u64> = BTreeMap::new();
    for c in state.contracts.values() {
        if c.pooled > 0 {
            let d = drawn.entry(c.debtor).or_insert(0);
            *d = d
                .checked_add(c.pooled)
                .ok_or_else(|| Violation("a pooled draw overflowed".into()))?;
        }
    }
    let pool = flow::Flow { arcs: (*state.pool_reserved).clone(), seed: state.pool_committed.clone() };
    let (mut total, mut rest) = (pool.clone(), pool);
    let mut out = BTreeMap::new();
    for (&debtor, &amount) in &drawn {
        let taken = flow::withdraw(
            state.edges.graph(),
            &mut total.arcs,
            &mut total.seed,
            rest.as_pool(),
            debtor as usize,
            amount,
        )
        .ok_or_else(|| Violation(format!("invariant 2: the pool does not deliver {amount} to debtor {debtor}")))?;
        out.insert(debtor, taken.held);
    }
    if !rest.seed.is_empty() {
        return Err(Violation("invariant 2: the pool commits seed that reaches no debtor".into()));
    }
    let mut balance: BTreeMap<usize, i128> = BTreeMap::new();
    for (&(c, d), &f) in &rest.arcs {
        *balance.entry(d).or_insert(0) += f as i128;
        *balance.entry(c).or_insert(0) -= f as i128;
    }
    if let Some((v, b)) = balance.iter().find(|(_, &b)| b != 0) {
        return Err(Violation(format!("invariant 2: the pool is not conserved at {v} ({b})")));
    }
    Ok(out)
}

pub(super) fn capacity_invariants(state: &State, mut cache: Option<&mut AuditCache>) -> Result<(), Violation> {
    use edet_kernel::flow;
    use std::collections::{BTreeMap, BTreeSet};

    // Every live covered obligation, and exactly what it holds. Expired ones
    // count: a default does not release the flow it committed, which is the
    // whole of why stealing through one costs 1.00x and cannot be repeated.
    let live_rows: Vec<&crate::types::Contract> = state
        .contracts
        .values()
        .map(|c| &**c)
        .filter(|c| c.covered && matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
        .collect();
    for c in state.contracts.values() {
        pooled_row(state, c)?;
        cover_row(state, c)?;
    }
    // The pool, taken apart into one hold per debtor it serves: the proof it
    // is a flow delivering each debtor exactly what its claims draw, and the
    // attribution to seeds that invariant 1 reads for them.
    let pool_holds = pool_routes(state)?;
    let live: Vec<(MemberId, &flow::Held)> = live_rows
        .iter()
        .map(|c| (c.debtor, &c.held))
        .chain(pool_holds.iter().map(|(&d, h)| (d, h)))
        .collect();

    // --- 2. Reservation conservation -------------------------------------
    // The two views of one fact: `reserved` and `committed` are a cache of
    // every outstanding `Held`, and nothing else may write them. Exact
    // equality, in integer minor units — not "close", because the moment they
    // are allowed to drift the capacity query stops describing the ledger.
    //
    // **Summed in `u128`**, as every sum of amounts here is: a corrupt state
    // whose holds sum past a `u64` is a violation this clause NAMES, never an
    // overflow under `overflow-checks` before it reports. The delta path adds
    // with `checked_add` and falls back to this one, so this is where such a
    // state ends up.
    fn same<'a, K: Ord + 'a>(want: &BTreeMap<K, u128>, have: impl ExactSizeIterator<Item = (&'a K, &'a u64)>) -> bool {
        want.len() == have.len() && want.iter().zip(have).all(|((a, x), (b, y))| a == b && *x == *y as u128)
    }
    let total = |m: &BTreeMap<usize, u64>| m.values().map(|&v| v as u128).sum::<u128>();
    let mut want_reserved: BTreeMap<(usize, usize), u128> = BTreeMap::new();
    let mut want_committed: BTreeMap<usize, u128> = BTreeMap::new();
    for c in &live_rows {
        for &(key, amount) in &c.held.edges {
            *want_reserved.entry(key).or_insert(0) += amount as u128;
        }
        for &(u, amount) in &c.held.seed {
            *want_committed.entry(u).or_insert(0) += amount as u128;
        }
    }
    for (&key, &amount) in state.pool_reserved.iter() {
        *want_reserved.entry(key).or_insert(0) += amount as u128;
    }
    for (&u, &amount) in &state.pool_committed {
        *want_committed.entry(u).or_insert(0) += amount as u128;
    }
    want_reserved.retain(|_, v| *v > 0);
    want_committed.retain(|_, v| *v > 0);
    if !same(&want_reserved, state.reserved.iter()) {
        return Err(Violation(format!(
            "invariant 2: reserved is {} arcs against {} the obligations hold",
            state.reserved.len(),
            want_reserved.len()
        )));
    }
    if !same(&want_committed, state.committed.iter()) {
        return Err(Violation(format!(
            "invariant 2: committed {} against {} the obligations hold",
            total(&state.committed),
            want_committed.values().sum::<u128>()
        )));
    }
    // Every covered unit crosses exactly one seed arc, so the seed side IS
    // the community's outstanding covered credit.
    let booked: u128 = state
        .contracts
        .values()
        .filter(|c| c.covered && matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
        .map(|c| c.covered_part() as u128)
        .sum();
    let committed_total = total(&state.committed);
    if committed_total != booked {
        return Err(Violation(format!("invariant 2: {committed_total} committed against {booked} covered")));
    }

    // --- 3. Stake bound ---------------------------------------------------
    // The height-pinned form — no edge above the staking creditor's capacity
    // AT THE ACCEPTING HEIGHT — is enforced where it is written (`flow::stake`
    // caps by `conferrable`) and cannot be re-derived here: a creditor's own
    // backing legitimately moves after they place a stake, so an edge sitting
    // above their present capacity is ordinary rather than wrong. What stored
    // state can be held to is that every edge names real accounts and carries
    // something, which is what the flow builder assumes.
    // What a stake carries below its reading is less than a unit, and stands
    // only beside a stake that is there (`flow::Remainders`).
    for (&(c, d), &p) in state.edges.parts() {
        if p == 0 || p as u64 >= edet_kernel::flow::STAKE_SUB_UNITS || !state.edges.contains_key(&(c, d)) {
            return Err(Violation(format!("invariant 3: stake part {p} below {c}->{d}, which cannot carry it")));
        }
    }
    let known = Known::of(state);
    for (&(c, d), &w) in &state.edges {
        if w == 0 {
            return Err(Violation(format!("invariant 3: empty stake edge {c}->{d}")));
        }
        if c == d {
            return Err(Violation(format!("invariant 3: self-stake at {c}")));
        }
        for x in [c, d] {
            if !known.holds(x) {
                return Err(Violation(format!("invariant 3: stake edge {c}->{d} names unknown account {x}")));
            }
        }
    }

    // --- 4. Decay floor ---------------------------------------------------
    // No edge below its live reservation. The debt did not shrink because the
    // evidence aged, so the collateral behind it may not either — without this
    // decay silently releases collateral from under outstanding obligations,
    // and free capacity reappears that nothing is behind.
    for (key, &r) in &state.reserved {
        let stake = state.edges.get(key).copied().unwrap_or(0);
        if r > stake {
            return Err(Violation(format!(
                "invariant 4: {}->{} reserves {r} against a stake of {stake}",
                key.0, key.1
            )));
        }
    }

    // --- 5. Seed floor --------------------------------------------------
    // No seed member's seed below the flow committed through it (§Stability),
    // less what its defaults' legs no longer owe (`State::lifted`). A
    // withdrawal is decay applied to a source arc and takes the same floor.
    let lifted = state.lifted_by_seed();
    for (&u, &drawn) in &state.committed {
        let seed = state.seed_members.get(&(u as MemberId)).copied().unwrap_or(0);
        let drawn = drawn.saturating_sub(lifted.get(&u).copied().unwrap_or(0));
        if drawn > seed {
            return Err(Violation(format!(
                "invariant 5: {drawn} committed through seed member {u} against a seed of {seed}"
            )));
        }
    }

    // --- 7. Seat conservation ---------------------------------------------
    // The seat maps are a cache of what the live seats hold, exactly as
    // `reserved` and `committed` are a cache of what the obligations hold, and
    // nothing else may write them. Every seat is a flow from the seed to its
    // sponsor, and a sponsor is a member — which the sweep keeps true by never
    // retiring a row that sponsors a live seat (`apply::retire_empty_rows`).
    //
    // **Three things are deliberately NOT claimed, and each is a load-bearing
    // absence.** `seat_reserved(e) <= edges(e)` is FALSE by design: `decay`
    // floors an edge at its CREDIT reservation and at nothing else, so the
    // stake under a seat fades while the seat stays spent — and flooring it
    // here would hand a sponsor 500.00 of permanent capacity for 25 seats,
    // which is the exploit rather than the fix. `seat_committed(u) <=
    // seed(u)` is absent for the same reason pointed at the source arc: a
    // seed member must never be priced out of lowering what they stand behind,
    // and a seat is a spent budget rather than a liability, so a lowered
    // declaration leaves the rows it already seated exactly where they are.
    //
    // And a seat's SIZE is not compared to anything here, in either direction.
    // Both bounds are properties of the write: `reserve_seat` takes exactly one
    // seat unit at the unit in force, and no transition gives one back. Two
    // lawful acts then move a stored seat away from the live unit — a
    // re-denomination floors every route, so a seat can hold a minor unit less
    // than it took, and `SeatFraction` moves the unit itself, so seats taken
    // under different units coexist for the life of their rows. A clause
    // comparing a stored seat against the live price halted every node on the
    // first downward amendment of the dial that moves the seat count. `tests/seats.rs` measures the count the rule allows and holds the
    // audit clean across both acts.
    let seats: Vec<(MemberId, &flow::Held)> = state
        .members
        .values()
        .filter_map(|m| m.seat.as_ref().map(|s| (s.sponsor, &s.held)))
        .collect();
    for (sponsor, _) in &seats {
        if !state.members.contains_key(sponsor) {
            return Err(Violation(format!("invariant 7: a seat names sponsor {sponsor}, who is not a member")));
        }
    }
    if !holds_are_flows(&seats) {
        return Err(Violation("invariant 7: a seat's hold is not a flow to its sponsor".into()));
    }
    for m in state.members.values() {
        drawn_names_its_seats(state, m).map_err(Violation)?;
    }
    let mut want_seat_reserved: BTreeMap<(usize, usize), u128> = BTreeMap::new();
    let mut want_seat_committed: BTreeMap<usize, u128> = BTreeMap::new();
    for (_, held) in &seats {
        for &(key, amount) in &held.edges {
            *want_seat_reserved.entry(key).or_insert(0) += amount as u128;
        }
        for &(u, amount) in &held.seed {
            *want_seat_committed.entry(u).or_insert(0) += amount as u128;
        }
    }
    want_seat_reserved.retain(|_, v| *v > 0);
    want_seat_committed.retain(|_, v| *v > 0);
    if !same(&want_seat_reserved, state.seat_reserved.iter()) {
        return Err(Violation(format!(
            "invariant 7: seat_reserved is {} arcs against {} the seats hold",
            state.seat_reserved.len(),
            want_seat_reserved.len()
        )));
    }
    if !same(&want_seat_committed, state.seat_committed.iter()) {
        return Err(Violation(format!(
            "invariant 7: seat_committed {} against {} the seats hold",
            total(&state.seat_committed),
            want_seat_committed.values().sum::<u128>()
        )));
    }

    // --- 1. Cut bound, over sets ------------------------------------------
    // For every set checked: the flow committed INTO that set, drawn from
    // seed members outside it, never exceeds that set's capacity measured on a
    // pristine residual.
    //
    // Which sets. Checking every subset is exponential, so the audit checks
    // the ones the theorem is actually about: all debtors carrying covered credit together,
    // and — for each seed member — everyone drawing through them. That second
    // family is precisely the scene the singleton check was blind to, and it
    // costs one flow query per seed member.
    //
    // **Those sets are small and that is not why this is affordable.** "A set
    // small by design" reads as a statement about the price and is a statement
    // about the sets: a cut is a max-flow over the WHOLE edge map into the set,
    // so the query is a function of `E` and not of `|S|`. Measured at 20,000 accounts (`just cost`), one
    // cut costs 22.8 / 33.2 / 26.5 / 26.3 / 21.2 ms for sets of 1 / 10 / 100 /
    // 1,000 / 10,000 — flat, and cheaper for the larger ones, because more
    // sinks make the level graph shallower. What this family costs is `U`
    // queries of `O(E)` each, per committed block, on every validator.
    //
    // The book is indexed ONCE rather than re-scanned per set. `drawn` for a
    // set is a sum over the obligations of the accounts inside it, and the
    // obvious shape re-walks every live obligation and every one of its
    // seed arcs for each of the `U + 1` sets — `O(U x live)` passes for an
    // answer that touches only the set's own rows. That is invisible next to
    // `U` max-flows and it is the part that stays hot if those are ever made
    // cheaper. The remaining bound is honest rather than free:
    // where every debtor draws through every seed member the two shapes meet,
    // because then each set really is the whole book.
    let mut by_debtor: BTreeMap<MemberId, Vec<&flow::Held>> = BTreeMap::new();
    let mut by_seed_member: BTreeMap<usize, BTreeSet<MemberId>> = BTreeMap::new();
    for (debtor, held) in &live {
        by_debtor.entry(*debtor).or_default().push(held);
        for &(u, _) in &held.seed {
            by_seed_member.entry(u).or_default().insert(*debtor);
        }
    }

    // What a set owes that the community covers — counting only the
    // seed reaching it from OUTSIDE, since a cut over the set does not
    // measure seed members within it. Anything else would compare two
    // different quantities and pass by accident.
    // **Less what a default no longer charges its seed** (`State::lifted`):
    // a piece's hold past what its leg owes is the defaulter's standing kept
    // consumed, and the seed it stands on is lifted for that part. The
    // witness still holds: each hold is a flow, and scaling each piece's
    // routes from one seed member down by what is lifted from that seed
    // member's arc leaves a flow whose seed usage is invariant 5's.
    let mut lifted_into: BTreeMap<MemberId, Vec<(usize, u64)>> = BTreeMap::new();
    for (piece, shares) in state.lifted() {
        if let Some(c) = state.contracts.get(&piece) {
            lifted_into.entry(c.debtor).or_default().extend(shares);
        }
    }
    let drawn_into = |inside: &BTreeSet<MemberId>| -> u128 {
        let outside = |u: usize| !inside.contains(&(u as MemberId));
        let held: u128 = inside
            .iter()
            .filter_map(|d| by_debtor.get(d))
            .flat_map(|held| held.iter())
            .flat_map(|held| held.seed.iter())
            .filter(|&&(u, _)| outside(u))
            .map(|&(_, a)| a as u128)
            .sum();
        let lifted: u128 = inside
            .iter()
            .filter_map(|d| lifted_into.get(d))
            .flat_map(|shares| shares.iter())
            .filter(|&&(u, _)| outside(u))
            .map(|&(_, a)| a as u128)
            .sum();
        held.saturating_sub(lifted)
    };

    // The witness settles every set at once, and it is offered to the cached
    // form only: `audit` is the definition and goes on computing every cut.
    // Computed eagerly, because the delta path that follows a clean audit
    // leans on it (see `AuditCache`).
    let witness = cache.is_some() && holds_are_flows(&live);
    if let Some(c) = cache.as_deref_mut() {
        c.witness = witness;
    }

    let mut sets: Vec<BTreeSet<MemberId>> = Vec::new();
    let all: BTreeSet<MemberId> = live.iter().map(|(d, _)| *d).collect();
    if !all.is_empty() {
        sets.push(all);
    }
    sets.extend(by_seed_member.into_values());

    let mut computed: u64 = 0;
    let mut violation: Option<Violation> = None;
    if !witness {
        for inside in sets {
            let drawn = drawn_into(&inside);
            // Ascending ledger order, because a BTreeSet iterates that way: the
            // answer must be a function of WHICH accounts are in the set and
            // never of the order anything was inserted.
            let set: Vec<MemberId> = inside.iter().copied().collect();
            // Measured on a PRISTINE residual. `capacity_of_set` nets out what
            // is already drawn, so comparing outstanding credit against it
            // compares a number with itself subtracted out — and reads zero at
            // exactly the moment the ceiling is fully and legitimately drawn.
            let cut = State::to_minor(state.gross_capacity_of_set(&set));
            computed += 1;
            if drawn > cut as u128 {
                violation = Some(Violation(format!(
                    "invariant 1: a set of {} accounts holds {drawn} against a cut of {cut}",
                    set.len()
                )));
                break;
            }
        }
    }
    if let Some(v) = violation {
        if let Some(c) = cache.as_deref_mut() {
            c.queries += computed;
        }
        return Err(v);
    }

    if let Some(c) = cache {
        c.queries += computed;
    }
    Ok(())
}
