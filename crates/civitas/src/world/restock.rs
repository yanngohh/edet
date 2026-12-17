//! **A goods home restocks when its goods run low** (`Stock::restock_below_ppm`, `EconomyConfig::restocks_from`).
//!
//! A shop does not put every purchase it makes on its shelves: it restocks when they run low, from the trades
//! that supply it. On a morning a goods home lives its day with goods under the restock level, a share of the
//! goods it opened with (a month of its own bills, `Household::min_months_of_bills_ppm`), its note carries a
//! restock back to that opening, bought from the homes of the trades its card restocks from. Of them, the lowest
//! value of the day's coin for a sale to the anchor first, then the lowest index, as an order is paired
//! (`World::pair_orders`); each supplies what its goods and its day allow, less what the morning's orders and
//! restocks took of them already, counted as their delivery takes it (`Drawn`), and the next one the rest. A
//! supplier the home already buys from today is passed over: its trade with it is that one.
//!
//! A restock is a purchase like any on the note: recorded on edet if the home chooses, else paid in cash when its
//! day ends, after the day's sales as every purchase is, and either way delivered only as far as its supplier can
//! supply it. A home with no day on a morning has no restock that morning. What none of them supplies waits
//! for the home's next day, until its goods are back at the opening. No coin is drawn for it, so every other draw
//! keeps its value. With restocking on a restock is the one purchase that goes into a home's goods
//! (`Economy::deliver`): probe 35's goods homes held 14% more goods on its thirtieth day than on its first, since
//! every purchase from another goods home went into them.

use std::collections::BTreeMap;

use crate::fmt_minor;

use super::economy::PPM;
use super::stock::{Drawn, Of};
use super::World;

impl World {
    /// **This morning's restocks**, after the draws and the orders' pairing:
    /// each home restocking, a supplier, and what it buys of it. Only homes
    /// that live their day today (`living`) and whose hours are their own
    /// restock; `paired` is what the members paired with an order supply of
    /// it today (`pair_orders`), which their room has no more of. Each
    /// supplier is told. An offer that recorded a restock is forgotten once
    /// it has left the pool (`World::restock_buys`).
    pub(super) fn restocks(&mut self, living: &[usize], paired: &[(usize, u64)]) -> Vec<(usize, usize, u64)> {
        let pending = |w: &World, digest: &str, home: usize| {
            crate::unhex::<32>(digest).is_some_and(|d| w.pool.holds_signature(&d, &w.persons[home].key))
        };
        let gone: Vec<String> = self
            .restock_buys
            .iter()
            .filter(|(d, home)| !pending(self, d, **home))
            .map(|(d, _)| d.clone())
            .collect();
        for d in gone {
            self.restock_buys.remove(&d);
        }
        let Some(below) = self.cfg.economy.stock.and_then(|s| s.restock_below_ppm) else { return Vec::new() };
        let e = &self.economy;
        let (anchor, supplier) = (e.anchor, e.supplier);
        let mut used: BTreeMap<usize, Drawn> = BTreeMap::new();
        for &(m, amount) in paired {
            let drawn = used.get(&m).copied().unwrap_or_default();
            used.insert(m, e.draw(drawn, e.sale_quantity(m, amount)));
        }
        let in_town = |w: &World, i: usize| w.present(i) && w.persons[i].retired.is_none();
        let mut out = Vec::new();
        for home in 0..self.persons.len() {
            let Some(g) = self.economy.purses[home].goods else { continue };
            if Some(home) == anchor || Some(home) == supplier || g.opening == 0 || !in_town(self, home) {
                continue;
            }
            let low = (g.held as u128) * (PPM as u128) < (g.opening as u128) * (below as u128);
            let p = &mut self.economy.purses[home];
            p.restocking = match g.held >= g.opening {
                true => false,
                false => p.restocking || low,
            };
            if !p.restocking || !living.contains(&home) || !self.economy.own_hours(home) {
                continue;
            }
            let Some(trades) = self.cfg.economy.restocks_from.get(&self.persons[home].card_name) else { continue };
            let m = &self.persons[home].money;
            let buying: Vec<usize> = m
                .buy_from
                .map(|(j, _)| j)
                .into_iter()
                .chain(m.town_sales.iter().map(|t| t.0))
                .collect();
            let e = &self.economy;
            let mut suppliers: Vec<usize> = self
                .persons
                .iter()
                .filter(|p| trades.contains(&p.card_name) && in_town(self, p.index))
                .map(|p| p.index)
                .filter(|&j| j != home && Some(j) != anchor && Some(j) != supplier && !buying.contains(&j))
                .filter(|&j| e.purses[j].goods.is_some() && e.own_hours(j))
                .collect();
            suppliers.sort_by_key(|&j| (e.purses[j].sells_coin, j));
            let mut need = g.opening - g.held;
            for j in suppliers {
                let taken = used.get(&j).copied().unwrap_or_default();
                let room = e.room_of(j, Of::Goods, taken);
                let amount = e.worth(j, need.min(room));
                if amount == 0 {
                    continue;
                }
                let q = e.sale_quantity(j, amount);
                used.insert(j, e.draw(taken, q));
                out.push((home, j, amount));
                need = need.saturating_sub(q);
                if need == 0 {
                    break;
                }
            }
        }
        for &(home, j, amount) in &out {
            let line = format!(
                "{}, {}, is restocking their goods and buys {} of yours today: if they record it on edet their \
                 request reaches you, and if not it is settled in cash when their day ends",
                self.name_of(home),
                crate::with_article(&self.persons[home].card_name),
                fmt_minor(amount)
            );
            self.persons[j].news.push(line);
        }
        out
    }
}
