//! **The cooperative works to order** (`EconomyConfig::stock`): a home's request for a service waits on the
//! cooperative until a member can supply it, and the cooperative sells only what it holds.
//!
//! A home that records its service on edet opens a request to the cooperative, and the request is an order
//! (`Order`). The cooperative's signature on it is refused unless it holds the supply for it (`World::sign`): what
//! it bought for that order, goods for a kind that is goods and members' work bought that day for any other. A
//! request left unanswered waits; only its decline, or its window closing, ends it. Each morning every waiting
//! order nothing held covers is paired with one member of a trade that supplies its kind (`ServiceKind::trades`)
//! who can supply it (`World::pair_orders`), and the cooperative's note carries the purchase from that member as
//! its own trade to record (`SocialConfig::anchor_records_purchases`), of the order's amount without the
//! cooperative's margin (`Stock::anchor_margin_ppm`, `Economy::anchor_cost`). Booked, the member's work or goods are the
//! cooperative's, held for that order (`Economy::orders_held`), and it signs its customer's request in a session
//! of its own after everybody else's (`run`). A service through the cooperative takes a day: asked one day,
//! served the next at the earliest.
//!
//! **What the cooperative bought for an order is sold to that order alone** (`Economy::supply_order`). Probe 39's
//! cooperative held its work as one day's pool, any work order's signature taken out of it, oldest first after the
//! standing instructions: 119.23 of a print shop's hours bought for one member's subscription served two childcare
//! orders and another subscription, and the order they were bought for was declined the next day; by day 10, 6 of
//! the 14 orders it served had been served out of a purchase made for another.
//!
//! **The cooperative is asked about an order when it can act on it.** A request arriving holds no session of
//! its own (`World::closing_due`): the cooperative reads it the next morning, beside the member paired with it.
//! Its notes list by reference only the orders it can act on that day, each saying what stands between it and
//! the sale, and count the others, which wait for a member (`prompt::day_note`); once what it holds for an order
//! covers it, the member paired with it having signed, its note says so. Probe 35's cooperative was asked
//! the evening each request arrived, held nothing, read nothing of the next morning, and declined 128 of 129
//! orders, while messaging members for the supplier the pairing would have named; probe 36's, shown every order
//! with a line saying the next morning's note names a member, declined four of six as orders it could not serve
//! that day.
//!
//! **An order leaving the pool takes its purchases with it** (`World::withdraw_buys`): served, declined by the
//! cooperative or its customer, or its window closed, a purchase the cooperative recorded for it and its member has
//! not signed yet leaves the pool too, so the member cannot sell it work or goods held for an order nobody waits on.
//! Probe 40's cooperative recorded every purchase on its note before it read the orders, then declined an order it
//! had just bought for, five times in 71 days; each member signed in the round after, and 309.53 of work was bought
//! and gone at night. On day 15 a customer withdrew an order of 498.29 of hired work the cooperative had recorded
//! the purchase for, and the member signed it after. Its purchase of 293.51 of furniture from one member on day 67
//! still waited after the next morning paired the order with another member, whose sale served it on day 68; the
//! first member signed on day 76, and the cooperative owed for goods no order was waiting on.
//!
//! **Its signature on an order it cannot supply yet waits for the supply** (`ActResult::Kept`,
//! `World::kept_signs`): it is given when the standing instructions next act and what the cooperative holds for
//! the order covers it, after the day's sessions or after the notification round, and dropped at the close if it
//! never does, the order waiting for the next morning. Probe 37's cooperative signed an order in the session it
//! recorded the purchase for it, before the member could sign, was refused, and declined it; it declined the only
//! other order it lost the same way, read in its wallet's list.

use serde::Serialize;

use crate::fmt_minor;

use super::stock::Of;
use super::World;

/// **A home's request for a service, waiting on the cooperative**
/// (`World::orders`): who asked, for how much (what its customer pays, the
/// cooperative's margin in it: `Economy::anchor_cost`), which kind of service
/// it is and whether that kind is goods, the tick it was asked on, the last
/// epoch the ledger takes the request in, and the member it is paired with
/// today, if any.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Order {
    pub person: usize,
    pub amount: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<usize>,
    pub of: Of,
    pub day: u64,
    pub not_after_epoch: u64,
    pub member: Option<usize>,
}

/// **What a completed offer is to an order** (`World::order_leg`), by the
/// order's digest.
pub(super) enum Leg {
    /// The cooperative's purchase from the member paired with the order, of
    /// what the order is.
    Bought { order: String, of: Of },
    /// The order's own sale to its customer.
    Sold { order: String },
}

impl World {
    /// **What the sale an offer opens is of, where the world knows it**: a
    /// customer's request that is an order, and the cooperative's purchase
    /// from the member paired with one (`ServiceKind::goods`); and a home's
    /// restock, goods (`world::restock`).
    pub(crate) fn of_offer(&self, digest: &[u8; 32]) -> Option<Of> {
        let d = crate::hex(digest);
        self.orders
            .get(&d)
            .map(|o| o.of)
            .or_else(|| self.order_buys.get(&d).map(|&(of, _)| of))
            .or_else(|| self.restock_buys.contains_key(&d).then_some(Of::Goods))
    }

    /// **What an offer completing is to an order**: the cooperative's
    /// purchase for one, which what it sells is held for
    /// (`Economy::hold_for`), or the order's own sale, which takes what was
    /// held for it (`Economy::release_for`).
    pub(super) fn order_leg(&self, digest: &[u8; 32]) -> Option<Leg> {
        let d = crate::hex(digest);
        if let Some((of, order)) = self.order_buys.get(&d) {
            return Some(Leg::Bought { order: order.clone(), of: *of });
        }
        self.orders.contains_key(&d).then_some(Leg::Sold { order: d })
    }

    /// **The cooperative's purchases recorded for an order**
    /// (`World::order_buys`), by digest: what the order leaving the pool
    /// withdraws, as far as their members have not signed them
    /// (`World::withdraw_buys`).
    pub(super) fn buys_for(&self, order: &str) -> Vec<String> {
        self.order_buys
            .iter()
            .filter(|(_, (_, o))| o == order)
            .map(|(bought, _)| bought.clone())
            .collect()
    }

    /// **Whether an act of `person`'s own day records an order, or the
    /// cooperative's purchase for one**, and what it is of: a request for
    /// the day's service from the cooperative, which `(other, sells)` names
    /// as a purchase from it (`for_order` none); or, the cooperative's, a
    /// purchase from a member paired with an order today, and that order's
    /// digest.
    pub(super) fn order_recorded(
        &self,
        person: usize,
        other: usize,
        sells: bool,
        trades: &[super::Trade],
    ) -> Option<(Of, Option<String>)> {
        let anchor = self.economy.anchor.filter(|_| self.economy.stocked())?;
        if sells {
            return None;
        }
        if person == anchor {
            return self
                .orders
                .iter()
                .find(|(_, o)| o.member == Some(other))
                .map(|(d, o)| (o.of, Some(d.clone())));
        }
        trades
            .iter()
            .find(|t| t.other == other && t.seller == anchor && t.or.is_some())?;
        Some((self.service_of(self.persons[person].money.buy_kind), None))
    }

    /// What a service of kind `kind` is (`ServiceKind::goods`): work where the
    /// town names no kinds.
    fn service_of(&self, kind: Option<usize>) -> Of {
        match kind.and_then(|k| self.cfg.social.service_kinds.get(k)).is_some_and(|k| k.goods) {
            true => Of::Goods,
            false => Of::Work,
        }
    }

    /// **An act recorded an order or the cooperative's purchase for one**, on
    /// the offer `digest` (`order_recorded`): a request becomes an order of
    /// the amount the person's note carried for it, and a purchase is marked
    /// with what it is of and the order it is for (`for_order`), for the
    /// delivery when it completes. **A purchase recorded for an order that
    /// has already left the pool leaves with it** (`World::withdraw_buys`):
    /// the order stays paired until the next morning finds it gone, and the
    /// cooperative's note, read before it left, still names the member.
    pub(super) fn mark_order(&mut self, person: usize, digest: &str, of: Of, for_order: Option<String>, tick: u64) {
        if let Some(order) = for_order {
            self.order_buys.insert(digest.to_string(), (of, order.clone()));
            if !self.order_waits(&order) {
                self.withdraw_buys(&order);
            }
            return;
        }
        let Some(d) = crate::unhex::<32>(digest) else { return };
        let (awaiting, mine) = self.pool.for_party(self.st(), self.persons[person].party());
        let Some((_, entry)) = mine.into_iter().chain(awaiting).find(|(x, _)| *x == d) else { return };
        let Some(amount) = super::people::tx_amount_minor(self.st(), &entry.tx) else { return };
        let order = Order {
            person,
            amount,
            kind: self.persons[person].money.buy_kind,
            of,
            day: tick,
            not_after_epoch: entry.not_after_epoch,
            member: None,
        };
        self.orders.insert(digest.to_string(), order);
    }

    /// **Each morning, every waiting order is paired with one member who can
    /// supply it**, after the day's money and draws: a member of a trade
    /// that supplies the order's kind (`ServiceKind::trades`, any member
    /// where the kind names none); for goods, a home whose trade works with
    /// goods and whose goods and day cover it; for work, a home whose hours
    /// are its own today and whose day covers it. Among them, the lowest
    /// value of the day's coin for a sale to the anchor (`Purse::sells_coin`),
    /// then the lowest index; never the one who asked, never anybody but a
    /// member, one order a member a day. The member is told the order's kind
    /// and the amount the cooperative buys of them, the order's without its
    /// margin (`Economy::anchor_cost`). An order what the cooperative holds
    /// for it covers is paired with nobody (`Economy::orders_held`), by that
    /// amount too. Orders are taken oldest
    /// first. An order whose request has left the pool — signed, declined, or
    /// its window closed — is no longer waiting, a purchase for it its member
    /// has not signed leaves the pool too (`World::withdraw_buys`), nor is
    /// the purchase marked for one, and goods held for it are held for none.
    /// The pairs: each member and what the cooperative buys of them, which
    /// its note carries as its own trades.
    pub fn pair_orders(&mut self) -> Vec<(usize, u64)> {
        let Some(anchor) = self.economy.anchor.filter(|_| self.economy.stocked()) else { return Vec::new() };
        let epoch = self.st().epoch;
        let waiting = |w: &World, digest: &str, person: usize| {
            crate::unhex::<32>(digest).is_some_and(|d| w.pool.holds_signature(&d, &w.persons[person].key))
        };
        let gone: Vec<String> = self
            .orders
            .iter()
            .filter(|(d, o)| o.not_after_epoch < epoch || !waiting(self, d, o.person))
            .map(|(d, _)| d.clone())
            .collect();
        for d in gone {
            self.withdraw_buys(&d);
            self.orders.remove(&d);
        }
        let orders = &self.orders;
        self.economy.orders_held.retain(|d, _| orders.contains_key(d));
        let bought: Vec<String> = self.order_buys.keys().filter(|d| !waiting(self, d, anchor)).cloned().collect();
        for d in bought {
            self.order_buys.remove(&d);
        }
        let mut order: Vec<(u64, String)> = self.orders.iter().map(|(d, o)| (o.day, d.clone())).collect();
        order.sort();
        let mut taken = std::collections::BTreeSet::new();
        let mut pairs = Vec::new();
        for (_, digest) in order {
            let Some(o) = self.orders.get(&digest).cloned() else { continue };
            let cost = self.economy.anchor_cost(o.amount);
            let member = match cost <= self.economy.held_for(&digest) {
                true => None,
                false => self.free_member(anchor, &o, &taken),
            };
            if let Some(m) = member {
                taken.insert(m);
                pairs.push((m, cost));
                let what = match o.of {
                    Of::Goods => "your goods",
                    Of::Work => "your work",
                };
                let what = match self.kind_of(&o) {
                    Some(k) => format!("{}, {what},", k.name),
                    None => what.to_string(),
                };
                let line = format!(
                    "The cooperative has an order for {} of {what} today; its request reaches you if it records it",
                    fmt_minor(cost)
                );
                self.persons[m].news.push(line);
            }
            if let Some(x) = self.orders.get_mut(&digest) {
                x.member = member;
            }
        }
        pairs
    }

    /// The member an order is paired with this morning, of those not yet
    /// paired (`pair_orders`).
    fn free_member(&self, anchor: usize, o: &Order, taken: &std::collections::BTreeSet<usize>) -> Option<usize> {
        let e = &self.economy;
        self.persons
            .iter()
            .filter(|p| p.member.is_some() && p.retired.is_none() && self.present(p.index))
            .map(|p| p.index)
            .filter(|&i| i != anchor && Some(i) != e.supplier && i != o.person && !taken.contains(&i))
            .filter(|&i| self.supplies(i, o))
            .filter(|&i| o.of == Of::Work || e.purses[i].goods.is_some())
            .filter(|&i| e.own_hours(i) && e.supply(i, e.anchor_cost(o.amount), Some(o.of)).short.is_none())
            .min_by_key(|&i| (e.purses[i].sells_coin, i))
    }

    /// **The cooperative, where its note carries a purchase from `member`
    /// today** (`World::pair_orders`): the member paired with an order sells
    /// to it, and the sale is the cooperative's to record. Probe 38's paired
    /// member offered the sale itself, was told it sold the cooperative
    /// nothing that day, and declined the cooperative's request when it came.
    pub fn order_buyer(&self, member: usize) -> Option<usize> {
        let anchor = self.economy.anchor?;
        self.orders.values().any(|o| o.member == Some(member)).then_some(anchor)
    }

    /// The kind of service an order is (`SocialConfig::service_kinds`), where
    /// the town names kinds.
    pub fn kind_of(&self, o: &Order) -> Option<&crate::config::ServiceKind> {
        o.kind.and_then(|k| self.cfg.social.service_kinds.get(k))
    }

    /// **Whether this person's trade supplies an order's kind**
    /// (`ServiceKind::trades`): any trade where the kind names none.
    pub fn supplies(&self, person: usize, o: &Order) -> bool {
        self.kind_of(o)
            .is_none_or(|k| k.trades.is_empty() || k.trades.contains(&self.persons[person].card_name))
    }

    /// **Whether an order's request is still in the pool**, its customer's
    /// signature on it: not signed, declined, withdrawn or past its window.
    pub(super) fn order_waits(&self, digest: &str) -> bool {
        let Some(o) = self.orders.get(digest) else { return false };
        crate::unhex::<32>(digest).is_some_and(|d| self.pool.holds_signature(&d, &self.persons[o.person].key))
    }

    /// **The cooperative's kept signatures not given by the close are
    /// dropped** (`World::kept_signs`), and it is told of each order still
    /// waiting, which the next morning's pairing takes up.
    pub(super) fn kept_gone(&mut self) {
        let kept = std::mem::take(&mut self.kept_signs);
        let Some(anchor) = self.economy.anchor else { return };
        for digest in kept {
            let Some(o) = self.orders.get(&digest).filter(|_| self.order_waits(&digest)) else { continue };
            let line = format!(
                "Your signature on {}'s order of {} (ref {}) waited for what it is of, which you did not hold by the \
                 day's end: the order still waits, and the next morning's note names a member for it if one can \
                 supply it",
                self.name_of(o.person),
                self.kind_of(o).map_or("a service", |k| k.name.as_str()),
                &digest[..12]
            );
            self.persons[anchor].news.push(line);
        }
    }

    /// **The cooperative's work not sold by the close is gone**, and it is
    /// told how much.
    pub(super) fn work_gone(&mut self) {
        let Some(anchor) = self.economy.anchor.filter(|_| self.economy.stocked()) else { return };
        let left = self.economy.purses[anchor].work_cost;
        if left > 0 {
            let line = format!("{} of work you bought today was not sold and is gone", fmt_minor(left));
            self.persons[anchor].news.push(line);
        }
    }

    /// **Whether the cooperative has a closing session today**
    /// (`EconomyConfig::stock`): it holds work bought today, or what it holds
    /// for an order waiting on it covers it. A request arriving is no reason of its
    /// own: the cooperative holds nothing for it until a member is paired
    /// with it the next morning, and its own day then reads the two together.
    /// Asked the evening each request arrived, probe 35's cooperative
    /// declined 128 of 129 orders as sales it could not fulfil.
    pub fn closing_due(&self, anchor: usize) -> bool {
        let e = &self.economy;
        if !e.stocked() || Some(anchor) != e.anchor {
            return false;
        }
        e.purses[anchor].work_today > 0 || self.orders.iter().any(|(d, o)| e.supply_order(d, o.amount).short.is_none())
    }
}
