//! The seat layer: the price of a seat, the reach that carries it, who may
//! draw a seat from whom, and the holds a seat takes and gives back.

use std::collections::BTreeSet;

use edet_kernel::constants as k;
use edet_kernel::flow;

use crate::types::*;

use super::State;

impl State {
    /// **What one row costs**: one seat unit of flow, in minor units
    /// (`ParamKey::SeatFraction` of `v_base`).
    ///
    /// A dial of its own, apart from the bond unit, because the two answer
    /// different questions: the bond prices a WRITE, a rate every payer meets
    /// at every transition, and the seat a ROW, the stock that bounds how many
    /// members a seed carries. On one dial, a community that wanted more rows
    /// for its seed had to make every write cheaper to get them, and one that
    /// wanted writes dearer seated fewer people. Every seat is priced here —
    /// the gate (`can_seat_minor`), the draw (`can_draw_minor`) and the write
    /// (`reserve_seat`) — and what a seat holds is released and re-denominated
    /// as the flow it took (`release_seat`, `rescale_seat_held`), never
    /// against the unit in force.
    pub fn seat_price_minor(&self) -> u64 {
        self.params.seat_unit_minor()
    }

    /// **The write layer's reach**: the seed's flow to `id` over the stake
    /// graph, gross of live credit, net of every live seat, the member's own
    /// seed arc included.
    ///
    /// Three readings of one graph, and they differ in exactly what they net.
    /// `capacity_of` nets outstanding CREDIT and excludes a target's own
    /// seed, because nobody seeds their own borrowing. `seed_reach`
    /// nets nothing, because a write floor is what a member has to LOSE.
    /// This one nets SEATS, because a seat is spent and never returns — and it
    /// counts the member's own seed, because a founding seed member holds
    /// seed and no in-stakes and has to be able to bring the first members
    /// in.
    ///
    /// Not memoised. `GateCache` holds lower bounds on `seed_reach` keyed on
    /// the three things that lower a cut, and a seat lowers this one without
    /// moving any of them — a bound that went stale downward here would admit
    /// a seat the bound forbids, which is the one direction a memo may not
    /// err in. It is asked only by a transaction that seats.
    pub fn seat_reach_minor(&self, id: MemberId) -> u64 {
        flow::capacity_with_own_seed(
            self.edges.graph(),
            &self.seat_reserved,
            &self.seat_committed,
            &self.seeds(),
            &[id as usize],
            self.flow_n(),
            u64::MAX,
        )
    }

    /// `seat_reach_minor` in denomination units — what `/member` serves, so a
    /// client can say how many more newcomers a member's standing carries.
    pub fn seat_reach(&self, id: MemberId) -> f64 {
        Self::from_minor(self.seat_reach_minor(id))
    }

    /// **A seller seats on its buyers' reach.** The member whose reach carries
    /// a newcomer's seat when the trade that seats them names one member,
    /// `party`, and nobody who signed it has reach of their own.
    ///
    /// A seat is a reservation of flow from the seed to its sponsor, and a
    /// member who only sells has no path from the seed: a stake is capped by
    /// what the creditor may confer, so every sale a pure seller makes stakes
    /// nothing and no arc anywhere ends at the shop. What does name the shop
    /// is its buyers' own signatures, on the obligations they owe it — so the
    /// seat is held on one of THEM, and the shop gains no standing, no reach
    /// and no capacity by it. A seat is not credit (`seat_reserved` is a pair
    /// capacity never reads), so what a drawn buyer gives up is one row of
    /// their own onboarding, never a unit of what they may borrow.
    ///
    /// Bounded per party, on both sides of the pair:
    /// - **one live seat per (seller, buyer)** (`Member::drawn`), so an honest
    ///   buyer loses at most one seat to each seller they chose to owe, and a
    ///   farm behind one accomplice buyer holds one row per farm row that
    ///   buyer signed an obligation to — seats the accomplice could have
    ///   spent by co-signing anyway;
    /// - **the buyer keeps as many as others hold on it**: a draw is taken
    ///   only where `unit x (drawn + 2)` of reach stands, so after it the
    ///   buyer can still seat as many rows itself as sellers hold on it.
    ///
    /// Candidates are the members who owe `party` on a row still on the book,
    /// most recent obligation first, Active, and not already drawn by it — a
    /// seed member's substitution leg is owed to the community and names no
    /// seller, so it is never one, and a carried row's debtor never chose to
    /// owe its holder (`Contract::carried`); the first `DRAW_CANDIDATES` are asked, in
    /// that order, and the first
    /// whose reach carries the draw is the sponsor. A function of state, so
    /// no proposer chooses whose seat is spent.
    pub fn drawn_sponsor(&self, party: MemberId) -> Option<MemberId> {
        self.draw_candidates(party).into_iter().find(|&b| self.can_draw_minor(b))
    }

    /// How many of `party`'s candidates would carry a draw, each asked alone
    /// against the state as it stands — what `/member` adds to the member's
    /// own seats. Two draws may share arcs upstream, so this is the figure
    /// before the first; the ledger decides each trade, and the first draw
    /// is exactly `drawn_sponsor`'s.
    pub fn drawable_seats(&self, party: MemberId) -> u64 {
        self.draw_candidates(party)
            .into_iter()
            .filter(|&b| self.can_draw_minor(b))
            .count() as u64
    }

    /// The buyers a draw for `party` may be held on, in the order it asks
    /// them. A scan of the book, and only by a trade that seats: the book's
    /// index names what a member owes (`journal::Book`), and a draw asks who
    /// owes the seller.
    pub fn draw_candidates(&self, party: MemberId) -> Vec<MemberId> {
        self.draw_candidates_except(party, |_| false)
    }

    /// `draw_candidates`, passing over the buyers `taken` names as well as
    /// those already drawn by `party`: a draw a proposer's batch has taken
    /// and `Member.drawn` records only at apply (`bond::Batch`).
    pub(crate) fn draw_candidates_except(&self, party: MemberId, taken: impl Fn(MemberId) -> bool) -> Vec<MemberId> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for c in self.contracts.values().rev() {
            if c.creditor != party || c.debtor == party || c.owed == Owed::Paid || c.carried() || !seen.insert(c.debtor)
            {
                continue;
            }
            let Some(m) = self.members.get(&c.debtor) else { continue };
            if !matches!(m.status, MemberStatus::Active) || m.drawn.contains_key(&party) || taken(c.debtor) {
                continue;
            }
            out.push(c.debtor);
            if out.len() == k::DRAW_CANDIDATES {
                break;
            }
        }
        out
    }

    /// Whether `buyer`'s reach carries one more drawn seat and still leaves
    /// the buyer as many as sellers hold on it: `unit x (drawn + 2)` of seat
    /// reach, one flow asked with that limit.
    pub fn can_draw_minor(&self, buyer: MemberId) -> bool {
        self.can_draw_on(self.seats_held(), buyer, 0)
    }

    /// `can_draw_minor` on `seats`, the buyer carrying `also` draws beyond
    /// the ones `Member.drawn` records: what a proposer's batch asks with the
    /// seats and draws it has taken (`bond::Batch`).
    pub(crate) fn can_draw_on(&self, seats: flow::FlowRef<'_>, buyer: MemberId, also: u64) -> bool {
        let Some(m) = self.members.get(&buyer) else { return false };
        let drawn = (m.drawn.len() as u64).saturating_add(also);
        let want = self.seat_price_minor().saturating_mul(drawn.saturating_add(2));
        flow::capacity_with_own_seed(
            self.edges.graph(),
            seats.0,
            seats.1,
            &self.seeds(),
            &[buyer as usize],
            self.flow_n(),
            want,
        ) >= want
    }

    /// The two seat maps as the ledger holds them, in the shape a query takes.
    fn seats_held(&self) -> flow::FlowRef<'_> {
        (&self.seat_reserved, &self.seat_committed)
    }

    /// Whether `rows` seats fit on `id`'s reach — asked the way `seat_pair`
    /// will take them, one reservation after another on the residual the one
    /// before it left, so that the gate and the write cannot disagree.
    ///
    /// One row is one flow, asked with the limit so the search stops as soon
    /// as the answer is known. Two rows are NOT one flow of two units: a
    /// maximum flow reroutes through the reverse arcs of its own earlier
    /// augmentation, and `reserve` never reroutes an earlier hold. On a graph
    /// where two unit paths into the sponsor share nothing but a cross arc —
    /// U→A, U→B, A→X, A→Y, B→Y, X→S, Y→S, one unit each — a two-unit flow
    /// fits by pushing the second unit back along A→Y, while the first unit
    /// taken alone runs U→A→Y→S and leaves no path for the second. A gate that
    /// asked the two-unit flow admitted that trade and the write refused it
    /// with the work bond already charged. So this takes the same sequence of
    /// holds on a scratch copy of the two seat maps: the maps only, cloned
    /// once per two-row trade, which is the rarest transaction there is.
    /// `tests/seats.rs` holds the two equal over that shape and over the plain
    /// ones.
    pub fn can_seat_minor(&self, id: MemberId, rows: u64) -> bool {
        self.can_seat_on(self.seats_held(), id, rows)
    }

    /// `can_seat_minor` on `seats`: the ledger's own maps, or a proposer's
    /// copy holding the seats its batch has taken (`bond::Batch`).
    pub(crate) fn can_seat_on(&self, seats: flow::FlowRef<'_>, id: MemberId, rows: u64) -> bool {
        let unit = self.seat_price_minor();
        if rows == 0 || unit == 0 {
            return true;
        }
        let seeds = self.seeds();
        let n = self.flow_n();
        if rows == 1 {
            return flow::capacity_with_own_seed(self.edges.graph(), seats.0, seats.1, &seeds, &[id as usize], n, unit)
                >= unit;
        }
        let mut reserved: flow::Reservations = seats.0.clone();
        let mut committed = seats.1.clone();
        (0..rows).all(|_| {
            flow::reserve_with_own_seed(self.edges.graph(), &mut reserved, &mut committed, &seeds, id as usize, n, unit)
                .is_some()
        })
    }

    /// Take one seat's flow against `sponsor` on a copy of the seat maps, as
    /// `reserve_seat` takes it on the ledger's: what a proposer's batch holds
    /// for each seat it has taken (`bond::Batch`). `None`, changing nothing,
    /// if the residual cannot carry it.
    pub(crate) fn reserve_seat_on(
        &self,
        reserved: &mut flow::Reservations,
        committed: &mut flow::Committed,
        sponsor: MemberId,
    ) -> Option<flow::Held> {
        let want = self.seat_price_minor();
        if want == 0 {
            return Some(flow::Held::default());
        }
        flow::reserve_with_own_seed(
            self.edges.graph(),
            reserved,
            committed,
            &self.seeds(),
            sponsor as usize,
            self.flow_n(),
            want,
        )
    }

    /// Take one seat's flow against `sponsor`. `None`, changing nothing, if
    /// the residual cannot carry it.
    ///
    /// `raw_mut` then `touch` exactly the keys the `Held` names — the shape
    /// `reserve_capacity_minor` uses, for the same reason: `&mut` would mark
    /// the whole map, which is one of the three the root's `Stakes` leaves are
    /// built from.
    ///
    /// It never reroutes an earlier seat. A full re-solve could sometimes fit
    /// one more row than this refuses, which is the same first-come
    /// conservatism the covered tier already carries — and it can never admit
    /// a seat the bound forbids, which is the direction that matters.
    pub(crate) fn reserve_seat(&mut self, sponsor: MemberId) -> Option<flow::Held> {
        let want = self.seat_price_minor();
        if want == 0 {
            return Some(flow::Held::default());
        }
        let seeds = self.seeds();
        let n = self.flow_n();
        let held = flow::reserve_with_own_seed(
            self.edges.graph(),
            self.seat_reserved.raw_mut(),
            &mut self.seat_committed,
            &seeds,
            sponsor as usize,
            n,
            want,
        );
        if let Some(h) = &held {
            for &(key, _) in &h.edges {
                self.seat_reserved.touch(&key);
            }
        }
        held
    }

    /// Give back one seat's flow — for a reservation taken inside a transition
    /// that then refused, and for the sweep retiring an empty row
    /// (`apply::retire_empty_rows`), and for nothing else.
    ///
    /// **No transition releases a live seat**, which is the whole of why the
    /// bound has no time in it; a row that is empty is not a stock, and the
    /// sweep is the one caller that says so.
    pub(crate) fn release_seat(&mut self, held: &flow::Held) {
        for &(key, _) in &held.edges {
            self.seat_reserved.touch(&key);
        }
        flow::release(self.seat_reserved.raw_mut(), &mut self.seat_committed, held);
    }
}
