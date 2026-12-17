//! **Sells and never spends.** A member who takes negative debt for what it
//! sells and sits on it. Negative debt nobody directs keeps its value, and no
//! debtor is relieved by it. What it holds past its stamp carries a covered
//! debt that falls due unpaid for a term, owed to it whole and credited back
//! if it falls due again (`sale::carry`); what it risks is a default: a leg a
//! seed member lets fall due is lent from the community's negative debt, every
//! holder in proportion to what it holds (`sale::levy_legs`), and comes back
//! only as the seed member pays it back. What the probe has to show is that a
//! part outlives its stamp.
//! Sitting on negative debt confers nothing — only paying a debt down stakes
//! the debtor — though an IOU it sold on and was repaid in kind writes its
//! stake, as any creditor's does. It signs a repayment in kind as any creditor
//! being paid does (`intent::is_payment_to_me`), a carried piece's included:
//! the carry made a claim of negative debt it would not spend, and the claim
//! is paid in kind.

use edet_state::types::*;

use super::Seating;
use crate::intent::{AgentRef, Ask, Intent, Role};
use crate::rng::Rng;
use crate::strategy::{AgentView, Probe, Strategy};

#[derive(Clone, Debug)]
pub struct Params {
    /// Probability of offering a sale in a tick.
    pub rate: f64,
    pub mean_amount_minor: u64,
}

impl Default for Params {
    fn default() -> Self {
        Params { rate: 0.35, mean_amount_minor: 10_000 }
    }
}

pub struct Hoarder {
    p: Params,
    me: MemberId,
    /// The most it ever held.
    held_max: u64,
    /// The most it held in debts it carried (`Contract::carried`).
    carried_max: u64,
    /// What the levy took from it for a leg, as the ledger counts it: every
    /// rise in what the levy holds of it (`Member.levied`). A piece it carried
    /// and was paid in kind leaves it too, and is no levy.
    taken: u64,
    /// `Member.levied` at the last observation.
    levied: u64,
    /// Whether a part of its balance was ever held past its stamp.
    stale: bool,
    out_degree: usize,
}

impl Hoarder {
    pub fn new(p: Params, at: &Seating) -> Self {
        Hoarder { p, me: at.seat, held_max: 0, carried_max: 0, taken: 0, levied: 0, stale: false, out_degree: 0 }
    }
}

impl Strategy for Hoarder {
    fn name(&self) -> &'static str {
        "hoarder"
    }

    /// It offers its goods to whoever can pay — a balance, or its own cover —
    /// and buys from nobody.
    fn act(&mut self, view: &AgentView, rng: &mut Rng) -> Vec<Intent> {
        if view.st.members.get(&self.me).is_none_or(|m| m.status != MemberStatus::Active) {
            return Vec::new();
        }
        if !rng.chance(self.p.rate) {
            return Vec::new();
        }
        let peers = view.counterparties();
        let Some(&buyer) = rng.pick(&peers) else { return Vec::new() };
        let can_pay = view
            .st
            .members
            .get(&buyer)
            .map_or(0, |m| m.pos)
            .saturating_add(view.capacity_minor(buyer));
        let amount = rng.amount_minor(self.p.mean_amount_minor).min(can_pay);
        if amount <= view.st.params.dust_minor() {
            return Vec::new();
        }
        vec![Intent::Sell {
            seller: AgentRef::Member(self.me),
            buyer: AgentRef::Member(buyer),
            amount_minor: amount,
            term: view.min_term(),
        }]
    }

    /// It sells to anybody, on any terms, and never buys: a buyer's balance is
    /// what it collects, and spending it is the one thing it will not do. It
    /// is paid as any creditor is, in kind included.
    fn consents(&mut self, _view: &AgentView, ask: &Ask, _rng: &mut Rng) -> bool {
        crate::intent::is_payment_to_me(ask) || matches!(ask.role, Role::Creditor | Role::Seller)
    }

    fn observe(&mut self, view: &AgentView, _log: &[crate::intent::AgentLog]) {
        let Some(m) = view.st.members.get(&self.me) else { return };
        let carried: u64 = view
            .st
            .contracts
            .values()
            .filter(|c| c.creditor == self.me && c.carried())
            .fold(0u64, |s, c| s.saturating_add(c.outstanding));
        if m.levied > self.levied {
            self.taken += m.levied - self.levied;
        }
        self.levied = m.levied;
        self.held_max = self.held_max.max(m.pos);
        self.carried_max = self.carried_max.max(carried);
        self.stale |= m.pos_parts.first().is_some_and(|&(gone, _)| gone <= view.epoch());
        self.out_degree = view.st.edges.keys().filter(|&&(c, _)| c as MemberId == self.me).count();
    }

    fn probe(&self) -> Probe {
        Probe {
            what: "what it sits on outlives its stamp",
            reached: self.held_max > 0 && self.stale,
            detail: format!(
                "held at most {}, carried at most {}, taken for legs {}, a part outlived its stamp: {}, out-degree {}",
                self.held_max, self.carried_max, self.taken, self.stale, self.out_degree
            ),
        }
    }
}
