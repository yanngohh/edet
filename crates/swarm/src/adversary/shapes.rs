//! The recourse shapes of the generator: the honest deliveries, purchases and
//! cover that exercise default, staking and payment paths, drawn from their own
//! stream.

use edet_state::errors::Res;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

use crate::rng::Entropy;

use super::{hex, variant, Fuzz, Tally};

impl<E: Entropy> Fuzz<E> {
    // ---------------------------------------------------- recourse shapes --

    /// Apply `tx` as an honest client would, a fresh id and a window inside the
    /// ledger's, at the chain's clock: what a shape writes, drawing nothing
    /// from `rng`.
    fn deliver(&mut self, tx: Tx, tally: &mut Tally) -> Res<()> {
        let signers = self.natural(&tx);
        let (id, not_after, now) = (self.c.tx_id(), self.c.st.epoch + 1, self.c.st.last_begin_secs);
        note!(self, "seed {} step {}: {tx:?} | id {} (a shape)", self.index, self.step, hex(&id[..8]));
        let name = variant(&tx);
        let out = self.c.apply_at(tx, id, not_after, &signers, now);
        note!(self, "  -> {out:?}");
        tally.record(name, &out);
        self.audit(&format!("after a {name}"));
        self.trace(&format!("after a {name}"));
        out
    }

    fn purchase(seller: MemberId, buyer: MemberId, amount: f64, maturity_epochs: u64) -> Tx {
        Tx::Sale {
            seller: Party::Member(seller),
            buyer: Party::Member(buyer),
            amount,
            maturity_epochs,
            arb: None,
            offline: None,
        }
    }

    /// `creditor` stands behind `debtor` the one way it is earned: it sells
    /// on the term, on top of what the debtor holds, and is repaid `amount` in
    /// kind.
    fn stand_behind(&mut self, creditor: MemberId, debtor: MemberId, amount: f64, tally: &mut Tally) {
        let term = self.c.st.params.min_maturity_epochs;
        let held = State::from_minor(self.c.st.members.get(&debtor).map_or(0, |m| m.pos));
        if self
            .deliver(Self::purchase(creditor, debtor, amount + held, term), tally)
            .is_ok()
        {
            let _ = self.deliver(Tx::repayment(debtor, creditor, amount), tally);
        }
    }

    /// `count` distinct active members that are not seed members, drawn from
    /// `shapes`, or `None` where the community has fewer.
    fn shape_members(&mut self, count: usize) -> Option<Vec<MemberId>> {
        let mut pool: Vec<MemberId> = self
            .active()
            .into_iter()
            .filter(|m| !self.c.st.seed_members.contains_key(m))
            .collect();
        if pool.len() < count {
            return None;
        }
        for i in (1..pool.len()).rev() {
            let j = self.shapes.below(i as u64 + 1) as usize;
            pool.swap(i, j);
        }
        pool.truncate(count);
        Some(pool)
    }

    fn shape_seed_member(&mut self) -> Option<MemberId> {
        let seeds: Vec<MemberId> = self
            .seed_members()
            .into_iter()
            .filter(|m| self.c.st.members.get(m).is_some_and(|r| r.status == MemberStatus::Active))
            .collect();
        (!seeds.is_empty()).then(|| seeds[self.shapes.below(seeds.len() as u64) as usize])
    }

    /// One of the recourse scenes the alphabet's independent fields never
    /// line up: a seed member's IOU to its own defaulter, a payment into a
    /// defaulter's pieces, and a cent-sized cover over two routes followed by a
    /// downward re-denomination inside its leg's term.
    pub(super) fn shape(&mut self, tally: &mut Tally) {
        match self.shapes.below(3) {
            0 => self.own_defaulter(tally),
            1 => self.pay_a_defaulter(tally),
            _ => self.cent_cover(tally),
        }
    }

    /// **A seed member's IOU to its own defaulter**: S stands behind D, D
    /// buys covered on S's seed from X, S buys as much from D on an IOU, and D
    /// lets its purchase fall due. S then holds the piece beside its leg and
    /// owes D the IOU: a ring through the piece, which a payment to D goes
    /// round unless the piece's payment pays the leg first.
    fn own_defaulter(&mut self, tally: &mut Tally) {
        let Some(s) = self.shape_seed_member() else { return };
        let Some(m) = self.shape_members(3) else { return };
        let (d, x, y) = (m[0], m[1], m[2]);
        let term = self.c.st.params.min_maturity_epochs;
        let amount = (50 + self.shapes.below(450)) as f64;
        self.stand_behind(s, d, amount, tally);
        let _ = self.deliver(Self::purchase(x, d, amount, term), tally);
        let _ = self.deliver(Self::purchase(d, s, amount, term), tally);
        let epoch = self.c.st.epoch;
        self.run(epoch.saturating_add(term + 1));
        let paid = (1 + self.shapes.below(5_000)) as f64 / 100.0;
        let _ = self.deliver(Self::purchase(d, y, paid, 0), tally);
    }

    /// **A payment into a defaulter's pieces**: a holder of negative debt buys
    /// from a member that owes a piece some seed member keeps beside a leg,
    /// so the piece is paid by a receipt of its debtor's and its payment
    /// reaches the leg's holder.
    fn pay_a_defaulter(&mut self, tally: &mut Tally) {
        let debtors: Vec<MemberId> = self
            .c
            .st
            .members
            .values()
            .flat_map(|m| m.legs.iter().map(|&(_, piece)| piece))
            .filter_map(|piece| self.c.st.contracts.get(&piece))
            .filter(|c| c.outstanding > 0 && matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
            .map(|c| c.debtor)
            .collect();
        if debtors.is_empty() {
            return;
        }
        let d = debtors[self.shapes.below(debtors.len() as u64) as usize];
        let holders: Vec<(MemberId, u64)> = self
            .c
            .st
            .members
            .values()
            .filter(|m| m.id != d && m.pos > 0)
            .map(|m| (m.id, m.pos))
            .collect();
        if holders.is_empty() {
            return;
        }
        let (h, pos) = holders[self.shapes.below(holders.len() as u64) as usize];
        let amount = State::from_minor(1 + self.shapes.below(pos));
        let _ = self.deliver(Self::purchase(d, h, amount, 0), tally);
    }

    /// **A cent-sized cover over two routes, then a downward re-denomination
    /// inside its leg's term.** A seed member stands behind a new member D
    /// directly and through a new intermediary B, each stake the least a
    /// repayment admits, which boundaries of decay take to one minor unit
    /// apiece; D buys covered over the two routes and lets it fall due, and the
    /// seed re-denominates down before the leg does, which floors both routes
    /// away and leaves the piece holding nothing beside its leg — the levy
    /// then lends the leg beside it. Sized in minor units off the
    /// dust in force, since re-denominations move it; D and B are seated by
    /// selling, so they owe nothing and a receipt of theirs is theirs to hold;
    /// the seed member holding the least negative debt steps in, so the
    /// default writes a leg rather than paying it from a balance; and a
    /// re-denomination still cooling is waited out first.
    fn cent_cover(&mut self, tally: &mut Tally) {
        let mut seeds: Vec<(u64, MemberId)> = self
            .seed_members()
            .into_iter()
            .filter_map(|m| self.c.st.members.get(&m).filter(|r| r.status == MemberStatus::Active))
            .map(|r| (r.pos, r.id))
            .collect();
        seeds.sort_unstable();
        let Some(&(_, u)) = seeds.first() else { return };
        let Some(m) = self.shape_members(1) else { return };
        let x = m[0];
        let p = &self.c.st.params;
        let (term, cooldown) = (p.min_maturity_epochs, p.gov_cooldown_epochs);
        if let Some(last) = p.last_redenom_epoch {
            if self.c.st.epoch <= last.saturating_add(cooldown) {
                self.run(last.saturating_add(cooldown + 1));
            }
        }
        let units = self.c.st.params.dust_minor().max(1) + 1;
        let cents = State::from_minor(units);
        // Two new members with nothing behind them: each sells, so it owes
        // nothing.
        let mut seated = Vec::new();
        for _ in 0..2 {
            let fresh = self.mint();
            let seat = Tx::Sale {
                seller: Party::Key(fresh),
                buyer: Party::Member(x),
                amount: State::from_minor(100 * units),
                maturity_epochs: term,
                arb: None,
                offline: None,
            };
            if self.deliver(seat, tally).is_err() {
                return;
            }
            let Some(id) = self.c.st.member_of_key(&fresh) else { return };
            seated.push(id);
        }
        let (d, b) = (seated[0], seated[1]);
        self.stand_behind(u, d, cents, tally);
        self.stand_behind(u, b, State::from_minor(1_000 * units), tally);
        self.stand_behind(b, d, cents, tally);
        let epoch = self.c.st.epoch;
        self.run(epoch.saturating_add(units - 1));
        let _ = self.deliver(Self::purchase(x, d, cents, term), tally);
        let epoch = self.c.st.epoch;
        self.run(epoch.saturating_add(term + 1));
        let (num, den) = [(61, 100), (6_066, 10_000), (2, 3), (4, 5)][self.shapes.below(4) as usize];
        let pid = self.c.st.next_proposal;
        if self
            .deliver(Tx::Propose { author: u, kind: ProposalKind::Redenominate { num, den } }, tally)
            .is_err()
        {
            return;
        }
        for s in self.seed_members() {
            if self.c.st.proposals.get(&pid).is_none_or(|p| p.enacted) {
                break;
            }
            let _ = self.deliver(Tx::Assent { member: s, proposal: pid }, tally);
        }
    }
}
