//! The days of a world: opening a tick, living each person's day, and closing the tick on the digest of what
//! happened.

use std::collections::BTreeMap;

use edet_state::types::ContractStatus;
use edet_swarm::driver::epochs;
use edet_swarm::rng::{mix, Rng};

use crate::acts::{Act, ActResult};
use crate::{hex, streams};

use super::people::describe_act;
use super::{Seen, World, CONTEXT_FULL};

impl World {
    // ------------------------------------------------------------ the day --

    /// Cross into the next epoch — the sweep runs, stakes decay, the audit
    /// looks — and move the weather and everybody's money.
    ///
    /// **A home's bill from the administration that fell due today**
    /// (`CashNews::town_bill_due`) is on its note as a purchase from the
    /// anchor where `schedule` gives the home its day, and paid in cash at
    /// once where it does not (`bill_at_once`).
    pub fn open_tick(&mut self, tick: u64, schedule: Vec<usize>) -> u64 {
        self.tick = tick;
        self.settled.clear();
        self.traded.clear();
        self.sales.clear();
        self.bills.clear();
        self.lost.clear();
        self.declined_today.clear();
        let epoch = self.genesis_epoch + tick;
        self.d.0.goto(epoch);
        self.note_violation(None, "the epoch sweep", "-", Vec::new());
        // A bill whose offer's window closed with the last day is paid in
        // cash today (`settle_unbooked`).
        self.settle_unbooked();
        let present: Vec<bool> = self.persons.iter().map(|p| p.joined_tick <= tick).collect();
        let news = self.economy.open_day(tick, &self.social, &self.cfg.social, &present);
        // A sale somebody with no account drew to a member goes on the
        // member's note, the one of the two who can record it
        // (`EconomyConfig::show_town_sales`); and a home's sale to the anchor
        // on the anchor's, whoever the home is
        // (`SocialConfig::anchor_records_purchases`).
        let mut carried: BTreeMap<usize, Vec<(usize, u64, Option<crate::world::economy::Terms>)>> = BTreeMap::new();
        let to_anchor = self.economy.anchor.filter(|_| self.cfg.social.anchor_records_purchases);
        if self.cfg.economy.show_town_sales || to_anchor.is_some() {
            for (i, n) in news.iter().enumerate() {
                if let Some((buyer, amount)) = n.sell_to {
                    let member = |j: usize| self.persons.get(j).is_some_and(|p| p.member.is_some());
                    let town_sale = self.cfg.economy.show_town_sales && !member(i) && member(buyer);
                    let anchor_s = to_anchor == Some(buyer) && i != buyer && member(buyer);
                    if town_sale || anchor_s {
                        carried.entry(buyer).or_default().push((i, amount, n.sell_terms));
                    }
                }
            }
        }
        let sellers: std::collections::BTreeSet<usize> = carried.values().flatten().map(|(i, _, _)| *i).collect();
        // **Each waiting order is paired with a member who can supply it**,
        // after the day's draws, and the cooperative's note carries the
        // purchase from them as its own trade to record, on the terms it
        // trades on (`World::pair_orders`). A member's own sale stays its own.
        let paired = self.pair_orders();
        if let Some(anchor) = self.economy.anchor {
            let credit = self.cfg.social.credit_ppm.map(|_| crate::world::economy::Terms::Credit);
            for &(member, amount) in &paired {
                carried.entry(anchor).or_default().push((member, amount, credit));
            }
        }
        let mut at_once: Vec<(usize, usize, u64)> = Vec::new();
        for (p, n) in self.persons.iter_mut().zip(news) {
            p.money.income += n.income;
            p.money.income_cut |= n.income_cut;
            p.money.bill += n.bill;
            p.money.bill_short += n.bill_short;
            p.money.arrears_paid += n.arrears_paid;
            p.money.town_arrears_paid += n.town_arrears_paid;
            p.money.bills_received += n.bills_received;
            p.money.owed_paid += n.owed_paid;
            p.money.owed_received += n.owed_received;
            p.money.cut_began |= n.cut_began;
            if let Some((anchor, amount)) = n.town_bill_due {
                match schedule.contains(&p.index) {
                    true => p.money.town_bill_due = Some((anchor, amount)),
                    false => at_once.push((p.index, anchor, amount)),
                }
            }
            // Money adds up over the days a person did not pick up their
            // wallet; a trade does not. A supplier who wanted paying two days
            // ago and a customer who wanted buying yesterday are gone: what a
            // person meets is the latest one drawn.
            if n.buy_from.is_some() {
                p.money.buy_from = n.buy_from;
                p.money.buy_terms = n.buy_terms;
                p.money.buy_or = n.buy_or;
                p.money.buy_kind = n.buy_kind;
            }
            if n.sell_to.is_some() {
                p.money.sell_to = n.sell_to;
                p.money.sell_terms = n.sell_terms;
                p.money.sell_carried = sellers.contains(&p.index);
            }
            if let Some(lines) = carried.remove(&p.index) {
                p.money.town_sales = lines;
            }
        }
        // **An employed home's work day is its employer's on every note**
        // (`Household::employed`): a trade an earlier day drew between it and
        // another home, still on a note today because nobody lived it then,
        // is dropped as today's draws are; a service it buys is kept.
        if self.economy.stocked() {
            let e = &self.economy;
            let at_work = |j: usize| !e.own_hours(j);
            for p in self.persons.iter_mut() {
                let (i, m) = (p.index, &mut p.money);
                if m.buy_or.is_none() && m.buy_from.is_some_and(|(j, _)| at_work(i) || at_work(j)) {
                    (m.buy_from, m.buy_terms) = (None, None);
                }
                if m.sell_to.is_some_and(|(j, _)| at_work(i) || at_work(j)) {
                    (m.sell_to, m.sell_terms, m.sell_carried) = (None, None, false);
                }
                m.town_sales.retain(|&(j, _, _)| !(at_work(i) || at_work(j)));
            }
        }
        // **A goods home whose goods ran low restocks** on the day it lives
        // (`world::restock`), after the day's draws and orders; a restock not
        // lived is none the next morning.
        let restocks = self.restocks(&schedule, &paired);
        for p in self.persons.iter_mut() {
            p.money.restocks.clear();
        }
        for (home, supplier, amount) in restocks {
            self.persons[home].money.restocks.push((supplier, amount));
        }
        for (person, anchor, amount) in at_once {
            self.bill_at_once(person, anchor, amount);
        }
        self.schedule = schedule;
        epoch
    }

    /// Apply a person's day: what its note showed is spent, and their acts
    /// land in the order they made them. A notified session spends only what
    /// its note showed (`own_day`): of what this spends, nothing.
    pub fn run_day(&mut self, tick: u64, person: usize, acts: &[Act], seen: Seen) -> Vec<ActResult> {
        let own_day = self.own_day(tick, person);
        let epoch = self.st().epoch;
        self.persons[person].wallet_since.get_or_insert(epoch);
        // What a day SPENDS is what its note showed them, and no more. Where
        // a tick's days are lived together, a neighbour's payment, offer or
        // post lands between the note and the apply: marking it seen here
        // would lose it for ever, since the note it never appeared in is the
        // only place it would have been read. A notified session's note shows
        // none of it.
        if own_day {
            let news = &mut self.persons[person].news;
            news.drain(..seen.news.min(news.len()));
            self.persons[person].seen_seq = seen.seq;
            self.persons[person].lived_own_day = true;
        }
        // The trades the note carried, for what happens to them when the day
        // ends: on the ledger if an offer or a signature of the day recorded
        // it, else in cash. The money is spent after the acts, which read the
        // day's trades to refuse a hand payment to their parties; the day is
        // spent after them too, so they read it as its own.
        let settle = own_day && self.cfg.economy.settle_unrecorded;
        let trades = self.session_trades(tick, person);
        // Which of the day's trades its acts recorded on edet, by the other
        // person and the side this person is on, and what those acts opened,
        // signed or booked (`Traded`).
        let mut recorded = super::trades::Recorded::new();
        let mut results: Vec<ActResult> = Vec::with_capacity(acts.len());
        for a in acts {
            // **A bill is recorded by one act**: the first of the day that
            // records it, and a purchase of its amount after that is a
            // purchase like any other.
            let named = match settle {
                true => self
                    .recorded_by(person, a)
                    .map(|(o, s, bill, amount)| ((o, s, bill && !recorded.contains_key(&(o, s, true))), amount)),
                false => None,
            };
            // **An act that records an order, or the cooperative's purchase
            // for one** (`World::order_recorded`): a signature that completes
            // the purchase delivers it as what it is of, so it is marked
            // before the act runs.
            let ordered = match named {
                Some(((other, sells, false), _)) => self.order_recorded(person, other, sells, &trades),
                _ => None,
            };
            if let (Some((of, Some(order))), Act::Sign { digest }) = (&ordered, a) {
                self.order_buys.insert(digest.clone(), (*of, order.clone()));
            }
            // **An act that records a restock** (`world::restock`): its offer
            // is marked, so that what it sells goes into the home's goods
            // when it completes, and a signature that completes it before the
            // act runs.
            let restocked = match named {
                Some(((other, false, false), _)) => trades.iter().any(|t| t.restock && t.seller == other),
                _ => false,
            };
            if let (true, Act::Sign { digest }) = (restocked, a) {
                self.restock_buys.insert(digest.clone(), person);
            }
            let r = self.run_act(tick, person, a);
            // An act that recorded the home's bill opens it on the offer it
            // opened or signed, or books it on the sale it completed
            // (`OpenBill`, `Sale::bill`).
            if let Some(((anchor, _, true), _)) = named {
                self.mark_bill(person, anchor, &r, tick);
            }
            if let Some((of, for_order)) = ordered {
                if let ActResult::Opened { digest } | ActResult::Signed { digest } = &r {
                    self.mark_order(person, digest, of, for_order, tick);
                }
            }
            if let (true, ActResult::Opened { digest } | ActResult::Signed { digest }) = (restocked, &r) {
                self.restock_buys.insert(digest.clone(), person);
            }
            if matches!(r, ActResult::Opened { .. } | ActResult::Signed { .. } | ActResult::Applied { .. }) {
                let digest = match (a, &r) {
                    (_, ActResult::Opened { digest } | ActResult::Signed { digest }) | (Act::Sign { digest }, _) => {
                        Some(digest.clone())
                    }
                    _ => None,
                };
                let contract = match &r {
                    ActResult::Applied { contract, .. } => *contract,
                    _ => None,
                };
                if let Some((trade, amount)) = named {
                    let (refs, booked, put) = recorded.entry(trade).or_default();
                    refs.extend(digest);
                    booked.extend(contract);
                    *put = put.saturating_add(amount);
                }
            }
            results.push(r);
        }
        self.spend_day(tick, person);
        if own_day {
            self.persons[person].money = Default::default();
        }
        if settle {
            self.settle_unrecorded(person, &trades, &recorded);
        }
        // An act that passed the check on a copy of the world can still be
        // refused by the world itself — another person reached a binding
        // ceiling first, and under `concurrency` they did it the same day.
        // The person is told, or their life carries a trade that never was.
        for (act, r) in acts.iter().zip(&results) {
            if matches!(r, ActResult::Refused { .. } | ActResult::Rejected { .. }) {
                let line = format!("What you did did not take: {} — {}", describe_act(act), r.describe());
                self.persons[person].news.push(line);
            }
        }
        results
    }

    /// **What brings a person with no account to pick up a wallet today.**
    /// An offer waiting for them is the scheduler's own rule and is not here.
    /// These two are the person's own day: bills that have got ahead of them,
    /// and a community they can see settling what it owes. Both are read off
    /// the world as the tick opened, and the draw is seeded, so a replay comes
    /// to the same people on the same days.
    pub fn wants_in(&self, person: usize, tick: u64) -> Option<&'static str> {
        let a = &self.cfg.adoption;
        if a.arrears_minor > 0 && self.economy.purses[person].unpaid_bills() >= a.arrears_minor {
            return Some("arrears");
        }
        if a.per_settled_ppm == 0 {
            return None;
        }
        // What the town has seen come good: the ledger keeps a closed contract
        // for its retention window, so this is recent by construction.
        let settled = self
            .st()
            .contracts
            .values()
            .filter(|c| matches!(c.status, ContractStatus::Settled | ContractStatus::Cured))
            .count() as u64;
        if settled == 0 {
            return None;
        }
        let chance = (a.per_settled_ppm * settled).min(a.max_ppm);
        let mut rng = Rng::seeded(mix(mix(mix(self.cfg.world_seed, streams::ADOPTION), tick), person as u64));
        (rng.below(1_000_000) < chance).then_some("saw it work")
    }

    /// **Whom the wallet has notified today**: everybody with a card whose
    /// signature a request that arrived THIS day is waiting for. A request
    /// opened by the person themself is not waiting for them.
    pub fn notified_today(&self) -> Vec<usize> {
        let st = self.st();
        let now = epochs(st.epoch);
        self.persons
            .iter()
            .filter(|p| p.card.is_some() && p.retired.is_none())
            .filter(|p| self.pool.for_party(st, p.party()).0.iter().any(|(_, e)| e.created_secs == now))
            .map(|p| p.index)
            .collect()
    }

    /// A day out of the budget. The schedule's days are lived before the
    /// notification round, so a day is notified where it is not its person's
    /// own day (`own_day`).
    fn spend_day(&mut self, tick: u64, person: usize) {
        self.turns_used += 1;
        match self.own_day(tick, person) {
            true => self.persons[person].last_own_day = Some(tick),
            false => self.notified_used += 1,
        }
        self.persons[person].last_day = Some(tick);
    }

    /// **Whether a session of `person` on `tick` is their own day**: they are
    /// on today's schedule and have had no session yet this tick, a lived day
    /// or a silent one. Every other session is notified. Read before the
    /// session is spent.
    ///
    /// **A notified session spends only what its note showed** (`notified_note`):
    /// the requests that arrived today, which it may answer. Nothing else of
    /// the person's day is its: not the day's trades and money (settled,
    /// spent and written for the index on an own day alone), not the news,
    /// the square and the mail since the person last looked, not a first
    /// day's introduction (`Person::lived_own_day`), and not the person's turn
    /// in the schedule, which counts own days (`Person::last_own_day`). All of
    /// it stays for the next own day, whose note carries it.
    pub fn own_day(&self, tick: u64, person: usize) -> bool {
        self.schedule.contains(&person) && self.persons[person].last_day != Some(tick)
    }

    /// **The trades a session of `person` carries**: its note's on their own
    /// day (`trades_of`), and none in a notified session, whose note shows
    /// none of them.
    pub fn session_trades(&self, tick: u64, person: usize) -> Vec<crate::world::Trade> {
        match self.own_day(tick, person) {
            true => self.trades_of(person),
            false => Vec::new(),
        }
    }

    /// What a person had been shown when their day was written: the square and
    /// the mail they had read up to, and how many lines of news their note
    /// carried. Their own day marks these spent and nothing that arrived after
    /// them; a notified session marks nothing (`own_day`).
    pub fn seen_of(&self, person: usize) -> Seen {
        Seen { seq: self.seq, news: self.persons[person].news.len() }
    }

    /// A session that did not happen. **A silent own day is a day its person
    /// did not live**: a bill from the administration its note carried is
    /// paid in cash at once (`bill_at_once`).
    pub fn silent_day(&mut self, tick: u64, person: usize, reason: &str) {
        if self.own_day(tick, person) {
            if let Some((anchor, amount)) = self.persons[person].money.town_bill_due.take() {
                self.bill_at_once(person, anchor, amount);
            }
        }
        self.spend_day(tick, person);
        if reason.starts_with(CONTEXT_FULL) {
            self.persons[person].retired = Some(reason.to_string());
        }
    }

    /// The offer an act that recorded `person`'s bill of tick `day` opened or
    /// signed is open on that bill until it books it or leaves the pool
    /// (`open_bills`), and the sale it completed books it (`Sale::bill`).
    fn mark_bill(&mut self, person: usize, anchor: usize, r: &ActResult, day: u64) {
        match r {
            ActResult::Opened { digest } | ActResult::Signed { digest } => {
                let Some((Some(amount), Some(window))) =
                    crate::unhex::<32>(digest).map(|d| (self.bill_amount(person), self.window_of(person, &d)))
                else {
                    return;
                };
                let open = super::OpenBill { person, anchor, amount, day, not_after_epoch: window };
                self.open_bills.insert(digest.clone(), open);
            }
            ActResult::Applied { tx_id, .. } => self.book_bill(tx_id, day),
            _ => {}
        }
    }

    /// The bill `person`'s note carries today, if it carries one.
    fn bill_amount(&self, person: usize) -> Option<u64> {
        self.persons[person].money.town_bill_due.map(|(_, amount)| amount)
    }

    /// The last epoch the ledger takes the pool's entry `digest` in, read off
    /// the entries `person` signed or is asked to.
    fn window_of(&self, person: usize, digest: &[u8; 32]) -> Option<u64> {
        let (awaiting, mine) = self.pool.for_party(self.st(), self.persons[person].party());
        awaiting
            .into_iter()
            .chain(mine)
            .find(|(d, _)| d == digest)
            .map(|(_, e)| e.not_after_epoch)
    }

    /// **An act the world does on its owner's behalf**, and the owner is told
    /// what it came to: a standing instruction's, or the cooperative's kept
    /// signature given (`World::kept_signs`), which live and on replay alike
    /// is still kept when it fires.
    pub(super) fn run_fired(&mut self, tick: u64, person: usize, act: &Act) -> ActResult {
        let kept = matches!(act, Act::Sign { digest } if self.kept_signs.contains(digest));
        let r = self.run_act(tick, person, act);
        let line = match kept {
            true => format!("Your kept signature was given, once you held what it is of: {}", r.describe()),
            false => format!("A standing instruction of yours acted: {} — {}", describe_act(act), r.describe()),
        };
        self.persons[person].news.push(line);
        r
    }

    /// **The day closes**: the cooperative's kept signatures not given are
    /// dropped (`kept_gone`), a trade its every offer was declined for is settled
    /// in cash (`settle_declined`), a bill whose offer left the pool unbooked
    /// is paid in cash (`settle_unbooked`), and the answer is the fold every
    /// transaction and its answer goes into, and the state root.
    pub fn close_tick(&mut self) -> (String, String) {
        self.kept_gone();
        self.work_gone();
        self.settle_declined();
        self.settle_unbooked();
        let digest = hex(&self.trace_digest());
        let root = edet_state::root::state_root(self.st())
            .map(|r| hex(&r))
            .unwrap_or_else(|e| format!("unrooted: {e:?}"));
        (digest, root)
    }

    fn trace_digest(&self) -> [u8; 32] {
        let mut out = [0u8; 32];
        for (i, b) in self.trace.iter().take(32).enumerate() {
            out[i] = *b;
        }
        out
    }

    pub(super) fn fold(&mut self, bytes: &[u8]) {
        let mut buf = std::mem::take(&mut self.trace);
        buf.extend_from_slice(bytes);
        self.trace = edet_state::root::value_digest(&buf).to_vec();
    }
}
