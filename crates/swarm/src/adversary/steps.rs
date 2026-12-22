//! The steps of a run: submitting a transaction under its envelope, advancing
//! days and terms, and the acts that build a path's precondition (the end of
//! time, renewals, rings, disputes, sieges, ceremonies).

use edet_kernel::constants as k;
use edet_state::errors::{Error, Res, ET_BOND_EXHAUSTED};
use edet_state::invariants::audit;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

use crate::driver::bonded_dud;
use crate::rng::Entropy;

use super::{hex, variant, Fuzz, Tally, MATURITY};

impl<E: Entropy> Fuzz<E> {
    // --------------------------------------------------------- the steps --

    /// Apply `tx` under an envelope that is fresh and inside its window most of
    /// the time, and otherwise a replay, a replayed id under another window, a
    /// window already past or longer than the ledger accepts, or a block clock
    /// behind the chain, across a boundary, or at the end of time.
    pub(super) fn submit(&mut self, tx: Tx, signers: Vec<Key>) -> Res<()> {
        let epoch = self.c.st.epoch;
        let (id, not_after) = match self.weighted(&[90, 4, 3, 3]) {
            1 if !self.spent.is_empty() => self.pick(&self.spent.clone()),
            2 if !self.spent.is_empty() => {
                let (id, _) = self.pick(&self.spent.clone());
                (id, epoch.saturating_add(self.rng.below(k::MAX_TX_LIFETIME_EPOCHS + 1)))
            }
            3 => {
                let past = self.pick(&[
                    0,
                    epoch.saturating_sub(1),
                    epoch.saturating_add(k::MAX_TX_LIFETIME_EPOCHS + 1),
                    u64::MAX,
                ]);
                (self.c.tx_id(), past)
            }
            _ => (self.c.tx_id(), epoch.saturating_add(self.rng.below(k::MAX_TX_LIFETIME_EPOCHS + 1))),
        };
        let last = self.c.st.last_begin_secs;
        let now = match self.weighted(&[96, 1, 1, 1, 1]) {
            0 => last,
            1 => last.saturating_sub(1 + self.rng.below(3 * k::EPOCH_SECS)),
            2 => self
                .c
                .st
                .epoch_start(epoch.saturating_add(1))
                .saturating_add(self.rng.below(k::EPOCH_SECS)),
            3 => u64::MAX,
            _ => 0,
        };
        note!(
            self,
            "seed {} step {}: {tx:?} | id {} not_after {not_after} now {now} signers {shown:?}",
            self.index,
            self.step,
            hex(&id[..8]),
            shown = signers.iter().map(|s| hex(s)).collect::<Vec<String>>(),
        );
        let name = variant(&tx);
        if now == u64::MAX {
            let out = self.end_of_time(Some((tx, id, not_after, signers)));
            note!(self, "  -> {out:?} (on a copy)");
            return out;
        }
        let out = self.c.apply_at(tx, id, not_after, &signers, now);
        note!(self, "  -> {out:?}");
        self.spent.push((id, not_after));
        if self.spent.len() > 64 {
            self.spent.remove(0);
        }
        self.audit(&format!("after a {name}"));
        self.trace(&format!("after a {name}"));
        out
    }

    /// Move the clock: a block on the next day; the chain running a few
    /// days, a term or a year, a block a day (`Driver::goto`); halted for many
    /// thousands of days, the next block resuming the ledger one epoch on
    /// (`Driver::outage`, `State::pauses`); or a block at the end of time,
    /// on a copy (`end_of_time`).
    pub(super) fn advance(&mut self) {
        let epoch = self.c.st.epoch;
        match self.weighted(&[40, 28, 14, 10, 5, 3]) {
            0 => {
                let now = self
                    .c
                    .st
                    .epoch_start(epoch.saturating_add(1))
                    .saturating_add(self.rng.below(k::EPOCH_SECS));
                self.block(now)
            }
            1 => {
                let days = 2 + self.rng.below(9);
                self.run(epoch.saturating_add(days))
            }
            2 => {
                let days = 11 + self.rng.below(50);
                self.run(epoch.saturating_add(days))
            }
            3 => {
                let days = 61 + self.rng.below(340);
                self.run(epoch.saturating_add(days))
            }
            4 => {
                let days = 2_000 + self.rng.below(k::MAX_EPOCH_ADVANCE_PER_BLOCK - 1_999);
                note!(self, "seed {} step {}: halted {days} days, from epoch {epoch}", self.index, self.step);
                self.c.outage(days);
                self.crank_done();
            }
            _ => {
                let _ = self.end_of_time(None);
            }
        }
    }

    fn block(&mut self, now: u64) {
        let epoch = self.c.st.epoch;
        note!(self, "seed {} step {}: a block at {now}, from epoch {epoch}", self.index, self.step);
        self.c.begin(now);
        self.crank_done();
    }

    /// The chain running to ledger epoch `epoch`, a block a day.
    pub(super) fn run(&mut self, epoch: u64) {
        let from = self.c.st.epoch;
        note!(self, "seed {} step {}: running to epoch {epoch}, from epoch {from}", self.index, self.step);
        self.c.goto(epoch);
        self.crank_done();
    }

    fn crank_done(&mut self) {
        note!(self, "  -> epoch {}, {} days paused", self.c.st.epoch, self.c.st.paused_days());
        self.audit("after the epoch crank");
        self.trace("after the epoch crank");
    }

    /// **A block at the end of time, on a copy of the chain**, with `tx` in
    /// it where one is given. It must return, clamped or paused, and leave a
    /// state the audit passes. On the run's own chain it would end the run's
    /// clock: every later block is at or before it, so the ledger opens no
    /// day again and the rest of the run would exercise no crank.
    fn end_of_time(&mut self, tx: Option<(Tx, [u8; 32], u64, Vec<Key>)>) -> Res<()> {
        let epoch = self.c.st.epoch;
        note!(
            self,
            "seed {} step {}: a block at the end of time, from epoch {epoch}, on a copy",
            self.index,
            self.step
        );
        let mut copy = self.c.clone_for_control();
        let out = match tx {
            Some((tx, id, not_after, signers)) => copy.apply_at(tx, id, not_after, &signers, u64::MAX),
            None => {
                copy.begin(u64::MAX);
                Ok(())
            }
        };
        if let Err(v) = audit(&copy.st) {
            panic!("seed {} step {}: the audit refused the state at the end of time: {v:?}", self.index, self.step);
        }
        out
    }

    /// Standing renewed the one way it is earned: a seed member lends and the
    /// debtor repays, so decay and defaults do not leave the rest of the run
    /// refused at the gate.
    pub(super) fn renew(&mut self, tally: &mut Tally) {
        let seeds = self.seed_members();
        let creditor = self.pick_or(&seeds, 0);
        let others: Vec<MemberId> = self.active().into_iter().filter(|&m| m != creditor).collect();
        let debtor = self.pick_or(&others, 3);
        let amount = (100 + self.rng.below(900)) as f64;
        let lend = Tx::Sale {
            seller: Party::Member(creditor),
            buyer: Party::Member(debtor),
            amount,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        };
        let signers = self.natural(&lend);
        let out = self.submit(lend, signers);
        tally.record("Sale", &out);
        if out.is_ok() {
            let repay = Tx::repayment(debtor, creditor, amount);
            let signers = self.natural(&repay);
            tally.record("Sale", &self.submit(repay, signers));
        }
    }

    /// A ring of IOUs falling due together, three or four members long, for
    /// the sweep to net once they are in default.
    pub(super) fn ring(&mut self, tally: &mut Tally) {
        let mut members = self.active();
        self.shuffle(&mut members);
        members.truncate(3 + self.rng.below(2) as usize);
        if members.len() < 3 {
            return;
        }
        let term = self.c.st.params.min_maturity_epochs;
        for i in 0..members.len() {
            let tx = Tx::Sale {
                seller: Party::Member(members[i]),
                buyer: Party::Member(members[(i + 1) % members.len()]),
                amount: (20 + self.rng.below(400)) as f64,
                maturity_epochs: term,
                arb: None,
                offline: None,
            };
            let signers = self.natural(&tx);
            tally.record("Sale", &self.submit(tx, signers));
        }
    }

    /// Every arbiter of an open panel attests, at amounts around and past
    /// what the panel was consented for, so the sweep mints an award when the
    /// window closes.
    pub(super) fn dispute(&mut self, tally: &mut Tally) {
        let epoch = self.c.st.epoch;
        let open: Vec<(ContractId, Vec<MemberId>, u64)> = self
            .c
            .st
            .contracts
            .values()
            .filter_map(|c| {
                let a = c.arb.as_ref()?;
                let open = !c.arb_awarded && epoch <= c.created_epoch.saturating_add(a.window_epochs);
                open.then(|| (c.id, a.arbiters.iter().copied().collect(), a.amount))
            })
            .collect();
        if open.is_empty() {
            return;
        }
        let i = self.rng.below(open.len() as u64) as usize;
        let (row, panel, amount) = open[i].clone();
        for arbiter in panel {
            let attested = if self.sane() {
                State::from_minor(self.rng.below(amount.saturating_mul(2).saturating_add(1)))
            } else {
                self.amount()
            };
            let tx = Tx::ArbAttest { contract: row, arbiter, amount: attested };
            let signers = self.natural(&tx);
            tally.record("ArbAttest", &self.submit(tx, signers));
        }
    }

    /// A member who keeps writing past its bond, epoch after epoch, one epoch
    /// a block, until the sweep forfeits what it holds encumbered.
    pub(super) fn siege(&mut self, tally: &mut Tally) {
        let dust = self.c.st.params.dust;
        let payers: Vec<MemberId> = self
            .active()
            .into_iter()
            .filter(|&m| !self.c.st.seed_members.contains_key(&m) && self.c.st.conferrable(m) > dust)
            .collect();
        if payers.is_empty() {
            return;
        }
        let target = self.pick(&payers);
        for _ in 0..=self.c.st.params.bond_forfeit_epochs {
            for _ in 0..200 {
                let tx = bonded_dud();
                let name = variant(&tx);
                let signers = vec![self.of(target)];
                let out = self.submit(tx, signers);
                tally.record(name, &out);
                if out == Err(Error(ET_BOND_EXHAUSTED)) {
                    break;
                }
            }
            let epoch = self.c.st.epoch;
            self.run(epoch.saturating_add(1));
        }
    }

    /// A ceremony the seed can carry: a seed member proposes, and every seed
    /// member assents in turn until it enacts — a re-denomination inside the
    /// band most of the time, so the rescale runs under everything the run has
    /// built up.
    pub(super) fn ceremony(&mut self, tally: &mut Tally) {
        let seeds = self.seed_members();
        let author = self.pick_or(&seeds, 0);
        let saved = self.sanity;
        self.sanity = 1.0;
        let kind = match self.weighted(&[55, 15, 10, 8, 7, 5]) {
            0 => {
                let (num, den) = self.in_band();
                ProposalKind::Redenominate { num, den }
            }
            1 => {
                let key = self.param_key();
                ProposalKind::ParamChange { key, value: self.param_value(key) }
            }
            2 => ProposalKind::Suspend { member: self.member() },
            3 => {
                let out = self.ids(|m| m.status == MemberStatus::Suspended);
                ProposalKind::Unsuspend { member: self.pick_or(&out, 0) }
            }
            4 => {
                let keyed = self.ids(|m| m.consensus_key.is_some());
                ProposalKind::ValidatorPower { member: self.pick_or(&keyed, 1), power: self.rng.below(4) }
            }
            _ => ProposalKind::SeedAmendment { amount: (1 + self.rng.below(50)) as f64 },
        };
        self.sanity = saved;
        let pid = self.c.st.next_proposal;
        let tx = Tx::Propose { author, kind };
        let signers = self.natural(&tx);
        tally.record(variant(&tx), &self.submit(tx, signers));
        for s in seeds {
            if self.c.st.proposals.get(&pid).is_none_or(|p| p.enacted) {
                break;
            }
            let tx = Tx::Assent { member: s, proposal: pid };
            let signers = self.natural(&tx);
            tally.record(variant(&tx), &self.submit(tx, signers));
        }
    }
}
