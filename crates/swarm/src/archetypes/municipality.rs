//! **Buys all year and sells little: a debt only the collectivity drains.**
//! Streets, lights, bridges — a municipality buys works and maintenance from
//! its residents on the community's cover, and what it sells, if anything, is
//! the services residents are billed for. Its debt is structural, the opposite
//! of a hoarder's surplus, and what pays it down is the residents: a bill
//! recorded as a purchase (`tax`), the shares of their proceeds they direct to
//! it, and what they hold runs down through that listing.
//!
//! The probe is the one a town hall is judged by: its debt never stands in
//! default, so the seed members never step in for it.

use edet_state::types::*;

use super::Seating;
use crate::intent::{AgentRef, Ask, Intent, Role};
use crate::rng::Rng;
use crate::strategy::{AgentView, Probe, Strategy};

#[derive(Clone, Debug)]
pub struct Params {
    /// Probability of buying works or maintenance in a tick.
    pub rate: f64,
    pub mean_amount_minor: u64,
    /// The term it buys on: inside the cover horizon, or nothing is covered.
    pub term: u64,
    /// **A bill recorded as a purchase**: every `every` ticks it sells each
    /// resident `amount` of services. What compels a resident to accept is
    /// the law, outside the ledger; honest residents consent as buyers.
    pub tax: Option<(u64, u64)>,
}

impl Default for Params {
    fn default() -> Self {
        Params { rate: 0.5, mean_amount_minor: 20_000, term: 90, tax: None }
    }
}

pub struct Municipality {
    p: Params,
    me: MemberId,
    /// Rows it owed that the sweep expired, counted once each.
    expired_owed: std::collections::BTreeSet<ContractId>,
    /// The most it ever owed.
    owed_max: u64,
    owed: u64,
}

impl Municipality {
    pub fn new(p: Params, at: &Seating) -> Self {
        Municipality { p, me: at.seat, expired_owed: Default::default(), owed_max: 0, owed: 0 }
    }
}

impl Strategy for Municipality {
    fn name(&self) -> &'static str {
        "municipality"
    }

    fn act(&mut self, view: &AgentView, rng: &mut Rng) -> Vec<Intent> {
        if view.st.members.get(&self.me).is_none_or(|m| m.status != MemberStatus::Active) {
            return Vec::new();
        }
        let peers = view.counterparties();
        let mut out = Vec::new();
        if rng.chance(self.p.rate) {
            if let Some(&seller) = rng.pick(&peers) {
                out.push(Intent::Sell {
                    seller: AgentRef::Member(seller),
                    buyer: AgentRef::Member(self.me),
                    amount_minor: rng.amount_minor(self.p.mean_amount_minor),
                    term: self.p.term,
                });
            }
        }
        if let Some((every, amount)) = self.p.tax {
            if every > 0 && view.tick > 0 && view.tick.is_multiple_of(every) {
                for &resident in &peers {
                    out.push(Intent::Sell {
                        seller: AgentRef::Member(self.me),
                        buyer: AgentRef::Member(resident),
                        amount_minor: amount,
                        term: view.min_term(),
                    });
                }
            }
        }
        out
    }

    /// It is paid by whoever pays; it sells only the services it bills, and
    /// buys only what it asked for.
    fn consents(&mut self, _view: &AgentView, ask: &Ask, _rng: &mut Rng) -> bool {
        crate::intent::is_payment_to_me(ask) || matches!(ask.role, Role::Guardian)
    }

    fn observe(&mut self, view: &AgentView, _log: &[crate::intent::AgentLog]) {
        let Some(m) = view.st.members.get(&self.me) else { return };
        self.owed = m.debt_out;
        self.owed_max = self.owed_max.max(m.debt_out);
        for cid in view.debts_of(self.me) {
            if view.st.contracts.get(&cid).is_some_and(|c| c.status == ContractStatus::Expired) {
                self.expired_owed.insert(cid);
            }
        }
    }

    fn probe(&self) -> Probe {
        Probe {
            what: "the collectivity drains the town's debt before it falls due",
            reached: self.owed_max > 0 && self.expired_owed.is_empty(),
            detail: format!(
                "owed at most {}, owes {}, rows that fell into default {}",
                self.owed_max,
                self.owed,
                self.expired_owed.len()
            ),
        }
    }
}
