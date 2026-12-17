//! The seed roll and the levy: the external seed, what each seed member's
//! declaration counts for live, when a vote lapses, and a member's sales.

use edet_kernel::constants as k;

use crate::types::*;

use super::State;

impl State {
    /// The external seed, `Σ seed`: what the community's seed members have
    /// undertaken to carry, every unit of it seated by a ceremony — genesis,
    /// plus every §Governance amendment since.
    ///
    /// This is the honest figure §Standing states in prose: *a community's real
    /// covered credit is its genesis seed, plus whatever later seed members
    /// can pay from outside it.* There is no larger "declared total" to show
    /// beside it — that figure answers "how much has been promised on the
    /// strength of another promise", and a declaration cannot be raised at
    /// all, so the two are one.
    pub fn external_seed(&self) -> f64 {
        Self::from_minor(self.external_minor())
    }

    /// The external seed in minor units: the declarations, which cover, floor
    /// a withdrawal and cap the seats.
    pub(crate) fn external_minor(&self) -> u64 {
        self.seed_members.values().sum()
    }

    /// **The seed a member votes with**: nothing while its vote has lapsed for
    /// silence (`vote_lapses_at`), and otherwise its declaration, less what
    /// the levy lent of its legs and it has left unpaid more than
    /// `k::LEVY_FRANCHISE_TERMS` terms past their dates (`Contract.lent` on a
    /// leg of its own with `maturity_epoch + LEVY_FRANCHISE_TERMS × term <
    /// epoch`). A seed member that owes inside its term, or whose lent leg is
    /// inside that grace, votes with its whole declaration; a defaulted founder
    /// that never sells does not keep the vote for ever, nor does one that
    /// signs nothing. Nobody imposes either discount: the debt is the member's
    /// own, read off its own rows, undone the day it repays, since a receipt
    /// pays a leg's lent part first; the silence is undone by its next
    /// signature. Only the vote reads it — what an assent weighs, the
    /// electorate it is counted in, an amendment's bar and the amendment rate —
    /// and the declaration keeps everything else: cover, the committed floor,
    /// the seats and the room a default locks. Read off the
    /// member's rows at every call (`journal::Book::rows_of`), cached nowhere.
    pub fn live_seed_minor(&self, id: MemberId) -> u64 {
        if self.vote_lapsed(id) {
            return 0;
        }
        self.levy_live_seed_minor(id)
    }

    /// **The epoch past which a seed member's vote lapses for silence**:
    /// `Member.last_signed_epoch` plus `k::FRANCHISE_SILENCE_TERMS` of the
    /// chain's terms, `None` for a member that declares no seed. A row never
    /// stamped (a ceremony's, before the block that brings the chain to the
    /// wall clock) reads as signing now, so a fresh chain's climb lapses
    /// nobody. Served on `/member` to the member and a validator
    /// (`seed.vote_lapses_at`).
    ///
    /// **The clock does not run under a sanction**: `None` while the member
    /// is suspended, decided. A suspended member may sign only a lowering of
    /// its seed, its exit or an assent to its own reinstatement, and the
    /// lowering is refused once its seed is wholly drawn, so a coalition at
    /// the ordinary bar could suspend the rest, wait out the window and own
    /// the live roll: suspension as a franchise act. The reinstatement stamps
    /// the member (`apply::assent`'s `Unsuspend`), so its window restarts
    /// there and not at the signature before the suspension.
    pub fn vote_lapses_at(&self, id: MemberId) -> Option<u64> {
        if !self.seed_members.contains_key(&id) {
            return None;
        }
        let m = self.members.get(&id)?;
        if m.status == MemberStatus::Suspended {
            return None;
        }
        let signed = if m.last_signed_epoch == 0 { self.epoch } else { m.last_signed_epoch };
        let window = k::FRANCHISE_SILENCE_TERMS.saturating_mul(self.params.min_maturity_epochs);
        Some(signed.saturating_add(window))
    }

    /// Whether a seed member's vote has lapsed for silence: the epoch is past
    /// `vote_lapses_at`.
    pub fn vote_lapsed(&self, id: MemberId) -> bool {
        self.vote_lapses_at(id).is_some_and(|at| self.epoch > at)
    }

    /// The live seed with silence set aside: the declaration less the stale
    /// levy debt. What a lapsed founder's own `Assent` is weighed on, since
    /// the assent is the signature that restores it (`apply::assent`); what
    /// the second bar reads, on which an act the live roll carries only
    /// because seed members fell silent waits three terms (`apply::standing`);
    /// and what a seed member's assent to a recovery is weighed on, as an
    /// assent restores it (`edet_node::recovery::quorum`).
    pub fn levy_live_seed_minor(&self, id: MemberId) -> u64 {
        let Some(&seed) = self.seed_members.get(&id) else { return 0 };
        let grace = k::LEVY_FRANCHISE_TERMS.saturating_mul(self.params.min_maturity_epochs);
        let stale = |c: &Contract| {
            c.debtor == id
                && c.creditor == id
                && c.lent > 0
                && matches!(c.status, ContractStatus::Active | ContractStatus::Expired)
                && c.maturity_epoch.saturating_add(grace) < self.epoch
        };
        let lent = match self.contracts.rows_of(id) {
            Some(ids) => ids
                .filter_map(|cid| self.contracts.get(&cid))
                .filter(|c| stale(c))
                .fold(0u64, |s, c| s.saturating_add(c.lent)),
            None => self
                .contracts
                .values()
                .filter(|c| stale(c))
                .fold(0u64, |s, c| s.saturating_add(c.lent)),
        };
        seed.saturating_sub(lent)
    }

    /// The roll's live seed, `Σ live_seed_minor`: what every vote is counted
    /// in (`apply::governance_mass`) and what the amendment rate is measured on
    /// (`seed::rate_base`), so a seed hollowed by unpaid levy debt widens no
    /// door.
    pub fn live_external_minor(&self) -> u64 {
        self.seed_members
            .keys()
            .fold(0u64, |s, &id| s.saturating_add(self.live_seed_minor(id)))
    }

    /// **What a member sold in the last term and in this one**, minor units,
    /// `(last, this)`, read off its tally (`Member.sold`) however long ago it
    /// last sold: a tally keyed by this term holds both, one keyed by the last
    /// term holds the last and nothing for this one, and an older one nothing
    /// for either. No transition reads it; the views do.
    pub fn sold_minor(&self, id: MemberId) -> (u64, u64) {
        let Some(m) = self.members.get(&id) else { return (0, 0) };
        let now = self.term_of(self.epoch);
        let s = m.sold;
        if s.term == now {
            (s.before, s.this)
        } else if s.term.saturating_add(1) == now {
            (s.this, 0)
        } else {
            (0, 0)
        }
    }

    /// **Count a sale on its seller's tally**, rotating the tally where the
    /// sale lands in a later term than the one it keeps (`Member.sold`): the
    /// term after moves this term's figure back one, a later one clears
    /// both, so no boundary walks the members. Saturating, since a tally is
    /// read by no rule and must never refuse the sale it counts.
    pub(crate) fn count_sale(&mut self, seller: MemberId, amount: u64) {
        if amount == 0 {
            return;
        }
        let now = self.term_of(self.epoch);
        let Some(m) = self.members.get_mut(&seller) else { return };
        let s = &mut m.sold;
        if s.term != now {
            s.before = if s.term.saturating_add(1) == now { s.this } else { 0 };
            s.this = 0;
            s.term = now;
        }
        s.this = s.this.saturating_add(amount);
    }
}
