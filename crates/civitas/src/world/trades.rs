//! The trades a person's day carries: which are theirs, who is carrying them, and how the town settles the ones
//! nobody recorded, or whose every offer was declined; and the home's bill from the town's administration among
//! them, which is owed whatever cash cannot pay.

use std::collections::BTreeMap;

use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::{ContractStatus, Party};

use crate::acts::{Act, Ask, Side};
use crate::{fmt_minor, unhex};

use super::stock::Short;
use super::{Billed, Lost, Settled, Trade, Traded, Unbooked, World};

/// What a party of a trade is told when its offer on edet was declined and
/// the town settled it instead (`World::settle_declined`), before what the
/// cash came to, or that it was not bought.
pub const DECLINED_SO: &str = "The offer of today's trade on edet was declined, so ";

pub const DECLINED_AND: &str = "The offer of today's trade on edet was declined, and ";

/// The day's trades its acts recorded on edet, by the other person, whether
/// the day's person sells, and whether it is the home's bill from the
/// administration (`World::recorded_by`): the offers those acts opened or
/// signed, by digest, the contracts they booked, and the amount their offers
/// came to.
pub(super) type Recorded = BTreeMap<(usize, bool, bool), (Vec<String>, Vec<u64>, u64)>;

/// What a home is told of its bill from the town's administration when it is
/// paid in cash, after what the day's settling says first.
const FOR_THE_BILL: &str = "your bill from the town administration";

impl World {
    /// **The trades a person's note carries today**, buyer and seller each,
    /// the sales people with no account drew to them, and the home's bill
    /// from the town's administration where one fell due today
    /// (`EconomyConfig::bills_to_anchor_ppm`), a purchase from the
    /// administration (`Economy::administration`);
    /// never a sale of theirs that its buyer's note carries.
    pub fn trades_of(&self, person: usize) -> Vec<Trade> {
        let m = &self.persons[person].money;
        let mut out = Vec::new();
        if let Some((seller, amount)) = m.buy_from {
            out.push(Trade { other: seller, buyer: person, seller, amount, bill: false, or: m.buy_or, restock: false });
        }
        if let Some((buyer, amount)) = m.sell_to.filter(|_| !m.sell_carried) {
            out.push(Trade { other: buyer, buyer, seller: person, amount, bill: false, or: None, restock: false });
        }
        for &(seller, amount, _) in &m.town_sales {
            out.push(Trade { other: seller, buyer: person, seller, amount, bill: false, or: None, restock: false });
        }
        for &(seller, amount) in &m.restocks {
            out.push(Trade { other: seller, buyer: person, seller, amount, bill: false, or: None, restock: true });
        }
        if let Some((anchor, amount)) = m.town_bill_due {
            out.push(Trade {
                other: anchor,
                buyer: person,
                seller: anchor,
                amount,
                bill: true,
                or: None,
                restock: false,
            });
        }
        out
    }

    /// The member whose note carries this person's sale today, if one does.
    pub fn carried_buyer(&self, person: usize) -> Option<usize> {
        let m = &self.persons[person].money;
        m.sell_to.filter(|_| m.sell_carried).map(|(buyer, _)| buyer)
    }

    /// The people of the town an act names on the ledger besides its own
    /// person: everybody an offer needs a signature from, and everybody the
    /// offer being signed does. Read before the act runs, since a signature
    /// that completes an offer takes it out of the pool.
    pub(crate) fn named_by(&self, person: usize, act: &Act) -> Vec<usize> {
        let parties: Vec<Party> = match act {
            Act::Offer { required, .. } => required.clone(),
            Act::Sign { digest } => match unhex::<32>(digest) {
                Some(d) => {
                    let (awaiting, _) = self.pool.for_party(&self.d.0.st, self.persons[person].party());
                    awaiting
                        .into_iter()
                        .find(|(x, _)| *x == d)
                        .map(|(_, e)| e.required.clone())
                        .unwrap_or_default()
                }
                None => Vec::new(),
            },
            _ => Vec::new(),
        };
        let mut named: Vec<usize> = parties.iter().filter_map(|p| self.person_of_party(p)).collect();
        if let Act::Offer { ask, .. } = act {
            named.extend(ask.person());
        }
        named.retain(|i| *i != person);
        named
    }

    /// **The trade of the day an act records on edet, if it records one**:
    /// the other person, whether `person` is its seller, whether it is the
    /// home's bill from the administration, and the amount the act puts on
    /// edet. An offer or a signature records a sale between the two, the
    /// person on its side of it — an offer to sell records the person's sale
    /// to them and never its purchase from them, and a repayment in kind is a
    /// sale to its creditor of what it repays, the rest of the day's sale to
    /// them paid as any part left off edet is — and nothing else an act does
    /// records a trade. **A purchase from the
    /// administration of exactly the bill the note carries records that
    /// bill**, and any other purchase from it the day's drawn trade with it.
    /// Read before the act runs, since a signature that completes an offer
    /// takes it out of the pool.
    pub(crate) fn recorded_by(&self, person: usize, act: &Act) -> Option<(usize, bool, bool, u64)> {
        let st = self.st();
        let side = |s: &Side| match s {
            Side::Member(id) => self.person_of_member(*id),
            Side::Person(i) => Some(*i),
            Side::Newcomer { .. } => None,
        };
        let (seller, buyer, amount) = match act {
            Act::Offer { ask, .. } => match ask {
                Ask::Sell { seller, buyer, amount_minor, .. } => (side(seller), side(buyer), *amount_minor),
                Ask::Lend { creditor, debtor, amount_minor, .. } => (side(creditor), side(debtor), *amount_minor),
                Ask::Repay { contract, amount_minor } => (
                    Some(person),
                    st.contracts.get(contract).and_then(|c| self.person_of_member(c.creditor)),
                    *amount_minor,
                ),
                _ => return None,
            },
            Act::Sign { digest } => {
                let d = unhex::<32>(digest)?;
                let (awaiting, _) = self.pool.for_party(st, self.persons[person].party());
                let (_, entry) = awaiting.into_iter().find(|(x, _)| *x == d)?;
                let Tx::Sale { seller, buyer, amount, .. } = &entry.tx else { return None };
                (self.person_of_party(seller), self.person_of_party(buyer), State::to_minor(*amount))
            }
            _ => return None,
        };
        match (seller, buyer) {
            (Some(s), Some(b)) if s == person && b != person => Some((b, true, false, amount)),
            (Some(s), Some(b)) if b == person && s != person => {
                let bill = self.persons[person]
                    .money
                    .town_bill_due
                    .is_some_and(|(a, due)| a == s && amount == due);
                Some((s, false, bill, amount))
            }
            _ => None,
        }
    }

    /// **What a day's trades come to when nobody recorded them on edet**
    /// (`EconomyConfig::settle_unrecorded`): the buyer pays the seller in
    /// cash, and a buyer without the cash does not buy. Both are told; a
    /// trade that did not go through is told only to the person whose day it
    /// was, since the other never heard of it.
    ///
    /// **The person's sales are settled before its purchases**, so what it is
    /// paid in cash for what it sold is in hand for what it buys: settled the
    /// other way, a buyer whose own customer would have paid it read as short
    /// of cash for a purchase its day could pay. **A home's bill from the
    /// administration is settled between the two** (`settle_bill`), as the
    /// part of a bill that leaves the town falls due before any trade, and
    /// what cash cannot pay of it is owed.
    ///
    /// **What the day's offers left off edet of a recorded trade is paid in
    /// cash** at that point, as a trade nobody recorded is: an offer of 30
    /// on a purchase of 387 puts 30 on edet and the other 357 in cash, to
    /// the same seller (`Traded::off_edet`). Counted as recorded whatever its
    /// amount, the rest was neither booked nor paid.
    ///
    /// **What the anchor leaves off edet of a purchase it records is not
    /// bought** (`anchor_records`): no cash of its moves, its cash being for
    /// its bills. Bought in cash where it had the cash, probe 14's
    /// cooperative paid 747.74 on day 15 for three jobs it meant to refuse,
    /// out of the 983.26 its bill was due from.
    ///
    /// Every trade of the day is written as it stands (`Traded`), a recorded
    /// one with whether the buyer's cash at that point of the settling would
    /// have paid it; nothing it writes moves anything. A recorded trade whose
    /// every offer is declined before the day closes is settled then
    /// (`settle_declined`).
    pub(super) fn settle_unrecorded(&mut self, person: usize, trades: &[Trade], recorded: &Recorded) {
        let sales = trades.iter().filter(|t| t.seller == person);
        let bills = trades.iter().filter(|t| t.bill);
        let purchases = trades.iter().filter(|t| t.seller != person && !t.bill);
        for t in sales.chain(bills).chain(purchases) {
            let on_edet = recorded.get(&(t.other, t.seller == person, t.bill));
            if t.bill {
                self.settle_bill(person, t, on_edet);
                continue;
            }
            if let Some((refs, contracts, put)) = on_edet {
                let cash_short = self.economy.purses.get(t.buyer).is_none_or(|p| p.cash < t.amount);
                let (buyer_held, price_ppm) = (self.held_when_short(t.buyer, t.amount), self.price_of(t.seller));
                let off_edet = t.amount.saturating_sub(*put);
                if off_edet > 0 {
                    let rest = Trade { amount: off_edet, or: None, ..*t };
                    let (paid, owed) = self.left_off_edet(person, &rest);
                    self.settled.push(Settled {
                        person,
                        buyer: t.buyer,
                        seller: t.seller,
                        amount: off_edet,
                        paid,
                        declined: false,
                        owed,
                    });
                }
                self.traded.push(Traded {
                    person,
                    buyer: t.buyer,
                    seller: t.seller,
                    amount: t.amount,
                    recorded: true,
                    declined: false,
                    cash_short,
                    or: t.or,
                    refs: refs.clone(),
                    contracts: contracts.clone(),
                    off_edet,
                    buyer_held,
                    price_ppm,
                    restock: t.restock,
                });
                continue;
            }
            // A service nobody recorded is bought from its supplier in cash.
            let t = &Trade { seller: t.or.unwrap_or(t.seller), other: t.or.unwrap_or(t.other), ..*t };
            let cash_short = self.economy.purses.get(t.buyer).is_none_or(|p| p.cash < t.amount);
            let (buyer_held, price_ppm) = (self.held_when_short(t.buyer, t.amount), self.price_of(t.seller));
            let (paid, owed) = self.left_off_edet(person, t);
            self.traded.push(Traded {
                person,
                buyer: t.buyer,
                seller: t.seller,
                amount: t.amount,
                recorded: false,
                declined: false,
                cash_short,
                or: t.or,
                refs: Vec::new(),
                contracts: Vec::new(),
                off_edet: 0,
                buyer_held,
                price_ppm,
                restock: t.restock,
            });
            self.settled.push(Settled {
                person,
                buyer: t.buyer,
                seller: t.seller,
                amount: t.amount,
                paid,
                declined: false,
                owed,
            });
        }
    }

    /// **A home's bill from the administration, at the end of its day**: on
    /// edet where an act of the day recorded it, and nothing moves; else paid
    /// in cash to the administration as far as the home's cash goes, the rest
    /// owed to it (`Economy::pay_bill`). Written as it stands (`Billed`).
    fn settle_bill(&mut self, person: usize, t: &Trade, recorded: Option<&(Vec<String>, Vec<u64>, u64)>) {
        let cash_short = self.economy.purses.get(person).is_none_or(|p| p.cash < t.amount);
        let (refs, contracts, _) = recorded.cloned().unwrap_or_default();
        let (cash, arrears) = match recorded {
            Some(_) => (0, 0),
            None => self.bill_in_cash(person, t.seller, t.amount, ("", "")),
        };
        self.bills.push(Billed {
            person,
            anchor: t.seller,
            amount: t.amount,
            day: self.tick,
            unbooked: None,
            on_note: true,
            recorded: recorded.is_some(),
            declined: false,
            cash_short,
            cash,
            arrears,
            refs,
            contracts,
        });
    }

    /// **A home's bill from the administration on a day its person does not
    /// live**, paid in cash at once as far as its cash goes and the rest owed
    /// (`Economy::pay_bill`), and said on the home's next note
    /// (`CashNews::town_bill`). Written as it stands (`Billed`).
    pub(super) fn bill_at_once(&mut self, person: usize, anchor: usize, amount: u64) {
        let (paid, owed) = self.economy.pay_bill(person, anchor, amount);
        let m = &mut self.persons[person].money;
        m.town_bill += amount;
        m.town_bill_short += owed;
        self.persons[anchor].money.bills_received += paid;
        self.bills.push(Billed {
            person,
            anchor,
            amount,
            day: self.tick,
            unbooked: None,
            on_note: false,
            recorded: false,
            declined: false,
            cash_short: owed > 0,
            cash: paid,
            arrears: owed,
            refs: Vec::new(),
            contracts: Vec::new(),
        });
    }

    /// The home pays its bill to the administration in cash, as far as its
    /// cash goes, and owes it the rest: the home told which, after what
    /// `why` says happened to it on edet first (a clause ending in "so " for
    /// a payment, in "and " for none), and the administration's next note
    /// counting what it was paid.
    fn bill_in_cash(&mut self, person: usize, anchor: usize, amount: u64, why: (&str, &str)) -> (u64, u64) {
        let (paid, owed) = self.economy.pay_bill(person, anchor, amount);
        self.persons[anchor].money.bills_received += paid;
        let name = self.name_of(anchor);
        let (so, and) = why;
        let you = if so.is_empty() { "You" } else { "you" };
        let line = match (paid, owed) {
            (_, 0) => format!("{so}{you} paid {name} {} in cash for {FOR_THE_BILL}", fmt_minor(amount)),
            (0, _) => format!(
                "{and}{you} had no cash for {FOR_THE_BILL} of {}, so you owe it to {name} as an unpaid bill",
                fmt_minor(amount)
            ),
            _ => format!(
                "{so}{you} paid {name} {} in cash of {FOR_THE_BILL} of {}, and owe them the other {} as an unpaid bill",
                fmt_minor(paid),
                fmt_minor(amount),
                fmt_minor(owed)
            ),
        };
        self.persons[person].news.push(line);
        (paid, owed)
    }

    /// Mark the sale `tx_id` as booking the home's bill of tick `day`
    /// (`Sale::bill`).
    pub(super) fn book_bill(&mut self, tx_id: &str, day: u64) {
        if let Some(s) = self.sales.iter_mut().find(|s| s.tx_id == tx_id) {
            s.bill = Some(day);
        }
    }

    /// **A trade whose offer was declined is settled in cash when the day
    /// closes**, like one never recorded, if the buyer has the cash: a
    /// recorded trade of this tick that booked nothing, and whose every offer
    /// was declined or withdrawn before the close (`declined_today`). An offer
    /// still waiting, or signed, leaves its trade on the ledger's side. Each
    /// trade is settled once. A home's bill from the administration recorded
    /// so is paid in cash the same way, what cash cannot pay owed.
    ///
    /// **A purchase the anchor records is not bought once declined**
    /// (`anchor_records`): no cash of its moves and nothing is owed. Its cash
    /// is for its bills; paid or owed, a decline turned its offer on edet into
    /// a purchase in cash: probe 13's cooperative, holding 44.59, owed 617.67
    /// by day 6 to three newcomers who declined its offers for their work.
    pub(super) fn settle_declined(&mut self) {
        for i in 0..self.traded.len() {
            let t = &self.traded[i];
            let lapsed = t.recorded
                && !t.declined
                && t.contracts.is_empty()
                && !t.refs.is_empty()
                && t.refs.iter().all(|r| self.declined_today.contains(r));
            if !lapsed {
                continue;
            }
            // A service whose every offer on edet was declined is bought
            // from its supplier in cash.
            let seller = t.or.unwrap_or(t.seller);
            // What the offers left off edet was paid in cash already.
            let amount = t.amount - t.off_edet;
            let restock = t.restock;
            let (person, trade) =
                (t.person, Trade { other: 0, buyer: t.buyer, seller, amount, bill: false, or: None, restock });
            // What cash cannot pay of it is owed, a service's excepted
            // (`EconomyConfig::owe_unpaid_trades`): that one is bought from
            // its supplier instead, a purchase nobody made yet.
            let owe = self.cfg.economy.owe_unpaid_trades && t.or.is_none();
            let short = self.economy.purses.get(trade.buyer).is_none_or(|p| p.cash < trade.amount);
            let held = self.held_when_short(trade.buyer, trade.amount);
            let (paid, owed) = match t.or.is_none() && self.anchor_records(t.buyer) {
                true => {
                    self.declined_unbought(&trade);
                    (false, 0)
                }
                false => self.settle_in_cash(person, &trade, true, owe),
            };
            let t = &mut self.traded[i];
            t.declined = true;
            t.cash_short = short;
            t.buyer_held = held;
            t.seller = seller;
            self.settled.push(Settled {
                person,
                buyer: trade.buyer,
                seller: trade.seller,
                amount: trade.amount,
                paid,
                declined: true,
                owed,
            });
        }
        for i in 0..self.bills.len() {
            let b = &self.bills[i];
            let lapsed = b.recorded
                && !b.declined
                && b.contracts.is_empty()
                && !b.refs.is_empty()
                && b.refs.iter().all(|r| self.declined_today.contains(r));
            if !lapsed {
                continue;
            }
            let (person, anchor, amount) = (b.person, b.anchor, b.amount);
            for r in b.refs.clone() {
                self.open_bills.remove(&r);
            }
            let (paid, owed) = self.bill_in_cash(person, anchor, amount, (DECLINED_SO, DECLINED_AND));
            let b = &mut self.bills[i];
            b.declined = true;
            b.cash = paid;
            b.arrears = owed;
            b.cash_short = owed > 0;
        }
    }

    /// **A bill whose offer leaves the pool unbooked is paid in cash then**,
    /// as one never recorded is (`Economy::pay_bill`), and written on this
    /// day (`Billed::unbooked`): an offer open on a bill (`open_bills`) whose
    /// window has closed (`Unbooked::Lapsed`), the ledger refusing it past
    /// its last epoch, or that is no longer in the pool with the home's
    /// signature on it — declined, or completed into a sale the ledger
    /// refused — when no sale booked it (`Unbooked::Closed`). A sale that
    /// books it takes it out of `open_bills` first (`World::complete`), and so
    /// does a decline the day's close pays (`settle_declined`): each bill is
    /// paid once. Read at every opening and every close.
    pub(super) fn settle_unbooked(&mut self) {
        let epoch = self.st().epoch;
        let left: Vec<(String, Unbooked)> = self
            .open_bills
            .iter()
            .filter_map(|(digest, open)| {
                let held =
                    unhex::<32>(digest).is_some_and(|d| self.pool.holds_signature(&d, &self.persons[open.person].key));
                match (held, open.not_after_epoch < epoch) {
                    (true, false) => None,
                    (true, true) => Some((digest.clone(), Unbooked::Lapsed)),
                    (false, _) => Some((digest.clone(), Unbooked::Closed)),
                }
            })
            .collect();
        for (digest, how) in left {
            let Some(open) = self.open_bills.remove(&digest) else { continue };
            let on = self.genesis_epoch + open.day;
            let why = match how {
                Unbooked::Lapsed => {
                    format!("The offer on edet of your bill of day {on} was not signed before its window closed")
                }
                Unbooked::Closed => format!("The offer on edet of your bill of day {on} was declined or refused"),
            };
            let (so, and) = (format!("{why}, so "), format!("{why}, and "));
            let (cash, arrears) = self.bill_in_cash(open.person, open.anchor, open.amount, (&so, &and));
            self.bills.push(Billed {
                person: open.person,
                anchor: open.anchor,
                amount: open.amount,
                day: open.day,
                unbooked: Some(how),
                on_note: true,
                recorded: true,
                declined: false,
                cash_short: arrears > 0,
                cash,
                arrears,
                refs: vec![digest],
                contracts: Vec::new(),
            });
        }
    }

    /// **Whether this buyer is the anchor that records its purchases**
    /// (`SocialConfig::anchor_records_purchases`): a home's sale to it is on
    /// its note to record, and left off edet or declined it is not bought
    /// (`settle_unrecorded`, `settle_declined`).
    pub(crate) fn anchor_records(&self, buyer: usize) -> bool {
        self.cfg.social.anchor_records_purchases && self.economy.anchor == Some(buyer)
    }

    /// What a trade's day left off edet: paid in cash as far as the buyer has
    /// it, or, a purchase the anchor records, not bought, nothing moving and
    /// both parties told (`settle_unrecorded`). Whether it was paid, and what
    /// is owed.
    fn left_off_edet(&mut self, person: usize, t: &Trade) -> (bool, u64) {
        if t.or.is_some() || !self.anchor_records(t.buyer) {
            return self.settle_in_cash(person, t, false, false);
        }
        let amount = fmt_minor(t.amount);
        let (buyer, seller) = (self.name_of(t.buyer), self.name_of(t.seller));
        self.persons[t.buyer]
            .news
            .push(format!("You did not record on edet {amount} of what {seller} supplied, so you did not buy it"));
        self.persons[t.seller]
            .news
            .push(format!("{buyer} did not record on edet {amount} of what you sold them, so they did not buy it"));
        (false, 0)
    }

    /// A purchase the anchor records whose every offer was declined: nothing
    /// moves, and both parties are told it was not bought.
    fn declined_unbought(&mut self, t: &Trade) {
        let amount = fmt_minor(t.amount);
        let (buyer, seller) = (self.name_of(t.buyer), self.name_of(t.seller));
        self.persons[t.buyer]
            .news
            .push(format!("{DECLINED_SO}you did not buy the {amount} of what {seller} supplied"));
        self.persons[t.seller]
            .news
            .push(format!("{DECLINED_SO}{buyer} did not buy the {amount} of what you sold them"));
    }

    /// The buyer pays the seller in cash, if it has it: both told, or the
    /// person whose day it was told it did not go through; where `declined`,
    /// each line says the offer of it was declined first. **Where `owe`, a
    /// buyer short of the cash pays what it has and owes the rest**
    /// (`EconomyConfig::owe_unpaid_trades`, `Economy::pay_owing`), both told.
    /// Whether it was paid whole, and what is owed.
    ///
    /// **It is paid for as far as the seller can supply it**
    /// (`EconomyConfig::stock`, `supplied`), and what was paid for is
    /// delivered (`Economy::deliver`): a restock as goods for the buyer's.
    fn settle_in_cash(&mut self, person: usize, t: &Trade, declined: bool, owe: bool) -> (bool, u64) {
        let t = &self.supplied(person, t);
        if t.amount == 0 {
            return (false, 0);
        }
        let amount = fmt_minor(t.amount);
        let (buyer, seller) = (self.name_of(t.buyer), self.name_of(t.seller));
        let (so, and, you) = match declined {
            true => (DECLINED_SO, DECLINED_AND, "you"),
            false => ("", "", "You"),
        };
        let short = self.economy.purses.get(t.buyer).is_none_or(|p| p.cash < t.amount);
        if owe && short {
            let (cash, owed) = self.economy.pay_owing(t.buyer, t.seller, t.amount);
            self.economy.deliver(t.seller, t.buyer, t.amount, t.of());
            self.social.deal_in_cash(t.buyer, t.seller);
            let (to_buyer, to_seller) = match cash {
                0 => (
                    format!(
                        "{and}{you} had no cash for the {amount} of what you bought from {seller}, so you owe it to \
                         them, paid out of your income after your bills"
                    ),
                    format!("{and}{buyer} had no cash for the {amount} of what you sold them, and owes it to you"),
                ),
                c => (
                    format!(
                        "{so}{you} paid {seller} {} in cash of the {amount} of what you bought from them, and owe \
                         them the other {}, paid out of your income after your bills",
                        fmt_minor(c),
                        fmt_minor(owed)
                    ),
                    format!(
                        "{so}{buyer} paid you {} in cash of the {amount} of what you sold them, and owes you the \
                         other {}",
                        fmt_minor(c),
                        fmt_minor(owed)
                    ),
                ),
            };
            self.persons[t.buyer].news.push(to_buyer);
            self.persons[t.seller].news.push(to_seller);
            return (false, owed);
        }
        let paid = self.economy.pay(t.buyer, t.seller, t.amount).is_ok();
        if paid {
            self.economy.deliver(t.seller, t.buyer, t.amount, t.of());
            self.social.deal_in_cash(t.buyer, t.seller);
            self.persons[t.buyer]
                .news
                .push(format!("{so}{you} paid {seller} {amount} in cash for what you bought from them"));
            self.persons[t.seller]
                .news
                .push(format!("{so}{buyer} paid you {amount} in cash for what you sold them"));
        } else if self.deliver_unpaid {
            self.economy.deliver(t.seller, t.buyer, t.amount, t.of());
        } else if t.buyer == person {
            self.persons[person]
                .news
                .push(format!("{and}{you} did not have {amount} in cash, so you did not buy from {seller}"));
        } else {
            self.persons[person]
                .news
                .push(format!("{and}{buyer} did not have {amount} in cash, so your sale to them did not go through"));
        }
        (paid, 0)
    }

    /// **A trade settled in cash, for what its seller can supply of it**
    /// (`EconomyConfig::stock`, `Economy::supply`): the rest is a sale lost,
    /// written (`Lost`) and told to the seller, and to the buyer where the
    /// day is its own, as a shopper learns that a shop could not serve it.
    fn supplied(&mut self, person: usize, t: &Trade) -> Trade {
        let s = self.economy.supply(t.seller, t.amount, None);
        let Some(short) = s.short else { return *t };
        self.lost
            .push(Lost { person, buyer: t.buyer, seller: t.seller, asked: t.amount, supplied: s.amount, short });
        let line = self.lost_line(t.seller, t.buyer, t.amount, s.amount, short);
        self.persons[t.seller].news.push(line);
        if person == t.buyer {
            let seller = self.name_of(t.seller);
            let line = match s.amount {
                0 => format!("{seller} could supply none of the {} you needed", fmt_minor(t.amount)),
                a => format!("{seller} could supply {} of the {} you needed", fmt_minor(a), fmt_minor(t.amount)),
            };
            self.persons[t.buyer].news.push(line);
        }
        Trade { amount: s.amount, ..*t }
    }

    /// What a seller is told of a sale it could not supply whole: what it
    /// had, what was wanted, and the sale lost.
    pub(crate) fn lost_line(&self, seller: usize, buyer: usize, asked: u64, supplied: u64, short: Short) -> String {
        let (asked_s, lost) = (fmt_minor(asked), fmt_minor(asked - supplied));
        let who = self.name_of(buyer);
        let wanted = format!("the {asked_s} {who} wanted");
        match (short, supplied) {
            (Short::Hours, _) if !self.economy.own_hours(seller) => {
                format!("Your hours today are your employer's: {wanted} is a sale lost")
            }
            (Short::Goods, 0) => format!("You had no goods for {wanted}: it is a sale lost"),
            (Short::Goods, a) => format!("You had goods for {} of {wanted}: {lost} is a sale lost", fmt_minor(a)),
            (Short::Hours, 0) => format!("Your day had no work left for {wanted}: it is a sale lost"),
            (Short::Hours, a) => {
                format!("Your day had {} of work left of {wanted}: {lost} is a sale lost", fmt_minor(a))
            }
            (Short::Held, 0) => format!("You held none of {wanted}: it is a sale lost"),
            (Short::Held, a) => format!("You held {} of {wanted}: {lost} is a sale lost", fmt_minor(a)),
        }
    }

    /// **What `buyer` held when its cash fell short of `amount`**
    /// (`Traded::buyer_held`), where the town has goods and hours.
    fn held_when_short(&self, buyer: usize, amount: u64) -> Option<super::Held> {
        if !self.economy.stocked() {
            return None;
        }
        let p = self.economy.purses.get(buyer).filter(|p| p.cash < amount)?;
        let st = self.st();
        let ious = self.persons[buyer].member.map_or(0, |me| {
            st.contracts
                .values()
                .filter(|c| c.creditor == me && matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
                .map(|c| c.uncovered)
                .sum()
        });
        Some(super::Held {
            short: amount - p.cash,
            goods_cost: p.goods.map_or(0, |g| g.cost),
            ious,
            next_income: self.economy.next_income(buyer),
            days_to_income: p.days_to_income(self.tick),
        })
    }

    /// A goods home's price today, where the town prices goods
    /// (`Traded::price_ppm`).
    fn price_of(&self, seller: usize) -> Option<u64> {
        let p = &self.economy.purses[seller];
        p.goods
            .filter(|_| self.cfg.economy.stock.is_some_and(|s| s.priced) && Some(seller) != self.economy.anchor)?;
        Some(p.price_ppm)
    }
}
