//! Re-denomination: scaling the book, the stakes, the seeds and the rates by
//! one factor, and the checks that the scaled book survives.

use std::collections::BTreeMap;

use edet_kernel::flow;

use crate::types::*;

use super::amounts::{divide, scale_minor, scale_stake};
use super::holds::{rescale_held, rescale_seat_held};
use super::State;

impl State {
    /// Uniform re-denomination of every denomination-valued quantity.
    ///
    /// The stake graph is in the rescale set and that is load-bearing: a
    /// re-denomination that moved the constants and the debts but not the
    /// stakes would silently reprice every credit limit in the community while
    /// appearing to be a change of unit. Scaling every stake and reservation
    /// by pi scales every cut by pi, hence capacity by pi, so each comparison
    /// of amount against capacity has both sides scaled alike and its outcome
    /// is preserved exactly.
    pub fn rescale(&mut self, pi: f64) {
        self.params.rescale(pi);
        for c in self.contracts.values_mut() {
            c.outstanding = scale_minor(c.outstanding, pi);
            c.original = scale_minor(c.original, pi);
            // What a corridor send asks the partner to pay is an amount in
            // the unit like any other, and floors with it: a send left at its
            // old figure would be mirrored, or refunded, in a unit no longer
            // in force.
            if let Some(s) = c.send.as_mut() {
                s.amount_minor = scale_minor(s.amount_minor, pi);
            }
            // The creditor's own part scales like any amount; a covered row's
            // outstanding is then re-derived from its rescaled hold below.
            c.uncovered = scale_minor(c.uncovered, pi).min(c.outstanding);
            // What the levy lent of a leg is an amount in the unit too, and
            // floors with the leg, never above it: a leg left wholly lent is
            // owed back to the levy.
            c.lent = scale_minor(c.lent, pi).min(c.outstanding);
            if c.owed == Owed::Community && c.lent > 0 && c.lent == c.outstanding {
                c.owed = Owed::Levy;
            }
            if let Some(a) = c.arb.as_mut() {
                a.award_cap = scale_minor(a.award_cap, pi);
                // The third bound on an award, beside the median and the
                // ceiling: an amount in the unit like both of them, so it moves
                // with them or the award is capped in the old unit.
                a.amount = scale_minor(a.amount, pi);
            }
            for v in c.arb_attestations.values_mut() {
                *v = scale_minor(*v, pi);
            }
            // A minted award is an amount in the unit like the ceiling and the
            // amount on the terms, and floors with them, so it stays within
            // both: the views serve it in the unit in force, and the wallet
            // finds the award row by it, which this rescales too.
            c.arb_award = scale_minor(c.arb_award, pi);
        }
        for m in self.members.values_mut() {
            m.rep.d_in_minor = scale_minor(m.rep.d_in_minor, pi);
            m.rep.d_out_minor = scale_minor(m.rep.d_out_minor, pi);
            // What a listing relieved and what the levy took are amounts in
            // the unit, like a bond, and move with it.
            for v in m.relieved.values_mut() {
                *v = scale_minor(*v, pi);
            }
            m.levied = scale_minor(m.levied, pi);
            // So is what a member sold, and its tally floors like any amount;
            // nothing reads it but the views.
            m.sold.this = scale_minor(m.sold.this, pi);
            m.sold.before = scale_minor(m.sold.before, pi);
            // What a seating purchase was for bounds the guarantee standing
            // behind the row's first purchase: an amount like the one it
            // bounds, so it moves with the unit or caps in the old one.
            if let Some(stood) = m.seat.as_mut().and_then(|s| s.stood.as_mut()) {
                stood.up_to = scale_minor(stood.up_to, pi);
            }
            // `debt_out` and `open_default` are deliberately NOT scaled here.
            // A covered obligation's amount after a re-denomination is
            // whatever its arcs can still carry, which is not its old amount
            // times pi, so neither cache can be scaled — each is re-derived
            // from the book at the end of this function, which is the only
            // figure it is ever allowed to disagree with by nothing.
            // Encumbrance is denomination-valued: it is measured against
            // capacity, which rescales, so a bond that did not rescale would
            // silently change size in real terms at every re-denomination.
            for v in m.bonds.values_mut() {
                *v = scale_minor(*v, pi);
            }
        }
        for v in self.forfeit_reserve.values_mut() {
            *v = scale_minor(*v, pi);
        }
        // A forfeit floored to nothing withholds nothing, and its entry is
        // what keeps the row from retiring (`apply::retire_empty_rows`).
        self.forfeit_reserve.retain(|_, v| *v > 0);
        // **A corridor's rate is our minor units per one of the partner's**, so
        // it scales with our unit as an amount does and the mirror pays the
        // same in real terms (`Corridor.rate_ppb`); the partner's unit and the
        // height it was read at are the partner's and stay. An open corridor
        // whose rate would floor to nothing, or past a `u64`, is refused at
        // both doors (`rates_survive`); a closed one mirrors nothing again, so
        // its rate is kept inside the range the audit asks for and refuses
        // nothing.
        for corridor in self.corridors.values_mut() {
            corridor.rate_ppb = scale_minor(corridor.rate_ppb, pi).max(1);
        }
        // So is the rate an open vote would set, or it would enact a rate in a
        // unit no longer in force, and so is the rise an open seed amendment
        // would admit: on the grid, floored like the seeds it would join (one
        // floored to nothing is refused where it would enact, `seed::check`).
        let votes: Vec<ProposalId> = self
            .proposals
            .values()
            .filter(|p| {
                !p.enacted && matches!(p.kind, ProposalKind::CorridorRate { .. } | ProposalKind::SeedAmendment { .. })
            })
            .map(|p| p.id)
            .collect();
        for id in votes {
            match self.proposals.get_mut(&id).map(|p| &mut p.kind) {
                Some(ProposalKind::CorridorRate { rate_ppb, .. }) => *rate_ppb = scale_minor(*rate_ppb, pi),
                Some(ProposalKind::SeedAmendment { amount }) => {
                    *amount = Self::from_minor(scale_minor(Self::to_minor(*amount), pi))
                }
                _ => {}
            }
        }
        // **Every pooled claim is pinned first**, so what follows divides
        // routes it can see: the pool names no claim, and the route-level
        // division and the shave below are per claim. Its routes come back into
        // the pool once the holds are rescaled, below.
        let pooled: Vec<ContractId> = self.contracts.values().filter(|c| c.pooled > 0).map(|c| c.id).collect();
        for &id in &pooled {
            self.pin_as_it_stands(id);
        }
        self.pool_reserved.clear();
        self.pool_committed.clear();
        // The capacity path, by the same factor and rounded DOWN everywhere.
        //
        // Order and method are both load-bearing. Stakes, seeds and every
        // obligation's `Held` are scaled by flooring, and then `reserved` and
        // `committed` are REBUILT as the exact sums of those helds rather than
        // scaled in their own right. Scaling them independently would put
        // `floor(Σ h)` on one side and `Σ floor(h)` on the other, so the two
        // views of one fact would drift apart at the first re-denomination:
        // releasing every obligation would leave dust permanently reserved,
        // and §Verification invariant 2 — which asks for exactness, not closeness —
        // would be false with nothing having gone wrong.
        //
        // Flooring keeps both floors safe by construction. A held amount can
        // only round down at least as far as the arc that carries it, so
        // `reserved ≤ stake` and `committed ≤ seed` survive: an obligation
        // can never end up holding more than the arc beneath it.
        // A stake and the part below it scale as one quantity, floored to a
        // millionth of the unit: the part is what the decay carries, and a
        // stake whose part is dropped here would fade in steps again.
        self.edges.rescale(|w, part| scale_stake(w, part, pi));
        for s in self.seed_members.values_mut() {
            *s = scale_minor(*s, pi);
        }
        // The epoch's amendment counter is a share of the same
        // denomination-valued quantity as the seeds above, so it moves by
        // the same factor and rounds the same way.
        self.seed_amended_this_epoch = scale_minor(self.seed_amended_this_epoch, pi);
        // **A covered obligation owes exactly what it holds**, and this is
        // where that stops being a consequence and becomes the definition.
        // `outstanding` is an f64 and the hold is integer, and §Verification invariant 2
        // compares the two for EXACT equality after `to_minor` — so the only
        // safe order is to re-denominate the hold first and read the amount
        // off it, never to scale the amount and hope the arcs agree. They do
        // not: `Σ floor(arc·π)` against `floor(Σ arc·π)` differs on a third of
        // two-arc holds at 2/3, and the ledger halted on the first
        // re-denomination that met one.
        for c in self.contracts.values_mut() {
            let c = &mut **c;
            rescale_held(&mut c.held, c.debtor as usize, pi);
        }
        // The seat layer takes the same treatment for the same reason: each
        // seat's `Held` is scaled arc by arc and the two maps are then rebuilt
        // as the exact sums, because `floor(Σ h)` and `Σ floor(h)` differ and
        // invariant 7 asks for equality. There is no shave and no floor — a
        // seat arc is allowed to sit above the stake beneath it by design, so
        // nothing here has to be brought back down to what the arcs deliver.
        for m in self.members.values_mut() {
            if let Some(seat) = m.seat.as_mut() {
                rescale_seat_held(&mut seat.held, seat.sponsor as usize, pi);
            }
        }
        self.shave_holds_to_what_the_arcs_deliver();
        for c in self.contracts.values_mut() {
            let live = matches!(c.status, ContractStatus::Active | ContractStatus::Expired);
            if !(c.covered && live) {
                continue;
            }
            if c.held.seed.is_empty() {
                // Its arcs rounded away to nothing, or they never reached a
                // whole minor unit to begin with (`dust` rescales and the
                // minor unit does not, so a downward re-denomination makes
                // sub-minor amounts legal). An obligation that holds nothing
                // is not covered — that is the definition rather than a
                // downgrade — and the debt itself stays exactly where it is,
                // scaled with everything else. Writing `outstanding` down to
                // the empty hold instead would erase the claim altogether,
                // which is the larger of the two losses by far. A subrogated
                // piece keeps its leg pair: what the defaulter pays on it
                // still pays the leg first and nets in kind only above it,
                // whether the leg is owed to the community or, lent by the
                // levy, back to it. A leg is uncovered by construction, so it
                // never reaches this branch and scales like any amount.
                c.drop_cover();
            } else {
                c.outstanding = c.held.amount() + c.uncovered;
                // **A claim is booked at no less than it owes.** The whole
                // floored above as one amount and the hold and the IOU part
                // floor apart, so their sum can land a minor unit over the
                // whole (a 25.60 hold and a 2.90 IOU, by 7/10: 19.95 against
                // 19.94). `original` is read for the instalment floor and for
                // what a row has been paid down by, `original - outstanding`,
                // and both read the raised figure as they read a row written
                // whole, with the two equal.
                c.original = c.original.max(c.outstanding);
            }
        }
        // **A live row the factor floors to nothing closes, as a paid one
        // does** (`sale::close_if_paid`): Settled, or Cured if it was in
        // default, owing nothing to anybody and standing behind nothing. It
        // holds nothing already — a covered row's hold is what its amount was
        // just read off, and one that rounded away dropped its cover above.
        // Left live, it owes nothing for ever: the sweep marks only a row that
        // owes more than dust and prunes only a closed one, so the row is
        // hashed into every root and names both parties, which no sweep can
        // then retire. The caches are recounted from the live rows below, and
        // the next sweep forgets a pair whose leg closed here
        // (`apply::drop_settled_legs`); a piece closed here while its leg
        // still owes stays on the book for its pair, as one paid does.
        for c in self.contracts.values_mut() {
            if c.outstanding == 0 && matches!(c.status, ContractStatus::Active | ContractStatus::Expired) {
                c.status =
                    if c.status == ContractStatus::Expired { ContractStatus::Cured } else { ContractStatus::Settled };
                c.uncovered = 0;
                c.guarantor = None;
            }
        }
        self.rebuild_reservations();
        self.rebuild_seat_reservations();
        // The pinned claims go back into the pool, each with what its rescaled
        // hold still carries — the total already counts it.
        for id in pooled {
            if self
                .contracts
                .get(&id)
                .is_some_and(|c| c.covered && c.status == ContractStatus::Active)
            {
                self.unpin(id);
            }
        }
        self.edges.retain(|_, w| *w > 0);
        self.seed_members.retain(|_, s| *s > 0);
        // The cached debt, counted rather than scaled — see the member loop
        // above for why it could not be scaled with everything else. Counted
        // in `u128` as the audit counts it: the ceiling bounds one amount and
        // nothing bounds how many a debtor carries, so a book can sum past a
        // `u64` while every row is legal, and with `overflow-checks` on a
        // `u64` recount here is a panic under every validator at once. The
        // factor that would not fit is refused at both doors
        // (`book_survives`); a sum that does not fit anyway saturates, and
        // the audit's own recount then names the debtor instead.
        // What each debtor has in default, counted from the same rows: the
        // expired ones, whose amounts the holds above may have moved by a
        // unit apiece. Scaled on its own the figure drifts from the rows it
        // mirrors at every re-denomination, and a residue left on it refuses
        // the debtor's `Exit` for a default it no longer has.
        let mut by_debtor: BTreeMap<MemberId, u128> = BTreeMap::new();
        let mut in_default: BTreeMap<MemberId, u128> = BTreeMap::new();
        for c in self.contracts.values() {
            if matches!(c.status, ContractStatus::Active | ContractStatus::Expired) {
                *by_debtor.entry(c.debtor).or_insert(0) += c.outstanding as u128;
            }
            if c.status == ContractStatus::Expired {
                *in_default.entry(c.debtor).or_insert(0) += c.outstanding as u128;
            }
        }
        for (id, m) in self.members.iter_mut() {
            m.debt_out = by_debtor.get(id).map_or(0, |&sum| u64::try_from(sum).unwrap_or(u64::MAX));
            m.rep.open_default = in_default.get(id).map_or(0, |&sum| u64::try_from(sum).unwrap_or(u64::MAX));
        }
        self.rescale_balances();
    }

    /// **Whether every debtor's book, scaled by `pi`, still counts in a
    /// `u64`.** The cached debt is one, and `rescale` recounts it from the
    /// rows; the ingress ceiling bounds one row and nothing bounds how many a
    /// debtor carries (`invariants` counts in `u128` for that reason), so an
    /// upward re-denomination over a book near the top would overflow the
    /// recount. Asked where a re-denomination is proposed and where it
    /// enacts, before the first write, as `unit_survives` is: the factor is
    /// outside the band the ledger can carry.
    ///
    /// An upper bound on what `rescale` recounts: every row is scaled by the
    /// same floor first, and a covered row is then re-derived from its arcs,
    /// which only lowers it.
    pub fn book_survives(&self, pi: f64) -> bool {
        let mut by_debtor: BTreeMap<MemberId, u128> = BTreeMap::new();
        for c in self.contracts.values() {
            if matches!(c.status, ContractStatus::Active | ContractStatus::Expired) {
                *by_debtor.entry(c.debtor).or_insert(0) += scale_minor(c.outstanding, pi) as u128;
            }
        }
        by_debtor.values().all(|&sum| sum <= u64::MAX as u128)
    }

    /// **Whether every seed, and the roll they sum to, scaled by `pi`, still
    /// counts in a `u64`.** `rescale` scales each declaration by a floor that
    /// saturates at the top (`scale_minor`), and the roll is read as one `u64`
    /// sum wherever the seed weighs a vote (`external_minor`), so an upward
    /// factor over seeds near the top would saturate a declaration in place,
    /// and the next `Propose` or `Assent` would overflow the sum under every
    /// validator. Asked beside `book_survives`, at the proposal and at the
    /// enacting assent, before the first write. Exact: the product is formed
    /// in `f64` and compared before any cast can saturate it.
    pub fn seeds_survive(&self, pi: f64) -> bool {
        if !pi.is_finite() || pi <= 0.0 {
            return false;
        }
        let top = u64::MAX as f64;
        let mut roll: u128 = 0;
        for &seed in self.seed_members.values() {
            let scaled = ((seed as f64) * pi).floor();
            if scaled >= top {
                return false;
            }
            roll += scaled.max(0.0) as u128;
        }
        roll <= u64::MAX as u128
    }

    /// **Whether every open corridor's rate, scaled by `pi`, is still a rate**:
    /// at least one billionth and inside a `u64`, the product formed in `f64`
    /// and compared before any cast can saturate it, as `seeds_survive`. A
    /// rate that floored to nothing would mirror nothing for ever, and no vote
    /// can step it up from zero. Asked beside `book_survives`, at the proposal
    /// and at the enacting assent, before the first write.
    pub fn rates_survive(&self, pi: f64) -> bool {
        if !pi.is_finite() || pi <= 0.0 {
            return false;
        }
        self.corridors.values().filter(|c| c.status == CorridorStatus::Open).all(|c| {
            let scaled = ((c.rate_ppb as f64) * pi).floor();
            scaled >= 1.0 && scaled < u64::MAX as f64
        })
    }

    /// **Balances follow the debts they are the other face of.** After a
    /// re-denomination the rows owe the community whatever their rescaled
    /// holds carry, which is not the old sum times `pi`; the positives —
    /// every member's and the reserve — are divided to match it
    /// EXACTLY, pro rata to what each held and the remainder by largest
    /// fraction then id, and each member's dated parts the same way: the
    /// conservation the audit asks for is an equality, and two independent
    /// floors would miss it by a unit a row.
    fn rescale_balances(&mut self) {
        let owed: u128 = self
            .contracts
            .values()
            .filter(|c| matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
            .map(|c| c.community_part() as u128)
            .sum();
        // `recovered` takes its share under a key no member can hold.
        const RECOVERED: MemberId = MemberId::MAX;
        let mut holders: Vec<(MemberId, u128)> = self.members.values().map(|m| (m.id, m.pos as u128)).collect();
        holders.push((RECOVERED, self.recovered as u128));
        let held: u128 = holders.iter().map(|&(_, a)| a).sum();
        if held == 0 {
            return;
        }
        let shares = divide(&holders, owed, held);
        for (id, share) in shares {
            if id == RECOVERED {
                self.recovered = share as u64;
                continue;
            }
            let Some(m) = self.members.get_mut(&id) else { continue };
            let parts: Vec<(u64, u128)> = m.pos_parts.iter().map(|&(at, a)| (at, a as u128)).collect();
            let was = m.pos as u128;
            let scaled = divide(&parts, share, was);
            m.pos = share as u64;
            m.pos_parts = scaled
                .into_iter()
                .filter(|&(_, a)| a > 0)
                .map(|(at, a)| (at, a as u64))
                .collect();
        }
    }

    /// After a re-denomination has floored every arc: bring each debtor's
    /// seed claim back down to what their floored stake arcs can actually
    /// deliver.
    ///
    /// Flooring arc by arc is not enough on its own, and the reason is that a
    /// `Held` is not a list of numbers — the reservation caches are a FLOW, and
    /// conservation at every hop is what makes them one. `flow::reserve`
    /// records ONE seed entry per seed member however many paths the
    /// augmentation took, so a seed member reaching a debtor down two paths
    /// carrying 1000 and 1001 minor units floors at 2/3 to a seed claim of
    /// 1334 while the four stake arcs beneath it floor to 666 + 667 = 1333.
    /// The obligation would claim a unit of seed that no longer reaches its
    /// debtor; §Verification invariant 1 reads the seed side against a cut computed on
    /// the floored graph, and **1334 against 1333 halts every honest node.**
    /// Measured on a plain four-arc community with one seed member — the third
    /// face of the same defect as the two named before it, and the one the
    /// original prescription would have left open.
    ///
    /// Read per DEBTOR, and that is load-bearing: the union of one debtor's
    /// holds is a flow, which no single one of them need be. `loss::split_edges`
    /// hands a subrogated claim a SHARE of each arc rather than an augmenting
    /// path of its own, and its own doc says so — re-solving a single `Held`
    /// against its own arcs would cut such a claim in half. The union is
    /// exactly what invariant 1 sums, so the union is what has to stay
    /// feasible.
    ///
    /// The shave comes off the largest claim first, one minor unit at a time,
    /// ties by contract then seed member — a function of state, and it lands on
    /// the arcs with the most to give. The EDGE side is deliberately left where
    /// the flooring put it: it is bounded by the floored stakes so invariant 4
    /// holds, and leaving it high only means an obligation reserves a shade
    /// more of a stake edge than it is worth, which settlement gives back
    /// exactly as it took.
    fn shave_holds_to_what_the_arcs_deliver(&mut self) {
        let n = self.flow_n();
        let mut by_debtor: BTreeMap<MemberId, Vec<ContractId>> = BTreeMap::new();
        for c in self.contracts.values() {
            if c.covered && matches!(c.status, ContractStatus::Active | ContractStatus::Expired) {
                by_debtor.entry(c.debtor).or_default().push(c.id);
            }
        }
        for (debtor, ids) in by_debtor {
            let mut arcs: flow::Edges = Default::default();
            let mut sources: BTreeMap<usize, u64> = BTreeMap::new();
            for id in &ids {
                let held = &self.contracts[id].held;
                for &(key, amount) in &held.edges {
                    *arcs.entry(key).or_insert(0) += amount;
                }
                for &(u, amount) in &held.seed {
                    *sources.entry(u).or_insert(0) += amount;
                }
            }
            let claimed: u64 = sources.values().sum();
            if claimed == 0 {
                continue;
            }
            let seeds: Vec<(usize, u64)> = sources.into_iter().collect();
            let (reserved, committed) = (flow::Reservations::new(), flow::Committed::new());
            let deliverable = flow::capacity(&arcs, &reserved, &committed, &seeds, &[debtor as usize], n, claimed);
            let excess = claimed.saturating_sub(deliverable);
            if excess == 0 {
                continue;
            }
            // (contract, seed member, claim), in contract-then-seed-member
            // order — which is the order the maps and `flow::reserve` already
            // guarantee.
            let mut claims: Vec<(ContractId, usize, u64)> = ids
                .iter()
                .flat_map(|&id| self.contracts[&id].held.seed.iter().map(move |&(u, a)| (id, u, a)))
                .collect();
            for _ in 0..excess {
                let Some(i) = (0..claims.len())
                    .filter(|&i| claims[i].2 > 0)
                    .max_by_key(|&i| (claims[i].2, std::cmp::Reverse(i)))
                else {
                    break;
                };
                claims[i].2 -= 1;
            }
            for (id, u, amount) in claims {
                let Some(c) = self.contracts.get_mut(&id) else { continue };
                if let Some(slot) = c.held.seed.iter_mut().find(|(x, _)| *x == u) {
                    slot.1 = amount;
                }
            }
            for id in &ids {
                if let Some(c) = self.contracts.get_mut(id) {
                    c.held.seed.retain(|&(_, a)| a > 0);
                }
            }
        }
    }

    /// Recompute `reserved` and `committed` from what the obligations actually
    /// hold. The two are a cache of one fact — every outstanding `Held` — and
    /// this is the one place that fact is re-derived rather than maintained.
    fn rebuild_reservations(&mut self) {
        self.reserved.clear();
        self.committed.clear();
        for h in self.contracts.values().map(|c| &c.held) {
            for &(key, amount) in &h.edges {
                *self.reserved.entry(key).or_insert(0) += amount;
            }
            for &(u, amount) in &h.seed {
                *self.committed.entry(u).or_insert(0) += amount;
            }
        }
        self.reserved.retain(|_, v| *v > 0);
        self.committed.retain(|_, v| *v > 0);
    }

    /// The seat maps as the exact sums of what the live seats hold — the same
    /// construction `rebuild_reservations` performs, over the other layer.
    fn rebuild_seat_reservations(&mut self) {
        self.seat_reserved.clear();
        self.seat_committed.clear();
        let mut edges: BTreeMap<(usize, usize), u64> = BTreeMap::new();
        for h in self.members.values().filter_map(|m| m.seat.as_ref()).map(|s| &s.held) {
            for &(key, amount) in &h.edges {
                *edges.entry(key).or_insert(0) += amount;
            }
            for &(u, amount) in &h.seed {
                *self.seat_committed.entry(u).or_insert(0) += amount;
            }
        }
        edges.retain(|_, v| *v > 0);
        for (key, v) in edges {
            self.seat_reserved.insert(key, v);
        }
        self.seat_committed.retain(|_, v| *v > 0);
    }
}
