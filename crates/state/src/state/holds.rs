//! The reservations on the flow network: the holds a covered obligation takes,
//! pins and releases, the stakes written behind them, and the re-denomination
//! of a hold route by route.

use edet_kernel::flow;

use crate::types::*;

use super::amounts::scale_minor;
use super::{Holds, State};

/// Re-denominate what one SEAT holds, at the route level.
///
/// A `Held` is a flow, not a list of numbers, and the difference shows the
/// moment anything divides one: flooring arc by arc leaves a node where three
/// arcs of 1 arrive and one of 3 departs holding 0 in and 1 out, which is no
/// longer a flow — and invariant 7 asks of every seat that it be one, because
/// that is what makes the net inward seat flow across a set's boundary equal
/// `unit x seats`. A path can be split at any value and every piece still is a
/// path, so the division happens there and conservation survives exactly.
///
/// An obligation's hold takes the same division (`rescale_held`), for the
/// same reason: floored arc by arc, a hold stops being a flow wherever two
/// routes merge on one arc, since `floor(aπ) + floor(bπ)` is one short of
/// `floor((a + b)π)` on a third of pairs, and a node then sends out a unit it
/// does not take in. Pinned into the pool, that unit is a pool nobody draws,
/// and invariant 2 halts every validator on a lawful re-denomination
/// (`tests/fuzz.rs`, seed 30; `a_re_denomination_keeps_every_hold_a_flow`).
/// Route by route the sum on an arc is at most the floored arc, the sum on a
/// seed entry at most the floored seed, and conservation is exact.
///
/// A hold that does not decompose is floored arc by arc. Nothing produces one:
/// `flow::reserve_with_own_seed` returns a flow and this preserves the
/// property, so the fallback is what keeps a corrupt hold a refusal at the
/// audit rather than a panic here.
pub(super) fn rescale_seat_held(held: &mut flow::Held, sponsor: usize, pi: f64) {
    match flow::decompose(held, sponsor) {
        Ok(mut d) => {
            for p in d.paths.iter_mut() {
                p.value = scale_minor(p.value, pi);
            }
            for c in d.cycles.iter_mut() {
                c.value = scale_minor(c.value, pi);
            }
            *held = flow::from_parts(&d.paths, &d.cycles);
        }
        Err(_) => rescale_held_by_arc(held, pi),
    }
}

/// Re-denominate what one obligation holds, route by route, so it stays a
/// flow (`rescale_seat_held` says why arc by arc it does not). A route that
/// rounds to nothing is dropped, which is safe in the only direction that
/// matters: the obligation ends up holding less than it did, never more.
///
/// The caller then reads the obligation's AMOUNT back off this, rather than
/// scaling the amount on its own — see `State::rescale`. Scaling both
/// independently makes them disagree by a minor unit, which halts the chain.
pub(super) fn rescale_held(held: &mut flow::Held, debtor: usize, pi: f64) {
    match flow::decompose(held, debtor) {
        Ok(mut d) => {
            for p in d.paths.iter_mut() {
                p.value = scale_minor(p.value, pi);
            }
            for c in d.cycles.iter_mut() {
                c.value = scale_minor(c.value, pi);
            }
            *held = flow::from_parts(&d.paths, &d.cycles);
        }
        Err(_) => rescale_held_by_arc(held, pi),
    }
}

/// The fallback for a hold that is not a flow: floored arc by arc, which the
/// audit then refuses as it refused the hold, rather than a panic here.
fn rescale_held_by_arc(held: &mut flow::Held, pi: f64) {
    for (_, amount) in held.edges.iter_mut() {
        *amount = scale_minor(*amount, pi);
    }
    for (_, amount) in held.seed.iter_mut() {
        *amount = scale_minor(*amount, pi);
    }
    held.edges.retain(|&(_, a)| a > 0);
    held.seed.retain(|&(_, a)| a > 0);
}

/// **The hold pinning `c` takes**, on the maps handed in: its draw withdrawn
/// from the pool and the total, routes from its sources first
/// (`flow::withdraw_preferring`), then re-taken as a fixed hold on the
/// residual that leaves, its sources' seed arcs drawn first and any other
/// only for the rest (`flow::reserve_preferring`), against the DECLARED seed
/// as every re-take is, since the claim is covered and moving nowhere. The
/// re-take carries the whole draw — the withdrawn routes fit the residual
/// they left — and where it would not, the withdrawn routes themselves are
/// held, which is the pin as the pool stood. `None`, the maps as they were,
/// only for a pool that does not deliver the draw. Returns the hold and what
/// was withdrawn, whose keys a journal marks.
fn pinned(
    graph: flow::Graph<'_>,
    seeds: &[(usize, u64)],
    n: usize,
    reserved: &mut flow::Reservations,
    committed: &mut flow::Committed,
    pool: flow::PoolMut<'_>,
    c: &Contract,
) -> Option<(flow::Held, flow::Withdrawn)> {
    let (debtor, amount) = (c.debtor as usize, c.pooled);
    let withdrawn = flow::withdraw_preferring(graph, reserved, committed, pool, debtor, amount, &c.sources)?;
    let retaken = flow::reserve_preferring(graph, reserved, committed, seeds, &c.sources, debtor, n, amount, amount);
    let held = match retaken {
        Some(h) if h.amount() == amount => h,
        other => {
            if let Some(h) = other {
                flow::release(reserved, committed, &h);
            }
            for &(key, a) in &withdrawn.held.edges {
                *reserved.entry(key).or_insert(0) += a;
            }
            for &(u, a) in &withdrawn.held.seed {
                *committed.entry(u).or_insert(0) += a;
            }
            withdrawn.held.clone()
        }
    };
    Some((held, withdrawn))
}

impl State {
    /// The total and the pool, copied, for a question asked on a copy.
    fn holds_copy(&self) -> Holds {
        Holds {
            held: flow::Flow { arcs: (*self.reserved).clone(), seed: self.committed.clone() },
            pool: flow::Flow { arcs: (*self.pool_reserved).clone(), seed: self.pool_committed.clone() },
        }
    }

    /// Hold flow against a new covered obligation. `None` — changing nothing —
    /// if no arrangement of the live credit can carry it, which is not an
    /// error: the obligation is then uncovered, and the creditor bears it alone
    /// (§Recourse).
    ///
    /// The caller MUST store what comes back on the obligation
    /// (`Contract::hold`): the arcs of a fixed hold, or the amount a pooled one
    /// draws. Both halves of the path are charged, stake edges and seed arcs
    /// alike, and settlement gives back precisely what was taken.
    pub fn reserve_capacity(&mut self, debtor: MemberId, amount: f64) -> Option<Taken> {
        self.reserve_capacity_minor(debtor, Self::to_minor(amount))
    }

    /// `reserve_capacity` in minor units — what every transition calls, since
    /// the amount has already crossed the boundary by the time it books.
    pub fn reserve_capacity_minor(&mut self, debtor: MemberId, want: u64) -> Option<Taken> {
        let seeds = self.seed_available();
        self.reserve_on(debtor, want, seeds, false, true)
    }

    /// [`State::reserve_capacity_minor`] of as much of `want` as the residual
    /// carries — `None` only when that is nothing. The reading every booking
    /// takes: a claim is covered up to capacity and uncovered above it, and
    /// `Taken::amount` says where the line fell.
    pub fn reserve_capacity_up_to_minor(&mut self, debtor: MemberId, want: u64) -> Option<Taken> {
        let seeds = self.seed_available();
        self.reserve_on(debtor, want, seeds, true, true)
    }

    /// Re-take a hold for a covered row that holds nothing — a path `rehold`
    /// keeps for a validator that may not panic — against the DECLARED seed.
    /// It is not new cover: the claim was covered, its creditor signed
    /// nothing, and a seed member's own borrowing since must not move it to
    /// the uncovered tier (`seed_available` says why new cover nets it).
    pub(crate) fn reserve_capacity_again_minor(&mut self, debtor: MemberId, want: u64) -> Option<Taken> {
        let seeds = self.seeds();
        // The DECLARED seed, not the vector the cover index's levels read:
        // today's search answers it.
        self.reserve_on(debtor, want, seeds, true, false)
    }

    /// A seed member's debt as a fixed hold, anybody else's on the pool.
    /// `partial` takes what the residual carries up to `want`; otherwise all
    /// of it or nothing. `indexed`: whether the cover index may answer, which
    /// it may for the seed vector new cover reads (`seed_available`) and a
    /// debtor who declares no seed (a seed member's own search leaves its own
    /// seed arc out, which no index level does).
    fn reserve_on(
        &mut self,
        debtor: MemberId,
        want: u64,
        seeds: Vec<(usize, u64)>,
        partial: bool,
        indexed: bool,
    ) -> Option<Taken> {
        if want == 0 {
            return Some(Taken::nothing());
        }
        let n = self.flow_n();
        // `raw_mut`, then touch exactly what came back. Both kernel calls
        // write the arcs they report and nothing else, so the keys are
        // namable — and `&mut` would mark the whole map, which is what the
        // root's `Stakes` leaves are built from.
        if self.is_seed_member(debtor) {
            let reserve = if partial { flow::reserve_up_to } else { flow::reserve };
            let held = reserve(
                self.edges.graph(),
                self.reserved.raw_mut(),
                &mut self.committed,
                &seeds,
                debtor as usize,
                n,
                want,
            )?;
            for &(key, _) in &held.edges {
                self.reserved.touch(&key);
            }
            return Some(Taken::Fixed(held));
        }
        let shift = if indexed {
            self.reserve_pooled_covered(debtor as usize, want, &seeds, partial)?
        } else {
            let reserve = if partial { flow::reserve_pooled_up_to } else { flow::reserve_pooled };
            reserve(
                self.edges.graph(),
                self.reserved.raw_mut(),
                &mut self.committed,
                flow::PoolMut { arcs: self.pool_reserved.raw_mut(), seed: &mut self.pool_committed },
                &seeds,
                debtor as usize,
                n,
                want,
                false,
            )?
        };
        for &(key, _) in &shift.arcs {
            self.reserved.touch(&key);
            self.pool_reserved.touch(&key);
        }
        // Every unit delivered crosses exactly one seed arc, and the arcs this
        // search drew are who stands behind it (`Contract.sources`).
        Some(Taken::Pooled(shift.seed.iter().map(|&(_, a)| a).sum(), shift.seed))
    }

    /// Give back exactly what a fixed hold took.
    pub(crate) fn release_capacity(&mut self, held: &flow::Held) {
        // The released arcs are the ones the obligation held, and `release`
        // touches no others — including the `retain` that drops an arc back
        // to nothing, which is a value change on a `Stakes` leaf and never a
        // leaf of its own.
        for &(key, _) in &held.edges {
            self.reserved.touch(&key);
        }
        flow::release(self.reserved.raw_mut(), &mut self.committed, held);
    }

    /// Give back what `c` holds, fixed or pooled — what a test tearing a row
    /// down asks. No transition does it in one step: a row is paid down, and
    /// `apply::rehold` follows it.
    #[cfg(test)]
    pub(crate) fn release_hold(&mut self, c: &Contract) {
        if c.pooled > 0 {
            let _ = self.withdraw_pooled(c.debtor, c.pooled);
        }
        if !c.held.edges.is_empty() || !c.held.seed.is_empty() {
            let held = c.held.clone();
            self.release_capacity(&held);
        }
    }

    /// Take `amount` of `debtor`'s pooled draw out of the pool and the total,
    /// as routes (`flow::withdraw`), marking every key written.
    pub(crate) fn withdraw_pooled(&mut self, debtor: MemberId, amount: u64) -> Option<flow::Held> {
        let out = flow::withdraw(
            self.edges.graph(),
            self.reserved.raw_mut(),
            &mut self.committed,
            flow::PoolMut { arcs: self.pool_reserved.raw_mut(), seed: &mut self.pool_committed },
            debtor as usize,
            amount,
        )?;
        for &(key, _) in out.held.edges.iter().chain(&out.cancelled) {
            self.reserved.touch(&key);
            self.pool_reserved.touch(&key);
        }
        Some(out.held)
    }

    /// What `c` holds: its own arcs if fixed, or — for a claim on the pool —
    /// what pinning it now would hold (`State::pin`), read on a copy. Which
    /// seed members stand behind a pooled claim is a fact only at the boundary
    /// that pins it; this is what that boundary would find today, from the
    /// claim's own sources first, so it does not turn on how the pool is
    /// arranged among the other claims.
    pub fn hold_of(&self, c: &Contract) -> flow::Held {
        if c.pooled == 0 {
            return c.held.clone();
        }
        let mut scratch = self.holds_copy();
        pinned(
            self.edges.graph(),
            &self.seeds(),
            self.flow_n(),
            &mut scratch.held.arcs,
            &mut scratch.held.seed,
            scratch.pool.as_pool(),
            c,
        )
        .map(|(held, _)| held)
        .unwrap_or_default()
    }

    /// **Pin a pooled claim**: take what it draws out of the pool and hold it
    /// as its own, fixed from here on, on the seed arcs the search that
    /// admitted it drew wherever they still reach it (`Contract.sources`,
    /// `pinned`). What a default does before its loss is allocated — the hold
    /// names the seed members who absorb it — and what a debtor becoming a
    /// seed member does to its own debts. On the live maps, every key written
    /// touched: the routes leaving the pool and the total, the hold joining
    /// the total.
    pub(crate) fn pin(&mut self, id: ContractId) {
        let Some(c) = self.contracts.get(&id).cloned() else { return };
        if c.pooled == 0 {
            return;
        }
        let (seeds, n) = (self.seeds(), self.flow_n());
        let Some((held, withdrawn)) = pinned(
            self.edges.graph(),
            &seeds,
            n,
            self.reserved.raw_mut(),
            &mut self.committed,
            flow::PoolMut { arcs: self.pool_reserved.raw_mut(), seed: &mut self.pool_committed },
            &c,
        ) else {
            return;
        };
        for &(key, _) in withdrawn.held.edges.iter().chain(&withdrawn.cancelled) {
            self.reserved.touch(&key);
            self.pool_reserved.touch(&key);
        }
        for &(key, _) in &held.edges {
            self.reserved.touch(&key);
        }
        if let Some(cm) = self.contracts.get_mut(&id) {
            cm.hold(Taken::Fixed(held));
        }
    }

    /// The old pin, as the pool stands: the claim's routes, from its sources
    /// first, taken out of the pool and held as its own, re-solving nothing. A
    /// re-denomination runs it over every pooled claim, divides the holds and
    /// returns them to the pool (`unpin`), so no hold it takes outlives the
    /// transition, and a build per claim would buy nothing.
    pub(super) fn pin_as_it_stands(&mut self, id: ContractId) {
        let Some(c) = self.contracts.get(&id) else { return };
        if c.pooled == 0 {
            return;
        }
        let (debtor, amount, sources) = (c.debtor, c.pooled, c.sources.clone());
        let Some(out) = flow::withdraw_preferring(
            self.edges.graph(),
            self.reserved.raw_mut(),
            &mut self.committed,
            flow::PoolMut { arcs: self.pool_reserved.raw_mut(), seed: &mut self.pool_committed },
            debtor as usize,
            amount,
            &sources,
        ) else {
            return;
        };
        for &(key, _) in out.held.edges.iter().chain(&out.cancelled) {
            self.reserved.touch(&key);
            self.pool_reserved.touch(&key);
        }
        let held = out.held;
        for &(key, a) in &held.edges {
            self.reserved.touch(&key);
            *self.reserved.raw_mut().entry(key).or_insert(0) += a;
        }
        for &(u, a) in &held.seed {
            *self.committed.entry(u).or_insert(0) += a;
        }
        if let Some(cm) = self.contracts.get_mut(&id) {
            cm.hold(Taken::Fixed(held));
        }
    }

    /// Put a fixed hold back in the pool: the inverse of [`State::pin`], which
    /// only a re-denomination runs (it pins every pooled claim so the route
    /// division applies to all of them, then returns them).
    pub(super) fn unpin(&mut self, id: ContractId) {
        let Some(c) = self.contracts.get(&id) else { return };
        let held = c.held.clone();
        let amount = held.amount();
        if amount == 0 {
            return;
        }
        for &(key, a) in &held.edges {
            self.pool_reserved.touch(&key);
            *self.pool_reserved.raw_mut().entry(key).or_insert(0) += a;
        }
        for &(u, a) in &held.seed {
            *self.pool_committed.entry(u).or_insert(0) += a;
        }
        if let Some(cm) = self.contracts.get_mut(&id) {
            // The routes it came back with are who stands behind it now.
            let sources = held.seed.clone();
            cm.hold(Taken::Pooled(amount, sources));
        }
    }

    /// The least a seed member may reduce their seed to: the flow currently
    /// drawn through them (§Stability, §Verification invariant 5), less what
    /// its defaults' legs no longer owe (`lifted`): a seed member ends its
    /// exposure by lowering to zero and waiting for its live legs to clear.
    ///
    /// A withdrawal is decay applied to a source arc and takes the same floor —
    /// the debt did not shrink because the seed member changed their mind.
    /// Without it, leaving while credit stands on you breaks the cut bound
    /// outright: one of six seed members walking away from a fully drawn
    /// community left capacity 12,500 against 15,000 outstanding.
    pub fn seed_floor(&self, seed_member: MemberId) -> u64 {
        let lift = self.lifted_by_seed().get(&(seed_member as usize)).copied().unwrap_or(0);
        flow::seed_floor(&self.committed, seed_member as usize).saturating_sub(lift)
    }

    /// Record a settled obligation as stake, capped by what the creditor may
    /// confer.
    ///
    /// This is the only way the stake graph grows, and the cap is what makes
    /// fabricated settlement worthless: between two accounts that may confer
    /// nothing, every settlement stakes zero however much passes between them.
    /// The cap may be read up to `amount` (`conferrable_minor_up_to`): the edge
    /// is `min(amount, creditor_conferrable)`, which a figure cut at or above
    /// the amount leaves as it was.
    ///
    /// **Only a write that raises the edge touches the graph.** The capped
    /// amount at or under the edge already standing writes nothing, so it
    /// names no key: it registers no backer (`journal::Stakes`). A backer
    /// registered for a write that wrote nothing is an edge the region index
    /// believes in and the graph does not hold, until the next rebuild drops
    /// it: a free key paying a cent into indebted shops would sit upstream of
    /// every one of them, and every query into one would walk the others.
    pub(crate) fn record_stake(
        &mut self,
        creditor: MemberId,
        debtor: MemberId,
        amount: u64,
        creditor_conferrable: u64,
    ) {
        let key = (creditor as usize, debtor as usize);
        let staked = amount.min(creditor_conferrable);
        if key.0 == key.1 || staked == 0 || self.edges.get(&key).is_some_and(|&e| e >= staked) {
            return;
        }
        flow::stake(self.edges.raw_mut_at(&key), key.0, key.1, amount, creditor_conferrable);
    }

    /// Place a stake exactly as a settlement would, capped by what the
    /// creditor may actually confer.
    ///
    /// For genesis fixtures and harnesses that need a community with standing
    /// in it without driving every founding trade through `apply`. It cannot
    /// manufacture standing and is safe to expose for that reason: the cap is
    /// READ from the graph rather than supplied by the caller, so between two
    /// accounts that may confer nothing this places exactly zero — which is
    /// the same thing a repayment does, and the same reason wash trading is
    /// worthless rather than merely detectable.
    pub fn place_stake(&mut self, creditor: MemberId, debtor: MemberId, amount: f64) {
        let amount = Self::to_minor(amount);
        let limit = self.params.stake_read_limit(amount);
        let figure = self.conferrable_minor_up_to(creditor, limit);
        let cap = self.params.stake_cap(amount, limit, figure);
        self.record_stake(creditor, debtor, amount, cap);
    }

    /// **Drop the stakes a retired row leaves behind** (`apply::retire_row`):
    /// each under the establishment floor and carrying no reservation, or the
    /// sweep would not have found the row empty. A point write per key, never
    /// a pass: the journal marks it for the root and the audit, the part below
    /// it goes with it (`journal::Stakes::remove`), and the backers index
    /// stays a cover — an entry naming a removed edge is skipped where it is
    /// read, and `begin_block` rebuilds the index once those outnumber the
    /// live ones, as after decay.
    pub(crate) fn drop_stakes(&mut self, keys: &[(usize, usize)]) {
        for key in keys {
            self.edges.remove(key);
        }
    }

    /// Total reservation held across stake edges.
    pub fn reserved_total(&self) -> f64 {
        Self::from_minor(flow::reserved_total(&self.reserved))
    }

    /// The community's outstanding covered credit: the flow drawn through the
    /// seed members. Every covered unit crosses exactly one seed arc, so the
    /// seed side IS the total, which is what §Verification invariant 2 conserves.
    pub fn committed_total(&self) -> f64 {
        Self::from_minor(flow::committed_total(&self.committed))
    }

    /// **The covered credit the seed stands behind**, minor units: what is
    /// drawn through each seed arc less what is lifted from it
    /// (`State::lifted`), the seed floors summed (`seed_floor`). A defaulted
    /// piece whose leg is paid keeps its hold, so the defaulter's standing
    /// stays consumed, and that hold is no credit the community covers but a
    /// claim owed to the seed member: `committed_total` counts it, this does
    /// not. Never above the declared seeds, arc by arc (invariant 5).
    ///
    /// **A reading for the views alone**: what `/network` serves as covered
    /// credit and divides by the seed as utilisation. No transition and no
    /// audit clause reads it; invariant 2 conserves `committed_total`.
    pub fn covered_minor(&self) -> u64 {
        let lifted = self.lifted_by_seed();
        self.committed
            .iter()
            .map(|(u, &drawn)| drawn.saturating_sub(lifted.get(u).copied().unwrap_or(0)))
            .fold(0, u64::saturating_add)
    }

    /// `covered_minor` in major units.
    pub fn covered_total(&self) -> f64 {
        Self::from_minor(self.covered_minor())
    }
}
