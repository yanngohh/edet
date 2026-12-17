//! **The shadow economy: cash beside the ledger.**
//!
//! The ledger holds no cash and cannot: every amount in `State` is a unit of
//! the community's own credit, and none of its transitions is a cash payment.
//! So the cash every person also holds lives here — a balance per household,
//! income that arrives on a schedule, bills that fall due, and one price index
//! that scales both. A bill leaves the town in cash, but for the share a town
//! may owe its administration (`Economy::administration`,
//! `EconomyConfig::bills_to_anchor_ppm`), which the world has the home pay
//! it, on edet or in cash. Nothing here is audited by `invariants::audit`; the
//! ledger does not know it exists.
//!
//! **Goods and hours**, where the town has them (`EconomyConfig::stock`,
//! `world::stock`), stand behind what a household sells: its hours, new each
//! morning, and, if its trade works with goods, the goods it holds, which also
//! set its price each morning (`Stock::priced`). An employed home's hours are
//! its employer's on five days of seven (`Household::employed`).
//!
//! **The weather is seeded and exogenous.** A hidden regime — calm, boom,
//! crisis — moves by a Markov draw each day, sets how fast prices rise, and in
//! a crisis cuts many households' income at once. Every draw comes from a
//! stream derived from the world seed and shared with nothing the people do,
//! so two runs of one world have the same weather whatever their people did.
//!
//! Integers throughout: minor units of money, parts per million for rates.

use std::collections::{BTreeMap, VecDeque};

use serde::Serialize;

use edet_swarm::rng::{mix, Rng};

use crate::config::{EconomyConfig, Household, SaleBand, SocialConfig};
use crate::streams;
use crate::world::social::Social;
use crate::world::stock::Goods;

pub const PPM: u64 = 1_000_000;
/// Days a month is, for income and bills.
pub const MONTH: u64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Regime {
    Calm,
    Boom,
    Crisis,
}

/// **What kind of trade a day brings**: one that goes on credit — the
/// supplier sells on terms, the customer asks to pay later — or one paid in
/// cash on the day. Drawn only where the town says how much of its trade goes
/// on credit (`SocialConfig::credit_ppm`); how the person actually settles it
/// is still theirs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Terms {
    Credit,
    Cash,
}

/// One household's money.
#[derive(Clone, Debug)]
pub struct Purse {
    pub cash: u64,
    /// Bills that fell due and were not covered, owed outside the town. Paid
    /// first out of income.
    pub arrears: u64,
    /// **The administration's share of bills that cash did not cover**
    /// (`EconomyConfig::bills_to_anchor_ppm`), owed to the administration
    /// (`Economy::administration`): paid out of income after `arrears`,
    /// outside the town first, and what it pays lands in the administration's
    /// cash.
    pub arrears_to_anchor: u64,
    pub income_base: u64,
    pub income_period: u64,
    income_phase: u64,
    pub bill_base: u64,
    bill_phase: u64,
    /// Whether this income is scaled by the price index, as bills always are.
    pub income_indexed: bool,
    /// Percent of the town's trade band this household buys in.
    pub trade_pct: u64,
    /// The last day of a cut to this household's income, if one is running.
    pub cut_until: Option<u64>,
    /// This household's own chance a day of drawing a purchase, where its
    /// card's household names one (`Household::buys_ppm`).
    pub buys_ppm: Option<u64>,
    /// **What it owes other households for trades its cash could not pay**
    /// (`EconomyConfig::owe_unpaid_trades`), by the household it is owed to:
    /// paid out of income after its bills, in the order of the households,
    /// and landing in their cash.
    pub owed: BTreeMap<usize, u64>,
    /// **The goods it holds** (`EconomyConfig::stock`): a home whose trade
    /// works with goods (`Household::goods`), and the cooperative's shelves.
    /// None for every other household, and for everybody where the town has
    /// no goods.
    pub goods: Option<Goods>,
    /// Whether its hours are an employer's five days in seven
    /// (`Household::employed`).
    pub employed: bool,
    /// What of its day it has sold since the morning, as a quantity
    /// (`world::stock`): emptied every morning, so an hour not sold is gone.
    pub sold_today: u64,
    /// The cooperative's members' work it bought today, as a quantity, which
    /// it sells on and which is gone at night (`world::stock`).
    pub work_today: u64,
    /// What the cooperative paid for that work, at which it sells it on
    /// (`Economy::held_cost`): gone with it at night.
    pub work_cost: u64,
    /// **Its price today, in parts per million of the town's**
    /// (`Stock::priced`): set every morning from the goods it holds, before
    /// a trade of the day is sized.
    pub price_ppm: u64,
    /// **The value its coin for a sale to the anchor came to today**
    /// (`SocialConfig::sells_to_anchor`), drawn whatever the dial, and the
    /// largest value where none was drawn: which free member the cooperative
    /// is paired with first for an order (`World::pair_orders`).
    pub sells_coin: u64,
    /// **A restock under way** (`world::restock`): set the morning its goods
    /// are first found under the restock level, and cleared the morning they
    /// are back at its opening, so what one day's suppliers could not supply
    /// is restocked on the next.
    pub restocking: bool,
    rng: Rng,
}

impl Purse {
    /// Every bill this household owes, outside the town and to its
    /// administration.
    pub fn unpaid_bills(&self) -> u64 {
        self.arrears + self.arrears_to_anchor
    }

    /// What it owes other households for trades (`Purse::owed`).
    pub fn owed_for_trades(&self) -> u64 {
        self.owed.values().sum()
    }

    /// **The days until its next income from `tick`**: none where it falls
    /// on `tick` itself, which the morning already paid.
    pub fn days_to_income(&self, tick: u64) -> u64 {
        let period = self.income_period.max(1);
        (period - (tick + self.income_phase) % period) % period
    }
}

/// What happened to a household's money on one day, for the person's news.
#[derive(Clone, Debug, Default, Serialize)]
pub struct CashNews {
    pub income: u64,
    pub income_cut: bool,
    /// Bills that fell due, of them the part that leaves the town: the whole
    /// bill but the administration's share
    /// (`EconomyConfig::bills_to_anchor_ppm`).
    pub bill: u64,
    pub bill_short: u64,
    pub arrears_paid: u64,
    /// Of the income, what went to bills owed to the administration
    /// (`Purse::arrears_to_anchor`), after what was owed outside the town.
    pub town_arrears_paid: u64,
    /// **The administration's share of a bill that fell due today**
    /// (`EconomyConfig::bills_to_anchor_ppm`), owed to the administration
    /// and not yet paid: the administration and the amount. The world carries it on the note of a
    /// home whose day it is, as a purchase from the administration, and has
    /// it paid at once on any other day (`World::open_tick`).
    pub town_bill_due: Option<(usize, u64)>,
    /// The administration's share of bills that fell due on days this person
    /// did not live, paid in cash at once, and of it what cash could not pay,
    /// owed to the administration.
    pub town_bill: u64,
    pub town_bill_short: u64,
    /// For the anchor: what households paid it in cash for the town's bills,
    /// at once, at the end of their days, or out of their income for what
    /// they owed it.
    pub bills_received: u64,
    /// Of the income, what went to households it owed for trades
    /// (`Purse::owed`), after its bills; and what came in from households
    /// that owed it.
    pub owed_paid: u64,
    pub owed_received: u64,
    pub cut_began: bool,
    /// Somebody to buy from today, and what it comes to: the person's own
    /// trade, which is the only reason anybody here has to give or take
    /// credit. Whether they pay it in money or record it on the ledger is
    /// theirs.
    pub buy_from: Option<(usize, u64)>,
    /// Somebody who wants to buy from them, and for how much.
    pub sell_to: Option<(usize, u64)>,
    /// What kind of trade each of the two is, where the town draws one.
    pub buy_terms: Option<Terms>,
    /// Where the purchase is one of the town's services
    /// (`SocialConfig::services_ppm`): the supplier it is bought from in cash
    /// unless the home records it on edet with the anchor, `buy_from`'s
    /// seller.
    pub buy_or: Option<usize>,
    /// Which of the town's kinds of service it is
    /// (`SocialConfig::service_kinds`), where the town names them.
    pub buy_kind: Option<usize>,
    pub sell_terms: Option<Terms>,
    /// What people with no account drew to sell to this member, carried as
    /// the member's own purchases (`EconomyConfig::show_town_sales`): the
    /// seller, what it comes to, and its terms.
    pub town_sales: Vec<(usize, u64, Option<Terms>)>,
    /// **This morning's restock of a goods home's goods** (`world::restock`):
    /// each supplier and what the home buys of it, a purchase that goes into
    /// its goods. Set every morning, so a restock not lived is none the next
    /// day.
    pub restocks: Vec<(usize, u64)>,
    /// This person's sale is carried on its buyer's note, the buyer being a
    /// member and this person not.
    pub sell_carried: bool,
}

#[derive(Clone, Debug)]
pub struct Economy {
    pub(super) cfg: EconomyConfig,
    /// The price level, `PPM` at genesis.
    pub index_ppm: u64,
    pub regime: Regime,
    macro_rng: Rng,
    /// The index at the close of each of the last `MONTH + 1` days.
    history: VecDeque<u64>,
    pub purses: Vec<Purse>,
    world_seed: u64,
    /// Who was in the town on the last day opened; empty before the first.
    present: Vec<bool>,
    /// The household of the town's anchor (`Person::anchor`), the one a
    /// share of everybody's trade is with (`SocialConfig::buys_from_anchor`,
    /// `sells_to_anchor`).
    pub anchor: Option<usize>,
    /// The household of the town's cash supplier (`Person::supplier`), where
    /// it has one: the administration the bills are owed to in the anchor's
    /// place, and the one a service is bought from in cash
    /// (`SocialConfig::services_ppm`).
    pub supplier: Option<usize>,
    /// The last day opened: whose hours are their own today
    /// (`world::stock::own_hours`).
    pub today: u64,
    /// **What the cooperative holds for each order** (`world::orders`), by
    /// the order's digest: what it is of and what the cooperative paid for
    /// it. Its purchase from the member paired with an order is held for
    /// that order, and only that order's sale takes it
    /// (`Economy::supply_order`); work held is gone at night with the work,
    /// and goods held for an order that has left the pool are held for none
    /// (`World::pair_orders`).
    pub orders_held: BTreeMap<String, (super::stock::Of, u64)>,
}

impl Economy {
    /// **The town's administration, which a share of every home's bill is
    /// owed to** (`EconomyConfig::bills_to_anchor_ppm`): the cash supplier
    /// where the town has one, and otherwise the anchor.
    pub fn administration(&self) -> Option<usize> {
        self.supplier.or(self.anchor)
    }

    /// Whether household `i` was in the town on the last day opened.
    fn is_present(&self, i: usize) -> bool {
        self.present.get(i).copied().unwrap_or(true)
    }

    pub fn new(cfg: &EconomyConfig, world_seed: u64) -> Self {
        Economy {
            cfg: cfg.clone(),
            index_ppm: PPM,
            regime: Regime::Calm,
            macro_rng: Rng::seeded(mix(world_seed, streams::MACRO)),
            history: VecDeque::from(vec![PPM]),
            purses: Vec::new(),
            world_seed,
            present: Vec::new(),
            anchor: None,
            supplier: None,
            today: 0,
            orders_held: BTreeMap::new(),
        }
    }

    /// Open a household for person `index`, drawn from that person's own
    /// stream: a skewed starting balance, an income on a weekly, fortnightly or
    /// monthly rhythm, and a monthly bill, each scaled by what `h` says a
    /// person of this card lives at.
    ///
    /// **Every draw happens whatever `h` is**, including the rhythm's when `h`
    /// names one, so the stream a household is drawn from does not depend on
    /// who the person turned out to be: one seed's weather and one seed's
    /// trades are the same against any table of households.
    pub fn open_purse(&mut self, index: usize, h: &Household) {
        debug_assert_eq!(index, self.purses.len(), "a purse per person, in person order");
        let mut rng = Rng::seeded(mix(self.world_seed, streams::HOUSEHOLD + index as u64));
        let pct = |amount: u64, pct: u64| (amount as u128 * pct as u128 / 100) as u64;
        let quarter = (self.cfg.wealth_base_minor / 4).max(1);
        let doublings = rng.next().trailing_zeros().min(h.wealth_doublings_max);
        let cash = pct(quarter.saturating_mul(1u64 << doublings) + rng.below(quarter), h.wealth_pct);
        let drawn_period = [7u64, 14, 30][rng.below(3) as usize];
        let income_period = h.income_period.unwrap_or(drawn_period);
        let income_phase = rng.below(income_period);
        let spread = |rng: &mut Rng, lo_pct: u64, hi_pct: u64| lo_pct + rng.below(hi_pct - lo_pct + 1);
        let income_pct = spread(&mut rng, 50, 150);
        let income_base = pct(self.cfg.income_monthly_minor * income_period / MONTH * income_pct / 100, h.income_pct);
        let bill_pct = spread(&mut rng, 70, 130);
        let mut bill_base = pct(self.cfg.bills_monthly_minor * bill_pct / 100, h.bills_pct);
        // What this household earns in a month, whatever rhythm it earns it on.
        let monthly_income = income_base * MONTH / income_period.max(1);
        let cap = h.bills_max_of_income_ppm.unwrap_or(self.cfg.bills_max_of_income_ppm);
        if cap > 0 {
            let ceiling = (monthly_income as u128 * cap as u128 / PPM as u128) as u64;
            bill_base = bill_base.min(ceiling);
        }
        // A household opens with a cushion against its own bill, not against
        // the town's: the two are drawn apart and only this relates them.
        let months = h.min_months_of_bills_ppm.unwrap_or(self.cfg.wealth_min_months_of_bills_ppm);
        let cash = cash.max((bill_base as u128 * months as u128 / PPM as u128) as u64);
        let bill_phase = rng.below(MONTH);
        // A home whose trade works with goods opens with goods worth the
        // cushion its cash opens with, at the day's prices
        // (`EconomyConfig::stock`): set after every draw, so no stream moves.
        let goods = self.cfg.stock.filter(|_| h.goods).map(|_| {
            let worth = (bill_base as u128 * months as u128 / PPM as u128) as u64;
            Goods::opening(self.quantity(worth), worth)
        });
        self.purses.push(Purse {
            cash,
            arrears: 0,
            arrears_to_anchor: 0,
            income_base,
            income_period,
            income_phase,
            bill_base,
            bill_phase,
            income_indexed: h.income_indexed,
            trade_pct: h.trade_pct,
            cut_until: None,
            buys_ppm: h.buys_ppm,
            owed: BTreeMap::new(),
            goods,
            employed: h.employed && self.cfg.stock.is_some(),
            sold_today: 0,
            work_today: 0,
            work_cost: 0,
            price_ppm: PPM,
            sells_coin: u64::MAX,
            restocking: false,
            rng,
        });
    }

    fn scale(&self, amount: u64) -> u64 {
        (amount as u128 * self.index_ppm as u128 / PPM as u128) as u64
    }

    /// One day of weather and money. Draws the same number of times whatever
    /// happened, so a household's stream does not depend on what anybody did.
    ///
    /// Who a day brings is the town's own graph's to say: with none, anybody
    /// but themselves, drawn evenly.
    /// `present` says who is in the town today: a household that has not come
    /// yet neither earns nor pays, draws no trade, and is drawn by nobody.
    pub fn open_day(
        &mut self,
        tick: u64,
        social: &Social,
        social_cfg: &SocialConfig,
        present: &[bool],
    ) -> Vec<CashNews> {
        let here = |i: usize| present.get(i).copied().unwrap_or(true);
        self.present = (0..self.purses.len()).map(here).collect();
        self.today = tick;
        // A day's hours are new every morning, and the work the cooperative
        // bought yesterday is gone (`world::stock`); and a goods home's price
        // is read off the goods it holds before any trade is sized.
        self.open_stock();
        let c = &self.cfg;
        let roll = self.macro_rng.below(PPM);
        self.regime = match self.regime {
            Regime::Calm if roll < c.calm_to_crisis_ppm => Regime::Crisis,
            Regime::Calm if roll < c.calm_to_crisis_ppm + c.calm_to_boom_ppm => Regime::Boom,
            Regime::Boom if roll < c.boom_to_crisis_ppm => Regime::Crisis,
            Regime::Boom if roll < c.boom_to_crisis_ppm + c.boom_to_calm_ppm => Regime::Calm,
            Regime::Crisis if roll < c.crisis_to_calm_ppm => Regime::Calm,
            r => r,
        };
        let mut rate = match self.regime {
            Regime::Calm => c.calm_inflation_ppm,
            Regime::Boom => c.boom_inflation_ppm,
            Regime::Crisis => c.crisis_inflation_ppm,
        };
        let jump_roll = self.macro_rng.below(PPM);
        let jump_size = c.jump_min_ppm + self.macro_rng.below(c.jump_max_ppm - c.jump_min_ppm + 1);
        if jump_roll < c.jump_ppm {
            rate += jump_size;
        }
        self.index_ppm = (self.index_ppm as u128 * (PPM + rate) as u128 / PPM as u128) as u64;
        self.history.push_back(self.index_ppm);
        while self.history.len() > MONTH as usize + 1 {
            self.history.pop_front();
        }

        let cut_ppm = match self.regime {
            Regime::Calm => c.calm_cut_ppm,
            Regime::Boom => c.calm_cut_ppm / 2,
            Regime::Crisis => c.crisis_cut_ppm,
        };
        let (keeps, cut_days) = (c.cut_keeps_ppm, c.cut_days);
        let mut news = Vec::with_capacity(self.purses.len());
        // What income paid of the bills owed to the administration, landing
        // in its cash once every household's money has moved; and what it paid
        // of what households owed each other for trades.
        let mut to_administration = 0u64;
        let mut to_households: Vec<(usize, u64)> = Vec::new();
        for i in 0..self.purses.len() {
            if !here(i) {
                news.push(CashNews::default());
                continue;
            }
            // A wage follows prices and a pension does not; a bill always does.
            let income = match self.purses[i].income_indexed {
                true => self.scale(self.purses[i].income_base),
                false => self.purses[i].income_base,
            };
            let bill = self.scale(self.purses[i].bill_base);
            // The administration a home's bill is partly owed to
            // (`Economy::administration`), in the town today, and never of its
            // own bill.
            let administration = self
                .administration()
                .filter(|&a| a != i && here(a) && c.bills_to_anchor_ppm > 0);
            let p = &mut self.purses[i];
            let mut n = CashNews::default();
            if p.cut_until.is_some_and(|until| until < tick) {
                p.cut_until = None;
            }
            if p.rng.below(PPM) < cut_ppm && p.cut_until.is_none() {
                p.cut_until = Some(tick + cut_days);
                n.cut_began = true;
            }
            if (tick + p.income_phase).is_multiple_of(p.income_period) {
                let mut amount = income;
                if p.cut_until.is_some() {
                    amount = (amount as u128 * keeps as u128 / PPM as u128) as u64;
                    n.income_cut = true;
                }
                // What is owed outside the town first, then what is owed to
                // the administration.
                let to_arrears = amount.min(p.arrears);
                p.arrears -= to_arrears;
                let to_anchor = (amount - to_arrears).min(p.arrears_to_anchor);
                p.arrears_to_anchor -= to_anchor;
                to_administration += to_anchor;
                // Then what it owes households for trades, in their order.
                let mut left = amount - to_arrears - to_anchor;
                for (&to, owe) in p.owed.iter_mut() {
                    let pay = left.min(*owe);
                    *owe -= pay;
                    left -= pay;
                    n.owed_paid += pay;
                    if pay > 0 {
                        to_households.push((to, pay));
                    }
                }
                p.owed.retain(|_, owe| *owe > 0);
                p.cash += left;
                n.income = amount;
                n.arrears_paid = to_arrears;
                n.town_arrears_paid = to_anchor;
            }
            if (tick + p.bill_phase).is_multiple_of(MONTH) {
                // The administration's share is the world's to have paid: on
                // the home's note if its day is today, at once if not. The
                // rest leaves the town now.
                let share = match administration {
                    Some(_) => (bill as u128 * c.bills_to_anchor_ppm as u128 / PPM as u128) as u64,
                    None => 0,
                };
                let outside = bill - share;
                let paid = outside.min(p.cash);
                p.cash -= paid;
                p.arrears += outside - paid;
                n.bill = outside;
                n.bill_short = outside - paid;
                n.town_bill_due = administration.filter(|_| share > 0).map(|a| (a, share));
            }
            news.push(n);
        }
        if let Some(a) = self.administration().filter(|_| to_administration > 0) {
            self.purses[a].cash += to_administration;
            news[a].bills_received += to_administration;
        }
        for (to, pay) in to_households {
            self.purses[to].cash += pay;
            news[to].owed_received += pay;
        }
        // Who trades with whom today. Drawn after the money, from each
        // person's own stream, so a control run of the same seed meets the
        // same suppliers and the same customers on the same days.
        let people = self.purses.len();
        if people > 1 {
            let span = c.trade_max_minor.saturating_sub(c.trade_min_minor) + 1;
            let index = self.index_ppm;
            for (i, n) in news.iter_mut().enumerate() {
                if !here(i) {
                    continue;
                }
                let scale = |minor: u64| (minor as u128 * index as u128 / PPM as u128) as u64;
                // Every draw first, from this person's own stream, and the
                // band applied after: what a trade comes to is the buyer's
                // size, and for a sale the buyer is the other person.
                let (buy, sell) = {
                    let p = &mut self.purses[i];
                    // The same coin whoever's threshold it is held to
                    // (`Household::buys_ppm`).
                    let buys_ppm = p.buys_ppm.unwrap_or(c.buys_ppm);
                    let buy = (p.rng.below(PPM) < buys_ppm).then(|| {
                        let raw = c.trade_min_minor + p.rng.below(span);
                        social.trade(social_cfg, &mut p.rng, i, people, &here).map(|(j, t)| (j, raw, t))
                    });
                    let sell = (p.rng.below(PPM) < c.sells_ppm).then(|| {
                        let raw = c.trade_min_minor + p.rng.below(span);
                        social.trade(social_cfg, &mut p.rng, i, people, &here).map(|(j, t)| (j, raw, t))
                    });
                    (buy.flatten(), sell.flatten())
                };
                // With the anchor instead, a purchase at its dial and a sale
                // at its own, from a stream of the day and the person's own,
                // two coins whatever the dials, so every draw above is the one
                // it was without it (`SocialConfig::buys_from_anchor`,
                // `sells_to_anchor`).
                // A service is a third coin of the same stream, drawn after
                // the two (`SocialConfig::services_ppm`): bought from the
                // anchor where the home records it on edet, and otherwise from
                // the supplier in cash.
                let (buys, sells, services) =
                    (social_cfg.buys_from_anchor(), social_cfg.sells_to_anchor(), social_cfg.services_ppm);
                let supplier = self.supplier.filter(|&s| s != i && here(s));
                let mut buy_or = None;
                let mut buy_kind = None;
                // The anchor trades by its dials alone
                // (`SocialConfig::anchor_by_dials`): its own draws, and a
                // home's that name it, are dropped after they are drawn.
                let dials_only = self.anchor.filter(|_| social_cfg.anchor_by_dials);
                let mut sells_coin = u64::MAX;
                let not_it =
                    |draw: Option<(usize, u64, Option<Terms>)>| draw.filter(|(j, _, _)| Some(*j) != dials_only);
                let (buy, sell) = match self
                    .anchor
                    .filter(|&a| a != i && here(a) && (buys > 0 || sells > 0 || services > 0))
                {
                    None if dials_only == Some(i) => (None, None),
                    None => (not_it(buy), not_it(sell)),
                    Some(a) => {
                        let mut rng = Rng::seeded(mix(mix(mix(self.world_seed, streams::ANCHOR), tick), i as u64));
                        let (buy_coin, sell_coin) = (rng.below(PPM), rng.below(PPM));
                        let (to_buy, to_sell) = (buy_coin < buys, sell_coin < sells);
                        sells_coin = sell_coin;
                        let to_serve = rng.below(PPM) < services;
                        // On the terms the anchor trades on, where the town
                        // draws terms at all.
                        let credit = social_cfg.credit_ppm.map(|_| Terms::Credit);
                        let with = |draw: Option<(usize, u64, Option<Terms>)>, yes: bool| match draw {
                            Some((_, raw, _)) if yes => Some((a, raw, credit)),
                            other => not_it(other),
                        };
                        let serve = supplier.filter(|_| to_serve && buy.is_some());
                        buy_or = serve;
                        // Its kind and amount, drawn after the three coins
                        // and only for a service (`SocialConfig::service_kinds`).
                        let kind = serve
                            .and_then(|_| social_cfg.service_kind(rng.below(PPM)))
                            .map(|(at, k)| (at, k.min_minor + rng.below(k.max_minor - k.min_minor + 1)));
                        buy_kind = kind.map(|(at, _)| at);
                        let buy = match (buy, kind) {
                            (Some((j, _, t)), Some((_, raw))) => Some((j, raw, t)),
                            (buy, _) => buy,
                        };
                        (with(buy, to_buy || serve.is_some()), with(sell, to_sell))
                    }
                };
                self.purses[i].sells_coin = sells_coin;
                // **An employed home's work day is its employer's**
                // (`Household::employed`): a trade the day drew between it and
                // another home, on whoever's note, is dropped after every
                // draw. A service it buys is bought as on any day.
                let at_work = |j: usize| !self.own_hours(j);
                let buy = buy.filter(|(j, _, _)| buy_or.is_some() || !(at_work(i) || at_work(*j)));
                let sell = sell.filter(|(j, _, _)| !(at_work(i) || at_work(*j)));
                // Whose band a trade is drawn in: the buyer's, or the smaller
                // of the two. Under the buyer's alone a teenager at 35 sold at
                // a manufacturer's 600 and was the creditor on a quarter of
                // pilot-6's contracts, while the manufacturer bought at six
                // times every supplier's scale and was cashless by day 35.
                let pct = |buyer: usize, seller: usize| match c.sale_band {
                    SaleBand::Buyer => self.purses[buyer].trade_pct,
                    SaleBand::Smaller => self.purses[buyer].trade_pct.min(self.purses[seller].trade_pct),
                };
                let band = |raw: u64, pct: u64| scale((raw as u128 * pct as u128 / 100) as u64);
                // And how well the two know each other: a trade between
                // strangers is drawn small (`SocialConfig::stranger_size_pct`),
                // after every draw, so the streams do not move.
                let known = |raw: u64, j: usize| raw * social.size_pct(social_cfg, i, j) / 100;
                // And at the seller's price, which its goods set this morning
                // (`Stock::priced`): the quantity is as drawn.
                let priced = |seller: usize, amount: u64| {
                    (amount as u128 * self.purses[seller].price_ppm as u128 / PPM as u128) as u64
                };
                n.buy_from = buy.map(|(j, raw, _)| (j, priced(j, band(known(raw, j), pct(i, j)))));
                n.sell_to = sell.map(|(j, raw, _)| (j, priced(i, band(known(raw, j), pct(j, i)))));
                n.buy_terms = buy.and_then(|(_, _, t)| t);
                n.buy_or = buy_or;
                n.buy_kind = buy_kind;
                n.sell_terms = sell.and_then(|(_, _, t)| t);
            }
        }
        news
    }

    /// **What household `i`'s next income comes to** at today's prices, a
    /// cut aside: what it would bring if it fell today.
    pub fn next_income(&self, i: usize) -> u64 {
        let p = &self.purses[i];
        match p.income_indexed {
            true => self.scale(p.income_base),
            false => p.income_base,
        }
    }

    /// Move money between two households. Refused, with nothing moved, when
    /// the payer does not have it.
    pub fn pay(&mut self, from: usize, to: usize, amount: u64) -> Result<(), &'static str> {
        if amount == 0 {
            return Err("a payment of nothing");
        }
        if from == to {
            return Err("a payment to yourself");
        }
        let Some(payer) = self.purses.get(from) else { return Err("no such payer") };
        if to >= self.purses.len() {
            return Err("no such payee");
        }
        if payer.cash < amount {
            return Err("not enough cash");
        }
        self.purses[from].cash -= amount;
        self.purses[to].cash += amount;
        Ok(())
    }

    /// **Household `from` pays `amount` of a bill owed to household `to`, the
    /// administration, out of its cash**, and owes it what cash cannot pay
    /// (`Purse::arrears_to_anchor`): what was paid, and what is owed. Unlike
    /// a trade, a bill its payer cannot meet is not refused: it is owed.
    pub fn pay_bill(&mut self, from: usize, to: usize, amount: u64) -> (u64, u64) {
        let paid = amount.min(self.purses[from].cash);
        self.purses[from].cash -= paid;
        self.purses[from].arrears_to_anchor += amount - paid;
        self.purses[to].cash += paid;
        (paid, amount - paid)
    }

    /// **Household `from` pays `amount` of a trade to household `to` out of
    /// its cash, and owes it what cash cannot pay** (`Purse::owed`,
    /// `EconomyConfig::owe_unpaid_trades`): what was paid, and what is owed.
    pub fn pay_owing(&mut self, from: usize, to: usize, amount: u64) -> (u64, u64) {
        let paid = amount.min(self.purses[from].cash);
        self.purses[from].cash -= paid;
        self.purses[to].cash += paid;
        if amount > paid {
            *self.purses[from].owed.entry(to).or_default() += amount - paid;
        }
        (paid, amount - paid)
    }

    /// The published climate: a fact the economy states, never a forecast.
    /// The regime itself is not in it.
    pub fn indicator(&self) -> Indicator {
        let month_ago = self.history.front().copied().unwrap_or(PPM).max(1);
        let change_ppm = self.index_ppm as i128 * PPM as i128 / month_ago as i128 - PPM as i128;
        Indicator {
            price_index: fmt_ppm(self.index_ppm),
            change_over_last_30_days: fmt_signed_percent(change_ppm),
            households_with_income_cut: self
                .purses
                .iter()
                .enumerate()
                .filter(|(i, p)| self.is_present(*i) && p.cut_until.is_some())
                .count(),
            households: (0..self.purses.len()).filter(|&i| self.is_present(i)).count(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Indicator {
    pub price_index: String,
    pub change_over_last_30_days: String,
    pub households_with_income_cut: usize,
    pub households: usize,
}

/// `1234567` ppm as `"1.234567"`.
pub fn fmt_ppm(ppm: u64) -> String {
    format!("{}.{:06}", ppm / PPM, ppm % PPM)
}

/// Signed parts per million as a percentage with two places.
fn fmt_signed_percent(ppm: i128) -> String {
    let sign = if ppm < 0 { "-" } else { "+" };
    let bp = ppm.unsigned_abs() / 100; // hundredths of a percent
    format!("{sign}{}.{:02}%", bp / 100, bp % 100)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{RunConfig, SaleBand};

    /// Two households, one at 35 and one at 600, every day a trade, and one
    /// fixed size: whose band a trade is drawn in is what the amounts say.
    fn town(band: SaleBand) -> Vec<CashNews> {
        let mut cfg = RunConfig::default().economy;
        cfg.buys_ppm = PPM;
        cfg.sells_ppm = PPM;
        cfg.trade_min_minor = 10_000;
        cfg.trade_max_minor = 10_000;
        cfg.calm_inflation_ppm = 0;
        cfg.jump_ppm = 0;
        cfg.calm_cut_ppm = 0;
        cfg.sale_band = band;
        let mut e = Economy::new(&cfg, 7);
        e.open_purse(0, &Household { trade_pct: 35, ..Default::default() });
        e.open_purse(1, &Household { trade_pct: 600, ..Default::default() });
        e.open_day(1, &Social::none(), &crate::config::SocialConfig::default(), &[])
    }

    #[test]
    fn under_the_buyer_s_band_a_small_household_sells_at_a_large_one_s_size() {
        let news = town(SaleBand::Buyer);
        assert_eq!(news[0].buy_from, Some((1, 3_500)), "the teenager buys at 35");
        assert_eq!(news[0].sell_to, Some((1, 60_000)), "and sells at the manufacturer's 600");
        assert_eq!(news[1].buy_from, Some((0, 60_000)));
        assert_eq!(news[1].sell_to, Some((0, 3_500)));
    }

    #[test]
    fn under_the_smaller_band_nobody_trades_beyond_the_smaller_of_the_two() {
        let news = town(SaleBand::Smaller);
        for n in &news {
            assert_eq!(n.buy_from.map(|(_, a)| a), Some(3_500), "{n:?}");
            assert_eq!(n.sell_to.map(|(_, a)| a), Some(3_500), "{n:?}");
        }
    }
}
