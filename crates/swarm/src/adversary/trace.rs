//! The trace invariants of the generator: the standing leg pairs, the lent
//! total, and the audits that read two states or one.

use edet_state::invariants::audit;
use edet_state::types::*;

use crate::rng::Entropy;

use super::{Fuzz, Lent, Pair};

impl<E: Entropy> Fuzz<E> {
    // ------------------------------------------------------ the trace --

    /// Every leg pair whose leg and piece both stand, and what each owes.
    pub(super) fn standing_pairs(&self) -> Vec<Pair> {
        let st = &self.c.st;
        let live = |id: ContractId| {
            st.contracts
                .get(&id)
                .filter(|c| c.outstanding > 0 && matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
        };
        st.members
            .values()
            .flat_map(|m| m.legs.iter().map(move |&(leg, piece)| (m.id, leg, piece)))
            .filter_map(|(holder, leg, piece)| {
                let (l, p) = (live(leg)?, live(piece)?);
                (p.owed == Owed::Creditor && p.creditor == holder).then_some(Pair {
                    holder,
                    leg,
                    piece,
                    leg_owed: l.outstanding,
                    piece_owed: p.outstanding,
                })
            })
            .collect()
    }

    /// **While a leg stands, its piece is never paid further below it.** What
    /// the defaulter pays on the piece pays the leg as much (`sale::receive`,
    /// `Packet::leg`), and what nets in kind, by a repayment, a purchase's
    /// netting, a lap round a ring or the boundary's rings, stops at the leg
    /// (`in_kind_part`). So across any write that re-denominates nothing,
    /// for every pair standing before and after it, the piece less the leg
    /// never falls below where it stood or below nothing, whichever is lower.
    /// Only a re-denomination, flooring the piece by route and the leg as one
    /// amount, may leave a piece below its leg, and nothing after it may lower
    /// the gap further. Checked after every write the run makes.
    pub(super) fn trace(&mut self, when: &str) {
        let now = self.standing_pairs();
        let v_base = self.c.st.params.v_base;
        if v_base == self.v_base {
            for was in &self.pairs {
                let Some(is) = now.iter().find(|p| p.leg == was.leg && p.piece == was.piece) else { continue };
                let gap = |p: &Pair| (p.piece_owed as i128 - p.leg_owed as i128).min(0);
                if gap(is) < gap(was) {
                    panic!(
                        "seed {} step {}: {when}, the piece {} of member {} fell below its leg {}: \
                         {} against {} before, {} against {} after",
                        self.index,
                        self.step,
                        was.piece,
                        was.holder,
                        was.leg,
                        was.piece_owed,
                        was.leg_owed,
                        is.piece_owed,
                        is.leg_owed
                    );
                }
            }
        }
        self.pairs = now;
        self.trace_lent(when, v_base == self.v_base);
        self.v_base = v_base;
    }

    /// What the levy lent of the legs that still owe, `recovered` and the
    /// epoch, now.
    pub(super) fn lent_now(&self) -> Lent {
        let st = &self.c.st;
        Lent {
            legs: st
                .contracts
                .values()
                .filter(|c| c.lent > 0)
                .filter(|c| matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
                .map(|c| (c.id, c.lent))
                .collect(),
            exited: st
                .contracts
                .values()
                .filter(|c| c.creditor_part() > 0 && c.debtor != c.creditor)
                .filter(|c| matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
                .filter(|c| st.members.get(&c.creditor).is_some_and(|m| m.status == MemberStatus::Exited))
                .map(|c| (c.id, c.creditor_part()))
                .collect(),
            held: st
                .members
                .values()
                .filter(|m| m.pos > 0 && m.status != MemberStatus::Exited)
                .map(|m| (m.id, m.pos))
                .collect(),
            recovered: st.recovered,
            epoch: st.epoch,
        }
    }

    /// **What the levy lent of a leg is paid only by its debtor's receipts,
    /// never netted, into the reserve, and the reserve falls only at the
    /// boundary.** Inside an epoch, across a write that re-denominates
    /// nothing, no leg is lent (the levy runs at the boundary), none has more
    /// lent than it had, and what the lent parts were paid down is what
    /// `recovered` rose by, save the dust a receipt forgives where it closes a
    /// leg (`close_if_paid`): a netting in kind, a lap round a ring or a
    /// payment to a creditor would lower a leg and raise nothing. What an IOU
    /// owed to an exited creditor was paid, which goes to the reserve too,
    /// widens what it may have risen by and never what it must have. What a
    /// suspended holder held when it exited goes to the reserve whole, so it
    /// is added to both. It never falls inside an epoch, since only the
    /// hand-back and the levy draw it.
    fn trace_lent(&mut self, when: &str, same_unit: bool) {
        let now = self.lent_now();
        let was = std::mem::replace(&mut self.lent, now.clone());
        if !same_unit || now.epoch != was.epoch {
            return;
        }
        let fail = |what: String| -> ! { panic!("seed {} step {}: {when}, {what}", self.index, self.step) };
        let mut paid: u64 = 0;
        let mut closed: u64 = 0;
        for (&id, &owed) in &now.legs {
            match was.legs.get(&id) {
                None => fail(format!("leg {id} was lent inside an epoch")),
                Some(&before) if owed > before => fail(format!("leg {id} has {owed} lent, more than its {before}")),
                Some(&before) => paid += before - owed,
            }
        }
        for (&id, &before) in &was.legs {
            if !now.legs.contains_key(&id) {
                paid += before;
                closed += 1;
            }
        }
        let rose = now
            .recovered
            .checked_sub(was.recovered)
            .unwrap_or_else(|| fail(format!("recovered fell from {} to {}", was.recovered, now.recovered)));
        let to_exited: u64 = was
            .exited
            .iter()
            .map(|(id, &before)| before.saturating_sub(now.exited.get(id).copied().unwrap_or(0)))
            .sum();
        let gave_up: u64 = was
            .held
            .iter()
            .filter(|(id, _)| self.c.st.members.get(id).is_some_and(|m| m.status == MemberStatus::Exited))
            .map(|(_, &held)| held)
            .sum();
        let dust = self.c.st.params.dust_minor();
        if rose > paid + to_exited + gave_up || paid + gave_up > rose + dust * closed {
            fail(format!(
                "the lent legs were paid {paid}, exited creditors were paid {to_exited}, exits gave up {gave_up}, \
                 and recovered rose {rose}"
            ));
        }
    }

    /// The cold audit, asked by the harness itself so its verdict names the
    /// seed and the step.
    pub(super) fn audit(&self, when: &str) {
        if let Err(v) = audit(&self.c.st) {
            panic!("seed {} step {}: the audit refused the state {when}: {v:?}", self.index, self.step);
        }
    }
}
