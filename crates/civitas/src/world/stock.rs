//! **Goods and hours: what stands behind a sale** (`EconomyConfig::stock`).
//!
//! A sale is made of its seller's own hours and, where its trade works with goods (`Household::goods`), of
//! goods it bought: a sale of a quantity takes that much of its seller's day and the goods share of it
//! (`Stock::goods_ppm`) of its goods. A full day of a home's work is the top of the band its sales are drawn in
//! (`EconomyConfig::trade_max_minor` at its `Household::trade_pct`). Hours refill every morning and the ones not
//! sold by night are gone; an employed home's are its employer's but on the last two days of each week
//! (`Household::employed`). Goods keep. What a goods home buys of another goods home goes into its goods, and
//! everything else bought is used when bought: work, a service, anything a home that sells its hours alone buys.
//! Where homes restock (`Stock::restock_below_ppm`, `world::restock`), only a restock goes into a home's goods,
//! bought from the trades its card restocks from when its goods run low, and every other purchase is used.
//! The town's administration is supplied from outside it and is never short, and what anybody buys of it is used
//! when bought: the cooperative's bill too, which it pays like a home's. The cooperative has no hours of its
//! own: it sells the members' work it bought that day, gone at night, and the goods on its shelves, which keep,
//! each held at what it paid (`Economy::held_cost`) and sold at that with its margin (`Stock::anchor_margin_ppm`,
//! `Economy::anchor_cost`). What it bought for an order is held for that order and sold to
//! its customer alone (`Economy::orders_held`, `Economy::supply_order`); any other sale of its takes what it holds
//! for none. Probe 39's cooperative bought 119.23 of a print shop's hours for one member's subscription and sold
//! 116.05 of them as two childcare orders and another subscription, then declined the order they were bought for.
//! Probe 36's cooperative bought 47.68 of a print shop's goods at
//! the shop's price, 1.028307, and was refused the order they were bought for: held at its own price, 1.000000,
//! they were worth 46.37.
//!
//! What a seller cannot supply is a sale lost: in cash the buyer pays for the part supplied
//! (`World::settle_in_cash`), and a sale on edet completes whole or not at all (`World::sign`).
//!
//! **Quantities, not money.** Goods and hours are held as minor units at the town's base prices: an amount
//! brought back to an index of one and to the seller's own price, so a move of prices makes and unmakes no
//! goods; what was paid for them is kept beside. The cooperative's sales are of what it paid for them
//! (`Economy::anchor_cost`), and take of what it holds the share of its cost they are. Integers throughout, a sale's quantity and the goods it takes rounded up
//! and what a seller can supply rounded down, so nobody supplies more than it holds. Sales sized on one morning
//! against one seller count what each takes of its day and goods as its delivery will (`Drawn`), so the last of them
//! is not refused for the rounding of the others: probe 40's market stallholder, its goods covering sales of 296.72,
//! sold 72.28 of them to the cooperative for an order and was refused the restock of 224.44 sized to what was left.
//! Delivered, the order took its goods rounded up, and the restock found room for 224.42.
//!
//! Absent the dial nothing here moves: every sale is supplied, and nobody holds goods or hours.

use serde::Serialize;

use super::economy::{Economy, PPM};

/// **The goods a household holds**: a quantity at base prices, what was paid
/// for it, and what it opened with, against which its price is read
/// (`Stock::priced`). The cooperative's shelves open with none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Goods {
    pub held: u64,
    pub cost: u64,
    pub opening: u64,
}

impl Goods {
    /// Goods a home opens with, at what they are worth on its first day.
    pub(super) fn opening(quantity: u64, cost: u64) -> Goods {
        Goods { held: quantity, cost, opening: quantity }
    }

    /// **The price these goods set, in parts per million of the town's**
    /// (`Stock::priced`): only the goods share of a sale moves, with the goods
    /// held against the opening goods. At them, the town's price; with none,
    /// the goods share above it; at twice them or more, the goods share
    /// below. The cooperative's shelves, which open with none, set none.
    pub fn price_ppm(&self, goods_ppm: u64) -> u64 {
        if self.opening == 0 {
            return PPM;
        }
        let open = self.opening as i128;
        let moved = goods_ppm as i128 * (open - self.held as i128) / open;
        (PPM as i128 + moved).max((PPM - goods_ppm) as i128) as u64
    }
}

/// **What stopped a seller short of a sale** (`Economy::supply`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Short {
    /// Its goods cover no more.
    Goods,
    /// Its day has no more work left in it, or its hours are its employer's
    /// today.
    Hours,
    /// The cooperative holds no more of it: work bought today, or goods on
    /// its shelves, held for the order sold, or for no order
    /// (`Economy::orders_held`).
    Held,
}

/// **What a sale is of, where the world knows it**: a service's kind
/// (`ServiceKind::goods`), on an order the cooperative fills; and goods, on
/// a home's restock (`world::restock`). Work takes a seller's hours alone,
/// whatever its trade, and goes nowhere but the day it was bought for; goods
/// are drawn and kept as any goods home's sale is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Of {
    Goods,
    Work,
}

/// What a seller can supply of a sale: the amount, and what stopped it short
/// of the whole, if anything did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Supply {
    pub amount: u64,
    pub short: Option<Short>,
}

/// **What sales already sized draw on a seller's day and goods**
/// (`Economy::room_of`): the quantity of its day they sell and the goods they
/// take, each sale's goods rounded up as its delivery takes them
/// (`Economy::deliver`), so what is left is what the seller can supply once
/// they are delivered, in whatever order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Drawn {
    quantity: u64,
    goods: u64,
}

/// **Whether `tick` is a day an employed home's hours are its own**: the last
/// two of each week.
pub fn own_day_of_week(tick: u64) -> bool {
    tick % 7 >= 5
}

impl Economy {
    /// Whether the town has goods and hours at all (`EconomyConfig::stock`).
    pub fn stocked(&self) -> bool {
        self.cfg.stock.is_some()
    }

    /// **Whether household `i`'s hours are its own today**: everybody's are
    /// but an employed home's on its employer's days.
    pub fn own_hours(&self, i: usize) -> bool {
        !self.purses[i].employed || own_day_of_week(self.today)
    }

    /// The days from today until household `i`'s hours are next its own:
    /// none where they are today.
    pub fn days_to_own_hours(&self, i: usize) -> u64 {
        match self.own_hours(i) {
            true => 0,
            false => 5 - self.today % 7,
        }
    }

    /// **A full day of household `i`'s work, as a quantity**: the top of the
    /// band its sales are drawn in, at its own share of it.
    pub fn full_day(&self, i: usize) -> u64 {
        (self.cfg.trade_max_minor as u128 * self.purses[i].trade_pct as u128 / 100) as u64
    }

    /// What is left of household `i`'s day, as a quantity: nothing on its
    /// employer's days.
    pub fn day_left(&self, i: usize) -> u64 {
        match self.own_hours(i) {
            true => self.full_day(i).saturating_sub(self.purses[i].sold_today),
            false => 0,
        }
    }

    /// An amount at today's index as a quantity at base prices.
    pub(super) fn quantity(&self, amount: u64) -> u64 {
        (amount as u128 * PPM as u128 / self.index_ppm.max(1) as u128) as u64
    }

    /// The index and the seller's price together, in parts per million
    /// squared: what turns a quantity into what it sells for today.
    fn rate(&self, seller: usize) -> u128 {
        self.index_ppm as u128 * self.purses[seller].price_ppm as u128
    }

    /// **The quantity a sale of `amount` by `seller` is**, rounded up: the
    /// most a sale's money is a quantity of.
    pub fn sale_quantity(&self, seller: usize, amount: u64) -> u64 {
        let rate = self.rate(seller).max(1);
        (amount as u128 * PPM as u128 * PPM as u128).div_ceil(rate) as u64
    }

    /// **What `quantity` of `seller`'s sells for today**, rounded down.
    pub fn worth(&self, seller: usize, quantity: u64) -> u64 {
        (quantity as u128 * self.rate(seller) / (PPM as u128 * PPM as u128)) as u64
    }

    /// **The most a quantity of a home's sale of `of` can be today, once
    /// the sales `drawn` counts are delivered** (`room`): without end where
    /// nothing stands behind its sales.
    pub(super) fn room_of(&self, seller: usize, of: Of, drawn: Drawn) -> u64 {
        self.room(seller, Some(of), drawn).map_or(u64::MAX, |(q, _)| q)
    }

    /// **What a sale of `quantity` takes of its seller's goods**, rounded up
    /// (`Stock::goods_ppm`): what its delivery takes (`deliver`).
    fn goods_taken(&self, quantity: u64) -> u64 {
        self.cfg
            .stock
            .map_or(0, |s| (quantity as u128 * s.goods_ppm as u128).div_ceil(PPM as u128) as u64)
    }

    /// **What `drawn` and a sale of `quantity` more draw on its seller**
    /// (`Drawn`): the sale's goods rounded up on their own, as its delivery
    /// takes them.
    pub(super) fn draw(&self, drawn: Drawn, quantity: u64) -> Drawn {
        Drawn {
            quantity: drawn.quantity.saturating_add(quantity),
            goods: drawn.goods.saturating_add(self.goods_taken(quantity)),
        }
    }

    /// The most a quantity of a sale by home `seller` can be today, once the
    /// sales `drawn` counts are delivered, and what stops it there, where
    /// anything does: its day and its goods. Nothing for the supplier, which
    /// is never short, and for the cooperative, whose sales are of what it
    /// paid (`held_cost`).
    fn room(&self, seller: usize, of: Option<Of>, drawn: Drawn) -> Option<(u64, Short)> {
        let stock = self.cfg.stock?;
        if Some(seller) == self.supplier || Some(seller) == self.anchor {
            return None;
        }
        let p = &self.purses[seller];
        let hours = (self.day_left(seller).saturating_sub(drawn.quantity), Short::Hours);
        let goods = p.goods.filter(|_| of != Some(Of::Work)).map(|g| {
            let held = g.held.saturating_sub(drawn.goods);
            ((held as u128 * PPM as u128 / stock.goods_ppm as u128) as u64, Short::Goods)
        });
        Some(match goods {
            Some(g) if g.0 < hours.0 => g,
            _ => hours,
        })
    }

    /// The cooperative's margin (`Stock::anchor_margin_ppm`): none where it
    /// takes none, or the town has no goods and hours.
    pub fn anchor_margin_ppm(&self) -> u64 {
        self.cfg.stock.and_then(|s| s.anchor_margin_ppm).unwrap_or(0)
    }

    /// **What the cooperative paid for what it sells for `amount`**
    /// (`Stock::anchor_margin_ppm`), rounded down: `amount` itself where it
    /// takes no margin. What it holds is held at what it paid
    /// (`Economy::held_cost`), so each sale of its is brought back to that
    /// here, to be weighed against what it holds and taken out of it; and an
    /// order's purchase is the order's amount brought back
    /// (`World::pair_orders`).
    pub fn anchor_cost(&self, amount: u64) -> u64 {
        match self.anchor_margin_ppm() {
            0 => amount,
            m => (amount as u128 * PPM as u128 / (PPM + m) as u128) as u64,
        }
    }

    /// **The most the cooperative sells what cost it `cost` for**: the
    /// largest amount whose cost (`anchor_cost`) is no more than `cost`.
    fn anchor_sells_for(&self, cost: u64) -> u64 {
        let rate = (PPM + self.anchor_margin_ppm()) as u128;
        (((cost as u128 + 1) * rate).div_ceil(PPM as u128) - 1).min(u64::MAX as u128) as u64
    }

    /// **What the cooperative holds of `of`, at what it paid**, which is what
    /// its sales take of it (`Economy::anchor_cost`): the members' work it
    /// bought today and the goods on its shelves, each at its cost.
    pub fn held_cost(&self, anchor: usize, of: Option<Of>) -> u64 {
        let p = &self.purses[anchor];
        let shelves = p.goods.map_or(0, |g| g.cost);
        match of {
            Some(Of::Goods) => shelves,
            Some(Of::Work) => p.work_cost,
            None => shelves.saturating_add(p.work_cost),
        }
    }

    /// **What the cooperative holds for an order, at what it paid**
    /// (`Economy::orders_held`): what it bought of the member paired with
    /// the order and has not sold to its customer.
    pub fn held_for(&self, order: &str) -> u64 {
        self.orders_held.get(order).map_or(0, |&(_, cost)| cost)
    }

    /// What the cooperative holds for orders, of `of`, at what it paid:
    /// of everything where `of` is none.
    fn held_for_orders(&self, of: Option<Of>) -> u64 {
        self.orders_held
            .values()
            .filter(|&&(o, _)| of.is_none_or(|x| x == o))
            .map(|&(_, cost)| cost)
            .sum()
    }

    /// **What the cooperative can supply of an order's sale now**: as much
    /// as what it holds for that order sells for (`Economy::anchor_cost`),
    /// and nothing it holds for another (`Economy::orders_held`).
    pub fn supply_order(&self, order: &str, amount: u64) -> Supply {
        let held = self.held_for(order);
        match self.anchor_cost(amount) <= held {
            true => Supply { amount, short: None },
            false => Supply { amount: self.anchor_sells_for(held).min(amount), short: Some(Short::Held) },
        }
    }

    /// **What the cooperative bought for an order is held for it**, of what
    /// the order is, at what it paid (`Economy::orders_held`).
    pub fn hold_for(&mut self, order: &str, of: Of, cost: u64) {
        let held = self.orders_held.entry(order.to_string()).or_insert((of, 0));
        held.1 = held.1.saturating_add(cost);
    }

    /// **An order's sale takes what was held for it** (`Economy::orders_held`),
    /// `cost` being what the cooperative paid for the sale
    /// (`Economy::anchor_cost`), and the order holds nothing once it is sold
    /// whole.
    pub fn release_for(&mut self, order: &str, cost: u64) {
        let Some(held) = self.orders_held.get_mut(order) else { return };
        held.1 = held.1.saturating_sub(cost);
        if held.1 == 0 {
            self.orders_held.remove(order);
        }
    }

    /// **What `seller` can supply of a sale of `amount` now**, and what stops
    /// it short of the whole: the whole, where the town has no goods and
    /// hours, for its administration, and for a sale its goods and day cover;
    /// for the cooperative, as much as what it holds for no order sells for
    /// (`Economy::anchor_cost`; `Economy::supply_order` for an order's sale).
    pub fn supply(&self, seller: usize, amount: u64, of: Option<Of>) -> Supply {
        let whole = Supply { amount, short: None };
        if self.cfg.stock.is_some() && Some(seller) == self.anchor {
            let held = self.held_cost(seller, of).saturating_sub(self.held_for_orders(of));
            return match self.anchor_cost(amount) <= held {
                true => whole,
                false => Supply { amount: self.anchor_sells_for(held).min(amount), short: Some(Short::Held) },
            };
        }
        let Some((room, short)) = self.room(seller, of, Drawn::default()) else { return whole };
        if amount == 0 || self.sale_quantity(seller, amount) <= room {
            return whole;
        }
        Supply { amount: self.worth(seller, room).min(amount), short: Some(short) }
    }

    /// **A sale of `amount` is delivered**: the seller's day and goods are
    /// drawn on as far as it takes, or the cooperative's work and shelves by
    /// what it paid for the sale (`Economy::anchor_cost`), its work first and none of the work it holds for an
    /// order (an order's sale is released from what was held for it first,
    /// `Economy::release_for`);
    /// and what a goods home buys of a goods home goes into its goods — only
    /// a restock, a sale of goods, where homes restock
    /// (`Stock::restock_below_ppm`) — and what the cooperative buys of a
    /// member onto its shelves or into its day's work, but nothing of the
    /// administration's, whose service, its bill, is used when bought, like
    /// a home's. Everything else bought is used when bought. Called once a sale
    /// has been paid for, in cash or on edet, and for no more than the seller
    /// could supply (`supply`).
    pub fn deliver(&mut self, seller: usize, buyer: usize, amount: u64, of: Option<Of>) {
        let Some(stock) = self.cfg.stock else { return };
        if amount == 0 || seller == buyer {
            return;
        }
        let q = self.sale_quantity(seller, amount);
        let taken = self.goods_taken(q);
        let seller_goods = self.purses[seller].goods.is_some();
        let (anchor, supplier) = (self.anchor, self.supplier);
        if Some(seller) == anchor {
            let cost = self.anchor_cost(amount);
            let work_held = self.held_for_orders(Some(Of::Work));
            let p = &mut self.purses[seller];
            let from_work = match of {
                Some(Of::Goods) => 0,
                _ => cost.min(p.work_cost.saturating_sub(work_held)),
            };
            p.work_today -= at_cost(p.work_today, p.work_cost, from_work);
            p.work_cost -= from_work;
            if let Some(g) = p.goods.as_mut() {
                g.take_cost(cost - from_work);
            }
        } else if Some(seller) != supplier {
            let p = &mut self.purses[seller];
            p.sold_today = p.sold_today.saturating_add(q);
            if of != Some(Of::Work) {
                if let Some(g) = p.goods.as_mut() {
                    g.take(taken);
                }
            }
        }
        if Some(buyer) == anchor {
            let goods = match of {
                _ if Some(seller) == supplier => None,
                Some(o) => Some(o == Of::Goods),
                None => Some(seller_goods),
            };
            let p = &mut self.purses[buyer];
            match goods {
                Some(true) => p.goods.get_or_insert_with(Goods::default).put(q, amount),
                Some(false) => {
                    p.work_today = p.work_today.saturating_add(q);
                    p.work_cost = p.work_cost.saturating_add(amount);
                }
                None => {}
            }
        } else if seller_goods && Some(seller) != anchor && (stock.restock_below_ppm.is_none() || of == Some(Of::Goods))
        {
            if let Some(g) = self.purses[buyer].goods.as_mut() {
                g.put(q, amount);
            }
        }
    }

    /// **The morning of the town's goods and hours**: everybody's day is new,
    /// the work the cooperative bought yesterday is gone, and with it what of
    /// it was held for an order, and a goods home's price is read off the
    /// goods it holds (`Stock::priced`), and the cooperative's is the town's
    /// with its margin (`Stock::anchor_margin_ppm`), before any trade of the
    /// day is sized: what a customer's note asks of the cooperative is drawn
    /// at it.
    pub(super) fn open_stock(&mut self) {
        let Some(stock) = self.cfg.stock else { return };
        self.orders_held.retain(|_, &mut (of, _)| of == Of::Goods);
        let (anchor, margin) = (self.anchor, self.anchor_margin_ppm());
        for (i, p) in self.purses.iter_mut().enumerate() {
            p.sold_today = 0;
            p.work_today = 0;
            p.work_cost = 0;
            p.price_ppm = match (stock.priced, p.goods) {
                _ if Some(i) == anchor => PPM + margin,
                (true, Some(g)) => g.price_ppm(stock.goods_ppm),
                _ => PPM,
            };
        }
    }
}

impl Goods {
    /// Goods taken out, at what they cost on average.
    fn take(&mut self, quantity: u64) {
        let quantity = quantity.min(self.held);
        if quantity == 0 {
            return;
        }
        let cost = (self.cost as u128 * quantity as u128 / self.held as u128) as u64;
        self.held -= quantity;
        self.cost -= cost;
    }

    /// **Goods taken out at what they cost**: the share of them `cost` is of
    /// what was paid for them all.
    fn take_cost(&mut self, cost: u64) {
        let cost = cost.min(self.cost);
        self.held -= at_cost(self.held, self.cost, cost);
        self.cost -= cost;
    }

    /// Goods put in, at what was paid for them.
    fn put(&mut self, quantity: u64, cost: u64) {
        self.held = self.held.saturating_add(quantity);
        self.cost = self.cost.saturating_add(cost);
    }
}

/// **The share of a holding a part of its cost takes**: all of it for the
/// whole cost, none for none, otherwise rounded up, so what is left never
/// costs more than it holds.
fn at_cost(held: u64, cost: u64, part: u64) -> u64 {
    match part {
        0 => 0,
        p if p >= cost => held,
        p => (held as u128 * p as u128).div_ceil(cost as u128).min(held as u128) as u64,
    }
}
