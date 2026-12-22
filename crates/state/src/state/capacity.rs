//! What an account can draw: capacity and its parts (backing, the conferrable
//! stake, the seed's reach) and the headroom an operation bond leaves.

use edet_kernel::flow;

use crate::types::*;

use super::State;
#[cfg(test)]
use super::REACH_CUTS;

impl State {
    // ----------------------------------------------------------- capacity --

    /// Capacity of an account set: the maximum flow the seed members can push
    /// into it, over stakes net of what outstanding credit already reserves.
    ///
    /// The set form is the security statement. Because this is a cut, the
    /// bound holds for a coalition as a whole — splitting across identities
    /// gains nothing, since stakes internal to the set never cross its own
    /// boundary, and seed members inside the set seed it nothing.
    pub fn capacity_of_set(&self, ids: &[MemberId]) -> f64 {
        Self::from_minor(self.capacity_of_set_minor(ids))
    }

    /// `capacity_of_set` in minor units — the reading every internal caller
    /// uses. The graph is integer, the ledger is integer, and the `f64` above
    /// exists for the API edge alone.
    pub fn capacity_of_set_minor(&self, ids: &[MemberId]) -> u64 {
        let targets: Vec<usize> = ids.iter().map(|&id| id as usize).collect();
        self.residual_minor(&targets, u64::MAX)
    }

    /// The credit reading's residual: the most `targets` could draw beside
    /// everything held, the pool movable where they declare no seed
    /// (`flow::capacity_in`), stopping at `limit`.
    pub(crate) fn residual_minor(&self, targets: &[usize], limit: u64) -> u64 {
        #[cfg(test)]
        crate::sale::SEARCHES.with(|c| {
            let mut c = c.borrow_mut();
            c.queries += 1;
            c.unbounded += (limit == u64::MAX) as u64;
        });
        flow::capacity_in(
            self.edges.graph(),
            (&self.reserved, &self.committed),
            &self.pool_reserved,
            &self.seed_available(),
            targets,
            self.flow_n(),
            limit,
            false,
        )
    }

    /// Capacity of an account set on a **pristine residual**: the gross cut,
    /// with nothing reserved out of it.
    ///
    /// This is the quantity §Verification invariant 1 compares outstanding credit
    /// against, and it must not be confused with `capacity_of_set`. That one
    /// answers "how much MORE can this set borrow", which is the gross cut
    /// minus what is already drawn — so comparing credit outstanding against
    /// it compares a number with itself subtracted out, and reads zero at
    /// exactly the moment the ceiling is fully and legitimately drawn.
    pub fn gross_capacity_of_set(&self, ids: &[MemberId]) -> f64 {
        Self::from_minor(self.gross_capacity_of_set_minor(ids))
    }

    /// `gross_capacity_of_set` in minor units.
    pub fn gross_capacity_of_set_minor(&self, ids: &[MemberId]) -> u64 {
        let targets: Vec<usize> = ids.iter().map(|&id| id as usize).collect();
        let (pristine_r, pristine_c) = (flow::Reservations::new(), flow::Committed::new());
        flow::capacity(self.edges.graph(), &pristine_r, &pristine_c, &self.seeds(), &targets, self.flow_n(), u64::MAX)
    }

    /// Capacity of one account, with no status gate: the raw graph answer.
    ///
    /// This is what `conferrable` reads and what the invariant audit compares
    /// against, because both are questions about the GRAPH. `capacity_of` is
    /// the origination test and gates on status; the two are deliberately
    /// different readings of the same quantity.
    pub fn capacity_raw(&self, id: MemberId) -> f64 {
        self.capacity_of_set(&[id])
    }

    /// `capacity_raw` in minor units.
    pub fn capacity_raw_minor(&self, id: MemberId) -> u64 {
        self.capacity_of_set_minor(&[id])
    }

    /// Capacity of one account: what the community has put behind them.
    ///
    /// Zero for an account nobody has staked on, by arithmetic rather than by
    /// rule — which is why account creation needs no approval and no rate
    /// limit. A suspended or exited account is refused outright: suspension
    /// revokes origination, and capacity is what origination consults.
    pub fn capacity_of(&self, id: MemberId) -> f64 {
        Self::from_minor(self.capacity_of_minor(id))
    }

    /// `capacity_of` in minor units, status gate and all.
    pub fn capacity_of_minor(&self, id: MemberId) -> u64 {
        let Some(m) = self.members.get(&id) else { return 0 };
        if !matches!(m.status, MemberStatus::Active) {
            return 0;
        }
        self.capacity_raw_minor(id)
    }

    /// **What the community stands behind this member altogether**: the
    /// capacity they can still draw plus the covered credit they carry that
    /// the seed still stands behind (`carried_minor`).
    ///
    /// `capacity_of` answers "how much MORE", so it has the member's own
    /// covered debt taken off already; a score that compares debt against it
    /// takes that debt off twice (`edet_kernel::risk` has the measurement).
    /// This is the reading a comparison of debt against backing is stated on,
    /// and the one the advisory score reads. It is a sum of two figures the
    /// ledger keeps rather than a second cut, so it costs one pass over the
    /// book and one over the defaults' pairs.
    pub fn backing(&self, id: MemberId) -> f64 {
        Self::from_minor(self.backing_minor(id))
    }

    /// `backing` in minor units.
    pub fn backing_minor(&self, id: MemberId) -> u64 {
        self.capacity_of_minor(id).saturating_add(self.carried_minor(id))
    }

    /// **The covered credit a member carries that the seed still stands
    /// behind**, minor units: the covered part of each of its rows that is
    /// Active or Expired, less what the seed has lifted off its pieces
    /// (`lifted_by_debtor`). A defaulted piece whose leg is paid keeps its
    /// hold, so the defaulter's standing stays consumed, but the hold is then
    /// the defaulter's debt to the member that stood behind it, not credit the
    /// community covers: `covered_minor` leaves it out, and so does this.
    pub fn carried_minor(&self, id: MemberId) -> u64 {
        let covered = self
            .contracts
            .values()
            .filter(|c| c.debtor == id && c.covered)
            .filter(|c| matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
            .fold(0u64, |s, c| s.saturating_add(c.covered_part()));
        covered.saturating_sub(self.lifted_by_debtor().get(&id).copied().unwrap_or(0))
    }

    /// `carried_minor` of every debtor, one pass over the book: what a view
    /// serving many rows reads once rather than once a row. A member that
    /// carries nothing has no entry.
    pub fn carried_by_debtor(&self) -> std::collections::BTreeMap<MemberId, u64> {
        let mut out: std::collections::BTreeMap<MemberId, u64> = std::collections::BTreeMap::new();
        for c in self.contracts.values() {
            if c.covered && matches!(c.status, ContractStatus::Active | ContractStatus::Expired) {
                let e = out.entry(c.debtor).or_insert(0);
                *e = e.saturating_add(c.covered_part());
            }
        }
        for (debtor, lift) in self.lifted_by_debtor() {
            if let Some(e) = out.get_mut(&debtor) {
                *e = e.saturating_sub(lift);
            }
        }
        out
    }

    /// What a member may confer on somebody else: their declared seed if
    /// they are a seed member, otherwise their own capacity.
    ///
    /// The two must not be conflated. Capacity is how much the community will
    /// carry YOU; seed is how much you have promised to carry others. Seed
    /// is the declaration as a ceremony seated it and stands until its
    /// declarer lowers it, because a promise that silently shrank would not be
    /// one — and it is not netted against what the seed member has already
    /// committed, because what they may confer is a limit and limits propagate
    /// freely. Only simultaneous use is bounded.
    pub fn conferrable(&self, id: MemberId) -> f64 {
        Self::from_minor(self.conferrable_minor(id))
    }

    /// `conferrable` in minor units. A non-seed-member confers its capacity,
    /// which is the credit reading (`seed_available`); a seed member confers
    /// its declaration.
    pub fn conferrable_minor(&self, id: MemberId) -> u64 {
        if let Some(&seed) = self.seed_members.get(&id) {
            return seed;
        }
        self.capacity_of_set_minor(&[id])
    }

    /// **`conferrable_minor`, up to `limit`**: the least of the two. A stake is
    /// `min(amount, conferrable)`, so what a payment needs to know is whether
    /// its payer may confer the amount, and a query that finds the amount can
    /// stop there: asked with no limit it is a full maximum flow, and opens the
    /// pool's reverse arcs whatever the forward residual carried
    /// (`flow::capacity_in`). A figure under `limit` is the conferrable whole;
    /// a figure AT `limit` says only that it is at least that.
    pub fn conferrable_minor_up_to(&self, id: MemberId, limit: u64) -> u64 {
        if let Some(&seed) = self.seed_members.get(&id) {
            return seed.min(limit);
        }
        if limit == 0 {
            return 0;
        }
        self.residual_minor(&[id as usize], limit)
    }

    /// **What the community's external seed reaches this account for** — §Standing's
    /// max-flow over the seed members' source arcs, plus this account's own
    /// declared seed.
    ///
    /// This is the write floor's basis, and the reason it is not
    /// `conferrable` is measured. `conferrable` for a seed member is their
    /// DECLARED seed, and a declaration made against capacity the community
    /// itself conferred — a promise on the strength of another promise —
    /// inflates **geometrically**, each member's declaration becoming a source
    /// arc feeding the next member's capacity, which becomes their
    /// declaration. Measured on six founders at 2500 with a single honest 300
    /// trade behind the whole chain, at the constitutional bond ceiling: the
    /// coalition's write headroom **doubles per accomplice** — 2,400 at four
    /// links, 19,200 at seven, 153,600 at ten, **614,400 at twelve** — while
    /// the real cut over the whole set stays **300** throughout. Free accounts
    /// are free, so that is not a 64× amplification, it is an unbounded write
    /// channel, and it makes "traffic is bounded by earned standing" vacuous.
    ///
    /// **`DeclareSeed` refuses every raise**, so no such chain can be built:
    /// every seed arc is ceremony-seated and `seed_members` IS the external
    /// seed. This function therefore agrees with `conferrable_gross` on every
    /// account that is not itself a seed member, and exceeds it by the
    /// account's own seed where it is. It is kept as the write floor's basis
    /// rather than folded into `conferrable`, because the two answer different
    /// questions and only one of them may ever be widened: this one is what a
    /// member has to LOSE, and `conferrable` is what they may place on
    /// somebody else.
    ///
    /// **Why capacity alone is no defence, and why this is not "read the seed".** A
    /// founding seed member's capacity is ZERO — a cut into a seed member draws
    /// on the *other* seed members, and at genesis there are none — which is
    /// exactly why the write floor read `conferrable` in the first place. It was
    /// concluded from that that the write floor could not move to the external
    /// seed "because then only seed members could write at all", and that is
    /// true of reading a member's own seed alone. It is not true of reading
    /// the max-flow OVER the covered arcs, which is the same distinction
    /// §Governance makes between a member's own seed and what the seed reaches.
    /// Measured on the same construction: every accomplice reads exactly
    /// **300**, its real reach through the one honest trade, rather than the
    /// 300…307,200 a declaration-based reading gives it, while a **founder
    /// stays at 2500** and an **honest member backed for 300 stays at 300**.
    /// The exponential is linear in the number of accounts, and linear at
    /// 1.00× — a coalition of k free keys reached through one honest edge
    /// writes exactly what k honest members with that same backing write,
    /// which is the standard the rest of the model already holds itself to.
    ///
    /// The per-member figure still over-counts a SET that shares one bottleneck,
    /// and that is inherent rather than a residue: the honest case over-counts
    /// identically, the bounding quantity is a cut, and a cut is defined over a
    /// set nobody names at write time.
    ///
    /// **It is GROSS of live credit, and that is the half a write floor is
    /// easiest to get wrong.** Mirroring `conferrable`'s netting here, on the
    /// argument that swapping one basis for the other should change only the
    /// basis. `conferrable` is a credit limit, where netting is the whole point
    /// — a unit of standing backs one obligation at a time (§Standing). A write floor
    /// is not a limit on simultaneous use: it is what a member has to LOSE, and
    /// `bond_headroom` already subtracts what they owe. Mirroring the netting
    /// therefore did two things nobody decided:
    ///
    /// - **It subtracted a member's own debt twice.** Their obligation reserves
    ///   the arcs into them, so the residual reach falls by the amount, and then
    ///   `− debt_out` takes the same amount again. Measured: a member reached for
    ///   500 who borrows 200 had reach 300 and headroom **100**, where
    ///   `prop:write-floor` says 500 − 200 = **300**.
    /// - **It subtracted everybody else's debt as well.** A member who has
    ///   borrowed nothing lost their floor because another member drew the arc
    ///   that reaches them. Measured at **20%** community utilisation: one
    ///   member draws a 500 seed member, and a second member hanging off it goes
    ///   headroom 500 → 0, allowance 32 → 0, having done nothing at all. Drawn to
    ///   its ceiling the community stopped trading altogether — every `Sale` and
    ///   a newcomer's first trade refused `ET-BND-001` — which is the
    ///   failure the comment on `bond_headroom` says must not happen, and the
    ///   opposite of what §Standing says a full ceiling does (it withholds COVER,
    ///   it does not withhold trade) and of what the client promised on the
    ///   network page.
    ///
    /// So the reached part is flat, exactly like the account's own external part
    /// beside it, and the only netting is `bond_headroom`'s own. Nothing about
    /// The write floor's basis changes: the arcs are still the covered ones, a key nobody has
    /// backed still reaches none of them, and the k-accomplice parity is
    /// re-measured under this reading rather than assumed
    /// (`tests/bonds.rs`).
    pub fn seed_reach(&self, id: MemberId) -> f64 {
        Self::from_minor(self.seed_reach_minor(id))
    }

    /// `seed_reach` in minor units — what `bond_headroom` subtracts from, and
    /// therefore the only reading in which the write floor's arithmetic is
    /// exact.
    pub fn seed_reach_minor(&self, id: MemberId) -> u64 {
        #[cfg(test)]
        REACH_CUTS.with(|c| c.set(c.get() + 1));
        let reached = flow::capacity(
            self.edges.graph(),
            &flow::Reservations::new(),
            &flow::Committed::new(),
            &self.seeds(),
            &[id as usize],
            self.flow_n(),
            u64::MAX,
        );
        reached + self.seed_members.get(&id).copied().unwrap_or(0)
    }

    /// **`seed_reach_minor`, read only up to `limit`**: the least of the two,
    /// a figure under `limit` being the reach whole. What a threshold asks
    /// (`headroom_covers`, `bond::has_something_to_lose`, the gate's batch),
    /// where the whole reach is a maximum flow over the ledger and a figure
    /// at the limit is all the answer needs. A seed member's own declaration
    /// counts first, without a cut.
    pub fn seed_reach_minor_up_to(&self, id: MemberId, limit: u64) -> u64 {
        #[cfg(test)]
        if limit == u64::MAX {
            REACH_CUTS.with(|c| c.set(c.get() + 1));
        }
        let own = self.seed_members.get(&id).copied().unwrap_or(0);
        if own >= limit {
            return limit;
        }
        let reached = flow::capacity(
            self.edges.graph(),
            &flow::Reservations::new(),
            &flow::Committed::new(),
            &self.seeds(),
            &[id as usize],
            self.flow_n(),
            limit - own,
        );
        own + reached
    }

    /// Whether `amount` fits within `debtor`'s free capacity — the covered
    /// test, asked without computing the maximum.
    pub fn fits_capacity(&self, debtor: MemberId, amount: f64) -> bool {
        let Some(m) = self.members.get(&debtor) else { return false };
        if !matches!(m.status, MemberStatus::Active) {
            return false;
        }
        let want = Self::to_minor(amount);
        want == 0 || self.residual_minor(&[debtor as usize], want) >= want
    }

    /// Bond headroom: what this member has to lose — what the seed reaches it
    /// for and the negative debt it holds — net of debt, of encumbrance they
    /// are already carrying, and of what they have forfeited.
    ///
    /// Read from **`seed_reach`** — what the community's external seed reaches
    /// this account for — and NOT from capacity, and not from `conferrable`
    /// either. Both alternatives were tried and both are measured wrong.
    ///
    /// **Plus the member's own negative debt** (`Member.pos`). A shop whose
    /// inputs come from outside is reached by no seed arc, so on the reach
    /// alone it could list no beneficiary and write nothing past its one
    /// self-act, and two such shops could not record a trade with each other
    /// at all (`ET-BND-001`: nobody signing could pay the bond). Negative debt
    /// cannot be minted: it exists only where a buyer drew cover on real
    /// capacity, and its total is bounded by the seed, so counting it opens
    /// no spam door — k accounts holding it hold what k honest holders hold.
    /// A holder owes nothing (no negative debt stands beside a debt), so the
    /// two terms never net the same debt twice. What a bond encumbered against
    /// it does not unwind when the holder then spends it or the levy takes
    /// it: the encumbrance was checked at the write and releases on schedule,
    /// and the headroom floors at zero meanwhile. It buys no ROW: a seat reads
    /// the seed's reach alone (`can_seat_minor`, the draw).
    ///
    /// Capacity cannot be it: a founding seed member has capacity ZERO, because
    /// the cut into them draws only on the OTHER seed members and at genesis
    /// nobody has backed anybody, so the one member who has demonstrably
    /// accepted a real liability could not send a single transition and the
    /// community could never make its first trade.
    ///
    /// `conferrable` is not it either, and that is the reading this one exists
    /// to replace: for a seed member it is their DECLARED seed, a promise
    /// made on the strength of another promise, and a chain of them doubles the
    /// write channel with every accomplice — 614,400 at twelve against a real
    /// cut of 300. `seed_reach` keeps what `conferrable` has right (a founder
    /// writes against what the ceremony seated) and drops what it has wrong.
    ///
    /// It stays a different reading from the credit gate. The bond gate is an
    /// admission rule for the write surface; capacity measures what the
    /// community covers. They share a ceiling but must not share a
    /// reading, or a member near their credit limit would be unable to send
    /// the very transitions that settle their way out of it. A `seed_reach`
    /// that netted live reservations would give the two readings the only part
    /// that matters in common, and the subtraction below would then take the
    /// member's own debt a second time. It is gross, and the whole of the
    /// netting is here.
    ///
    /// Neither reading is free. `seed_reach` is a max-flow over arcs a ceremony
    /// seated, so a key nobody has backed reaches none of it — which is what
    /// makes the write surface Sybil-proof by the same arithmetic as the credit
    /// surface, rather than by a quota. Measured at the set quantifier: k
    /// accomplices hold exactly what k honestly-backed members hold, 1.00×.
    pub fn bond_headroom(&self, id: MemberId) -> f64 {
        Self::from_minor(self.bond_headroom_minor(id))
    }

    /// `bond_headroom` in minor units — the reading the write gate charges in.
    pub fn bond_headroom_minor(&self, id: MemberId) -> u64 {
        let Some(m) = self.members.get(&id) else { return 0 };
        if !matches!(m.status, MemberStatus::Active) {
            return 0;
        }
        // `forfeit_reserve` is the third term, and subtracting it is what
        // makes a forfeiture mean anything. Handing the headroom back at
        // forfeiture instead makes the "sanction" a release: an abuser
        // forfeiting 2500 goes from headroom 0 to 2231 and immediately writes
        // 22 more transitions.
        //
        // The forfeited amount stays encumbered, permanently, and that is
        // the whole of the penalty: nothing is minted, nobody is owed it, and no
        // position anywhere improves — `prop:no-rent` intact. It is a
        // reservation that never returns, which is what the word already meant
        // and what §Recourse already claimed ("returns to the member on schedule
        // *unless forfeited*"). The way back is the model's own: earn more
        // standing and `conferrable` grows past it. And the recovery path stays
        // free either way, because `bond::due` prices a repaying `Sale`,
        // `Sale`, `Exit` and a `DeclareSeed` that lowers by a step or onto the
        // committed floor at zero — a forfeited
        // member can always discharge what it owes.
        //
        // `seed_reach`, not `conferrable`. See `seed_reach` for the
        // measurement: reading the declared seed made this channel double with
        // every accomplice a coalition added, on one honest trade.
        self.headroom_on(id, m, self.seed_reach_minor(id))
    }

    /// The headroom `m` holds on a reach of `reach`: the negative debt held
    /// added before anything is netted, so an encumbrance or a forfeit larger
    /// than the reach comes off it too, then its debt, its encumbrance and
    /// what it forfeited. Rising in `reach`.
    pub(crate) fn headroom_on(&self, id: MemberId, m: &Member, reach: u64) -> u64 {
        let forfeited = self.forfeit_reserve.get(&id).copied().unwrap_or(0);
        reach
            .saturating_add(m.pos)
            .saturating_sub(m.debt_out)
            .saturating_sub(m.bond_enc())
            .saturating_sub(forfeited)
    }

    /// **The reach `id` needs for its headroom, less `spent`, to cover
    /// `bond`**: the least reach at which `bond_headroom_minor(id) − spent ≥
    /// bond`, which is all a write's bond asks (`headroom_covers`, the gate's
    /// batch). Zero for no bond, and for a member whose negative debt covers
    /// it whatever the reach. `None` for a member that is not Active, whose
    /// headroom is nothing whatever it reaches.
    pub(crate) fn headroom_needs(&self, id: MemberId, spent: u64, bond: u64) -> Option<u64> {
        if bond == 0 {
            return Some(0);
        }
        let m = self.members.get(&id).filter(|m| matches!(m.status, MemberStatus::Active))?;
        let forfeited = self.forfeit_reserve.get(&id).copied().unwrap_or(0);
        let total = m
            .debt_out
            .saturating_add(m.bond_enc())
            .saturating_add(forfeited)
            .saturating_add(spent)
            .saturating_add(bond);
        Some(total.saturating_sub(m.pos))
    }

    /// **Whether `bond` is at most `bond_headroom_minor(id)`**, the reach read
    /// only as far as the bond needs (`headroom_needs`): the write's charge
    /// asks a threshold, and the whole reach is a maximum flow over the
    /// ledger. Under the need the reading is the reach itself, and the
    /// headroom is rising in the reach, so the answer is the whole figure's.
    pub fn headroom_covers(&self, id: MemberId, bond: u64) -> bool {
        let Some(need) = self.headroom_needs(id, 0, bond) else { return false };
        let Some(m) = self.members.get(&id) else { return need == 0 };
        self.headroom_on(id, m, self.seed_reach_minor_up_to(id, need)) >= bond
    }
}
