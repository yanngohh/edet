//! **What the town's cash could not settle, with nothing recorded on edet.**
//!
//! A configuration's world lived for a number of days with every day spent
//! on nothing: the ledger crosses its epochs, the weather and the money move,
//! the schedule gives its days, and every trade a lived day's note carries is
//! settled in cash at the day's end (`EconomyConfig::settle_unrecorded`), the
//! day's sales before its purchases as a run settles them, where a buyer
//! without the cash does not buy (`Settled.paid`). What comes
//! back is the share of those trades, by count and by value, that the buyer's
//! cash could not settle: in all, of the homes (every buyer but the anchor),
//! of the homes' purchases from the anchor, of the anchor's own purchases,
//! and by the buyer's card. It is what a town brings to the ledger before
//! anybody uses it: a covered purchase is a purchase the buyer could not
//! otherwise make only where the buyer's cash is short.
//!
//! **Where the town has goods and hours** (`EconomyConfig::stock`), a sale is
//! settled as far as its seller can supply it (`world::stock`), and the
//! readout says beside it what was lost for want of goods and of hours, by
//! term and by who sells; what the goods homes hold and how many hold none;
//! where homes restock (`world::restock`), their restocks and how many their
//! cash could not settle; why a buyer's cash fell short where it did; the
//! goods homes' prices against the town's; and whether the town passes the bar
//! a run is held to before it starts. With the dial the `shortfall` command reads the town again with
//! every sale delivered whatever the buyer's cash, and with `Stock::priced`
//! the other way.
//!
//! **Two towns of one seed.** The days the scheduler gives (`schedule::today`):
//! with nothing recorded nobody is ever seated, so a person with no account
//! lives a day only when its bills have got ahead of it, and the lived trades
//! lean to the first day's members and to households in arrears — and to the
//! members paying in cash for the sales the unseated town draws to them
//! (`EconomyConfig::show_town_sales`), while the unseated town's purchases
//! from them wait on notes nobody opens. And the same budget's days given as
//! if everybody present held an account (`schedule::today_among`): the town a
//! run comes to once most of it is seated.
//!
//! Beside it, what the households come to — in arrears at the end, in
//! arrears through the second half, and a bill above the income the
//! household was drawn, which no trade and no ledger can mend — and what the
//! anchor is asked: the lived trades naming it, by whose note carries them and
//! whether that person could record them on edet, day by day against the
//! sessions it has and the calls a session may make
//! (`RunConfig::sessions_by_card`).
//!
//! **What the paper's axes ask of a town**: of everything the homes pay for
//! on their lived days — their purchases from anybody in the town, and the
//! bills their notes carry, which go outside it in cash but for the share
//! owed to the town's administration (`EconomyConfig::bills_to_anchor_ppm`),
//! a purchase from a member — the share the town sells them; and the anchor's
//! two directions, what it sells the homes and what it buys from them, with
//! the share of its buying its cash could not settle.
//!
//! **The administration's bills, apart from the drawn trades**, where a town
//! owes it a share of every home's bill: how many fell due and for how much,
//! on a lived day's note or at once on another, and what the homes' cash
//! could not pay of them, owed to it.
//!
//! **What a term asks of cover.** The paper sizes a seed on peak simultaneous
//! covered credit (§Sizing the founding seed): the homes' purchases that cash
//! could not settle in a term, by value, are the most a term of this town asks
//! of cover, and the readout prints them beside the seed the configuration
//! declares.
//!
//! **Deterministic, and no measurement of anybody**: a seeded world with
//! nobody in it deciding anything. No model is called.

use std::collections::BTreeMap;

use crate::config::{load_cards, RunConfig};
use crate::fmt_minor;
use crate::world::economy::MONTH;
use crate::world::{genesis, schedule, Trade, World};

/// Which days are lived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Days {
    /// The days `schedule::today` gives, out of the configuration's budget.
    Scheduled,
    /// The days the same rule gives, out of the same budget, with everybody
    /// present admitted as if they held an account.
    Seated,
}

/// Count and value of a set of trades, and of those the buyer's cash could
/// not settle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Share {
    pub trades: u64,
    pub value: u64,
    pub short: u64,
    pub short_value: u64,
}

impl Share {
    fn add(&mut self, amount: u64, short: bool) {
        self.trades += 1;
        self.value += amount;
        if short {
            self.short += 1;
            self.short_value += amount;
        }
    }

    /// The share of the value the buyer's cash could not settle, in parts per
    /// million.
    pub fn short_value_ppm(&self) -> u64 {
        (self.short_value as u128 * 1_000_000)
            .checked_div(self.value as u128)
            .unwrap_or(0) as u64
    }

    fn line(&self) -> String {
        let pct =
            |a: u64, b: u64| if b == 0 { "n/a".to_string() } else { format!("{:.1}%", 100.0 * a as f64 / b as f64) };
        format!(
            "{} of {} trades ({}), {} of {} by value ({})",
            self.short,
            self.trades,
            pct(self.short, self.trades),
            fmt_minor(self.short_value),
            fmt_minor(self.value),
            pct(self.short_value, self.value)
        )
    }
}

/// **The bills the homes owed the town's administration over the readout**
/// (`EconomyConfig::bills_to_anchor_ppm`, `world::Billed`), apart from the
/// drawn trades.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TownBills {
    /// Every one, and their value.
    pub bills: u64,
    pub value: u64,
    /// Those the home's cash could not pay whole, and what it left owed.
    pub short: u64,
    pub unpaid: u64,
    /// Those on the note of a day their home lived, and their value.
    pub on_notes: u64,
    pub on_notes_value: u64,
    /// What the homes still owed the administration at the end.
    pub owed_at_end: u64,
}

/// One household's money over the readout.
#[derive(Clone, Debug, Default)]
pub struct Household {
    pub card: String,
    /// Unpaid bills at the end, to anybody (`Purse::unpaid_bills`).
    pub arrears: u64,
    /// Days of the second half the household was in arrears at the day's
    /// close, of the days of the second half it was in the town.
    pub late_days_in_arrears: u64,
    pub late_days: u64,
    /// Its monthly bill above the monthly income it was drawn: arrears no
    /// trade can mend.
    pub bill_above_income: bool,
}

/// **The supplier's cash over the readout** (`Card::supplier`): with nothing
/// recorded every service is its, so this is its margin; what it would lose
/// to the anchor is at most the services' value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SupplierCash {
    pub start: u64,
    pub end: u64,
    /// Its lowest cash at a day's close, and the day.
    pub lowest: u64,
    pub lowest_day: u64,
    /// Days it closed with bills unpaid.
    pub days_in_arrears: u64,
}

/// What the anchor is asked, over the lived days.
#[derive(Clone, Debug, Default)]
pub struct AnchorLoad {
    /// Days the anchor lived.
    pub days: u64,
    /// Trades on the anchor's own note on those days, which it would open.
    pub on_its_note: u64,
    pub most_on_its_note: u64,
    /// Trades naming the anchor on a member's note: each, recorded, an
    /// offer the anchor signs.
    pub to_sign: u64,
    pub most_to_sign: u64,
    /// The same on the note of a person with no account, who cannot open an
    /// offer: what the anchor would sign if every such person held an account.
    pub to_sign_if_members: u64,
    pub most_to_sign_if_members: u64,
    /// Day by day: the trades on its own note, each day it lived.
    pub opens: Vec<u64>,
    /// Tick by tick: the trades naming it on the lived notes of members.
    pub signs: Vec<u64>,
    /// Tick by tick: every trade naming it on the lived notes of the others,
    /// as a town where everybody holds an account carries them — a sale to it
    /// on its seller's note, though the anchor's carries it while the seller
    /// has no account (`EconomyConfig::show_town_sales`). Each recorded is an
    /// offer the anchor signs.
    pub signs_if_seated: Vec<u64>,
    /// The calls a session of the anchor may make
    /// (`RunConfig::max_calls_of`), and whether its card has a day on every
    /// tick.
    pub calls: u32,
    pub every_tick: bool,
}

/// **The town's goods and hours over the readout** (`EconomyConfig::stock`),
/// where it has them. Every vector is by term, thirty days each.
#[derive(Clone, Debug, Default)]
pub struct StockReading {
    /// What homes whose trade works with goods were asked to sell in cash on
    /// the lived days (a sale to the anchor apart, which it does not buy left
    /// off edet), what they could supply of it, and what was lost for want of
    /// goods and of hours.
    pub goods_asked: Vec<u64>,
    pub goods_supplied: Vec<u64>,
    pub goods_lost_goods: Vec<u64>,
    pub goods_lost_hours: Vec<u64>,
    /// The same for homes that sell their hours alone.
    pub hours_asked: Vec<u64>,
    pub hours_lost: Vec<u64>,
    /// Goods homes in the town, and at the close of each term's last day:
    /// what the goods they held cost them, how many held none, and how many
    /// held goods covering less than a full day of their work.
    pub goods_homes: u64,
    pub held_cost: Vec<u64>,
    pub empty: Vec<u64>,
    pub under_a_day: Vec<u64>,
    /// The homes' purchases cash could not settle, by the buyer's class
    /// (goods homes, then the others), each tagged by what the buyer held then
    /// (`world::Held`): goods costing at least what its cash lacked, IOUs on
    /// others at least that, its next income at least that, and none of
    /// these. A purchase may carry more than one tag. Count and value.
    pub why: [[(u64, u64); 4]; 2],
    /// Goods homes' sales priced above, at and below the town's
    /// (`Stock::priced`), by term; and of the homes' purchases from them,
    /// the value and the cash-short value, priced above the town's and at or
    /// below it.
    pub priced: Vec<[u64; 3]>,
    pub priced_short: [(u64, u64); 2],
    /// Whether every purchase was delivered whatever the buyer's cash
    /// (`World::deliver_unpaid`).
    pub delivered_unpaid: bool,
    /// **Where homes restock** (`Stock::restock_below_ppm`, `world::restock`):
    /// the restocks on the lived days and those the buyer's cash could not
    /// settle, by term; and the goods homes with a restock under way at the
    /// close of each term's last day. Read where the town restocks alone.
    pub restocks_on: bool,
    pub restocks: Vec<Share>,
    pub restocking: Vec<u64>,
}

/// The value at the `pct` percentile of `xs`, by nearest rank.
fn percentile(xs: &[u64], pct: u64) -> u64 {
    let mut v = xs.to_vec();
    v.sort_unstable();
    match v.len() {
        0 => 0,
        n => v[((n as u64 * pct).div_ceil(100).max(1) - 1) as usize],
    }
}

#[derive(Clone, Debug)]
pub struct Shortfall {
    pub days: Days,
    pub ticks: u64,
    pub lived: u64,
    pub all: Share,
    pub by_card: BTreeMap<String, Share>,
    /// Trades whose buyer is a household other than the anchor's: the homes.
    pub homes: Share,
    /// Of those, the trades bought from the anchor.
    pub homes_from_anchor: Share,
    /// Of those, the town's services (`SocialConfig::services_ppm`): with
    /// nothing recorded, every one bought from the supplier in cash.
    pub homes_services: Share,
    /// The homes' trades by the term they were lived in, thirty days each.
    pub homes_by_term: Vec<Share>,
    /// Trades the anchor buys in.
    pub anchor_buying: Share,
    /// Trades the anchor sells in: to the homes, since every other buyer is
    /// one.
    pub anchor_selling: Share,
    /// The bills the homes' lived notes carried, by the term they were lived
    /// in: what a home pays for outside the town, in cash.
    pub homes_bills_by_term: Vec<u64>,
    /// The administration's share of the bills the homes' lived notes
    /// carried, by the term they were lived in: a purchase from a member of
    /// the town (`EconomyConfig::bills_to_anchor_ppm`).
    pub homes_town_bills_by_term: Vec<u64>,
    /// The administration's bills, over the readout.
    pub town_bills: TownBills,
    /// The share of every home's bill owed to the administration.
    pub bills_to_anchor_ppm: u64,
    pub households: Vec<Household>,
    pub anchor: AnchorLoad,
    /// The seed the configuration declares at genesis, every founder's.
    pub seed: u64,
    /// The supplier's cash, where the town has one.
    pub supplier: Option<SupplierCash>,
    /// The town's goods and hours, where it has them.
    pub stock: Option<StockReading>,
}

/// **Live `cfg`'s world for `ticks` days with nothing recorded**, on the days
/// `days` says, and read what its cash could not settle.
pub fn read(cfg: &RunConfig, ticks: u64, days: Days) -> Result<Shortfall, String> {
    read_as(cfg, ticks, days, false)
}

/// The same, where every purchase is delivered whatever the buyer's cash
/// (`World::deliver_unpaid`) if `deliver_unpaid`: what the rule of goods
/// loses by itself.
pub fn read_as(cfg: &RunConfig, ticks: u64, days: Days, deliver_unpaid: bool) -> Result<Shortfall, String> {
    if !cfg.economy.settle_unrecorded {
        return Err("economy.settle_unrecorded is off: a trade nobody records is then never settled, so no cash \
                    falls short of one"
            .into());
    }
    let cards = load_cards(cfg)?;
    cfg.check_supplier(crate::config::supplier_card(&cards).is_some())?;
    let mut w = World::found(cfg, &genesis(cfg, &cards))?;
    w.deliver_unpaid = deliver_unpaid;
    let anchor = w.persons.iter().position(|p| p.anchor);
    let terms = ticks.div_ceil(MONTH) as usize;
    let mut out = Shortfall {
        days,
        ticks,
        lived: 0,
        all: Share::default(),
        by_card: BTreeMap::new(),
        homes: Share::default(),
        homes_from_anchor: Share::default(),
        homes_services: Share::default(),
        homes_by_term: vec![Share::default(); ticks.div_ceil(MONTH) as usize],
        anchor_buying: Share::default(),
        anchor_selling: Share::default(),
        homes_bills_by_term: vec![0; ticks.div_ceil(MONTH) as usize],
        homes_town_bills_by_term: vec![0; ticks.div_ceil(MONTH) as usize],
        town_bills: TownBills::default(),
        bills_to_anchor_ppm: cfg.economy.bills_to_anchor_ppm,
        households: w
            .persons
            .iter()
            .zip(&w.economy.purses)
            .map(|(p, h)| Household {
                card: p.card_name.clone(),
                bill_above_income: h.bill_base > h.income_base * MONTH / h.income_period.max(1),
                ..Default::default()
            })
            .collect(),
        anchor: AnchorLoad {
            calls: anchor
                .map(|a| cfg.max_calls_of(&w.persons[a].card_name))
                .unwrap_or(cfg.model.max_calls_per_turn),
            every_tick: anchor.is_some_and(|a| cfg.every_tick(&w.persons[a].card_name)),
            ..Default::default()
        },
        seed: w.st().seed_members.values().sum(),
        supplier: w.economy.supplier.map(|s| {
            let cash = w.economy.purses[s].cash;
            SupplierCash { start: cash, end: cash, lowest: cash, ..Default::default() }
        }),
        stock: cfg.economy.stock.map(|stock| StockReading {
            goods_asked: vec![0; terms],
            goods_supplied: vec![0; terms],
            goods_lost_goods: vec![0; terms],
            goods_lost_hours: vec![0; terms],
            hours_asked: vec![0; terms],
            hours_lost: vec![0; terms],
            held_cost: vec![0; terms],
            empty: vec![0; terms],
            under_a_day: vec![0; terms],
            priced: vec![[0; 3]; terms],
            delivered_unpaid: deliver_unpaid,
            restocks_on: stock.restock_below_ppm.is_some(),
            restocks: vec![Share::default(); terms],
            restocking: vec![0; terms],
            ..Default::default()
        }),
    };
    for tick in 1..=ticks {
        // As the run draws it, before the day opens.
        let living = match days {
            Days::Scheduled => schedule::today(&w, tick),
            Days::Seated => schedule::today_among(&w, tick, &|_| true),
        };
        w.open_tick(tick, living.clone());
        let (mut on_its_note, mut to_sign, mut if_members, mut if_seated) = (0u64, 0u64, 0u64, 0u64);
        for &p in &living {
            if let Some(a) = anchor {
                // A home's bill from the administration is no drawn trade
                // (`TownBills`).
                let trades: Vec<Trade> = w.trades_of(p).into_iter().filter(|t| !t.bill).collect();
                let naming = trades.iter().filter(|t| t.other == a).count() as u64;
                if p == a {
                    out.anchor.days += 1;
                    on_its_note += trades.len() as u64;
                    out.anchor.opens.push(trades.len() as u64);
                } else {
                    if w.persons[p].member.is_some() {
                        to_sign += naming;
                    }
                    if_members += naming;
                    let m = &w.persons[p].money;
                    let carried_to_anchor = m.sell_carried && m.sell_to.is_some_and(|(b, _)| b == a);
                    if_seated += naming + u64::from(carried_to_anchor);
                }
            }
            // The bills its note carries, before the day spends them.
            if anchor != Some(p) {
                let m = &w.persons[p].money;
                if let Some(term) = out.homes_bills_by_term.get_mut(((tick - 1) / MONTH) as usize) {
                    *term += m.bill;
                }
                if let Some(term) = out.homes_town_bills_by_term.get_mut(((tick - 1) / MONTH) as usize) {
                    *term += m.town_bill + m.town_bill_due.map_or(0, |(_, amount)| amount);
                }
            }
            let seen = w.seen_of(p);
            w.run_day(tick, p, &[], seen);
            out.lived += 1;
        }
        let l = &mut out.anchor;
        l.on_its_note += on_its_note;
        l.most_on_its_note = l.most_on_its_note.max(on_its_note);
        l.to_sign += to_sign;
        l.most_to_sign = l.most_to_sign.max(to_sign);
        l.to_sign_if_members += if_members;
        l.most_to_sign_if_members = l.most_to_sign_if_members.max(if_members);
        l.signs.push(to_sign);
        l.signs_if_seated.push(if_seated);
        for t in &w.traded {
            out.all.add(t.amount, t.cash_short);
            let card = w.persons[t.buyer].card_name.clone();
            out.by_card.entry(card).or_default().add(t.amount, t.cash_short);
            if anchor == Some(t.seller) {
                out.anchor_selling.add(t.amount, t.cash_short);
            }
            if anchor == Some(t.buyer) {
                out.anchor_buying.add(t.amount, t.cash_short);
            } else {
                out.homes.add(t.amount, t.cash_short);
                if let Some(term) = out.homes_by_term.get_mut(((tick - 1) / MONTH) as usize) {
                    term.add(t.amount, t.cash_short);
                }
                if anchor == Some(t.seller) {
                    out.homes_from_anchor.add(t.amount, t.cash_short);
                }
                if t.or.is_some() {
                    out.homes_services.add(t.amount, t.cash_short);
                }
            }
        }
        if let Some(r) = out.stock.as_mut() {
            stock_day(r, &w, tick, anchor);
        }
        // A bill paid on the day its offer left the pool is written again
        // then (`Billed::unbooked`): one bill, which nothing recorded here
        // ever is, counted once, and what it left owed then.
        let b = &mut out.town_bills;
        for bill in &w.bills {
            if bill.arrears > 0 {
                b.short += 1;
                b.unpaid += bill.arrears;
            }
            if bill.unbooked.is_some() {
                continue;
            }
            b.bills += 1;
            b.value += bill.amount;
            if bill.on_note {
                b.on_notes += 1;
                b.on_notes_value += bill.amount;
            }
        }
        if tick > ticks / 2 {
            for (i, h) in out.households.iter_mut().enumerate() {
                if w.persons[i].joined_tick <= tick {
                    h.late_days += 1;
                    h.late_days_in_arrears += u64::from(w.economy.purses[i].unpaid_bills() > 0);
                }
            }
        }
        w.close_tick();
        if let Some(r) = out.stock.as_mut().filter(|_| tick % MONTH == 0 || tick == ticks) {
            stock_term(r, &w, ((tick - 1) / MONTH) as usize, anchor);
        }
        if let (Some(s), Some(c)) = (w.economy.supplier, out.supplier.as_mut()) {
            let purse = &w.economy.purses[s];
            if purse.cash < c.lowest {
                (c.lowest, c.lowest_day) = (purse.cash, tick);
            }
            c.end = purse.cash;
            c.days_in_arrears += u64::from(purse.unpaid_bills() > 0);
        }
    }
    for (h, purse) in out.households.iter_mut().zip(&w.economy.purses) {
        h.arrears = purse.unpaid_bills();
    }
    out.town_bills.owed_at_end = w.economy.purses.iter().map(|p| p.arrears_to_anchor).sum();
    Ok(out)
}

/// One lived tick of the town's goods and hours: what was asked of whom and
/// supplied, why the cash-short were short, and at what price.
fn stock_day(r: &mut StockReading, w: &World, tick: u64, anchor: Option<usize>) {
    let term = ((tick - 1) / MONTH) as usize;
    let goods = |i: usize| w.economy.purses[i].goods.is_some() && Some(i) != anchor;
    let home = |i: usize| Some(i) != anchor && Some(i) != w.economy.supplier;
    for t in w.traded.iter().filter(|t| Some(t.buyer) != anchor && home(t.seller)) {
        match goods(t.seller) {
            true => r.goods_asked[term] += t.amount,
            false => r.hours_asked[term] += t.amount,
        }
        if let Some(price) = t.price_ppm {
            let at = match price.cmp(&crate::world::economy::PPM) {
                std::cmp::Ordering::Greater => 0,
                std::cmp::Ordering::Equal => 1,
                std::cmp::Ordering::Less => 2,
            };
            r.priced[term][at] += 1;
            let p = &mut r.priced_short[usize::from(at > 0)];
            p.0 += t.amount;
            p.1 += if t.cash_short { t.amount } else { 0 };
        }
    }
    let mut lost = vec![0u64; w.persons.len()];
    for l in &w.lost {
        let gone = l.asked - l.supplied;
        lost[l.seller] += gone;
        match (goods(l.seller), l.short) {
            (true, crate::world::stock::Short::Goods) => r.goods_lost_goods[term] += gone,
            (true, _) => r.goods_lost_hours[term] += gone,
            (false, _) => r.hours_lost[term] += gone,
        }
    }
    r.goods_supplied[term] = r.goods_asked[term] - r.goods_lost_goods[term] - r.goods_lost_hours[term];
    for t in w.traded.iter().filter(|t| t.restock) {
        r.restocks[term].add(t.amount, t.cash_short);
    }
    for t in w.traded.iter().filter(|t| t.cash_short && Some(t.buyer) != anchor) {
        let Some(h) = t.buyer_held else { continue };
        let class = &mut r.why[usize::from(!goods(t.buyer))];
        let tags = [h.goods_cost >= h.short, h.ious >= h.short, h.next_income >= h.short];
        for (n, _) in tags.iter().enumerate().filter(|(_, &on)| on) {
            class[n].0 += 1;
            class[n].1 += t.amount;
        }
        if !tags.iter().any(|&on| on) {
            class[3].0 += 1;
            class[3].1 += t.amount;
        }
    }
}

/// The goods homes' goods at the close of a term's last day.
fn stock_term(r: &mut StockReading, w: &World, term: usize, anchor: Option<usize>) {
    let goods_ppm = w.cfg.economy.stock.map_or(1, |s| s.goods_ppm.max(1));
    let homes = w
        .economy
        .purses
        .iter()
        .enumerate()
        .filter(|(i, p)| Some(*i) != anchor && p.goods.is_some() && w.persons[*i].joined_tick <= w.tick);
    r.goods_homes = 0;
    for (i, p) in homes {
        let g = p.goods.unwrap_or_default();
        r.goods_homes += 1;
        r.held_cost[term] += g.cost;
        r.empty[term] += u64::from(g.held == 0);
        let covers = (g.held as u128 * crate::world::economy::PPM as u128 / goods_ppm as u128) as u64;
        r.under_a_day[term] += u64::from(covers < w.economy.full_day(i));
        r.restocking[term] += u64::from(p.restocking);
    }
}

impl Shortfall {
    /// Every figure with its definition, one per line.
    pub fn text(&self) -> String {
        let mut out = Vec::<(String, String, String)>::new();
        let which = match self.days {
            Days::Scheduled => "the days the scheduler gives, out of the budget",
            Days::Seated => {
                "the days the scheduler gives out of the budget, everybody present admitted as if they held an account"
            }
        };
        out.push((
            "days lived".into(),
            format!("{} person-day(s) over {} day(s): {which}", self.lived, self.ticks),
            "nothing is recorded on edet, so every trade a lived day's note carries is settled in cash when the day \
             ends"
                .into(),
        ));
        out.push((
            "cash could not settle".into(),
            self.all.line(),
            "trades of the lived days whose buyer's cash, when the day's trades were settled (its person's sales before \
             its purchases), was short of the amount (`Settled.paid` false), over every trade of the lived days"
                .into(),
        ));
        out.push((
            "  homes".into(),
            self.homes.line(),
            "the same, of the trades whose buyer is any household but the anchor's".into(),
        ));
        out.push((
            "    bought from the anchor".into(),
            self.homes_from_anchor.line(),
            "the same, of the homes' purchases from the anchor".into(),
        ));
        out.push((
            "    services".into(),
            self.homes_services.line(),
            "the same, of the homes' services, which the supplier sells for cash and the anchor on edet: here, with \
             nothing recorded, every one the supplier's"
                .into(),
        ));
        if let Some(c) = &self.supplier {
            out.push((
                "the supplier's cash".into(),
                format!(
                    "{} at the start, {} at the end, lowest {} on day {}; {} day(s) closed with bills unpaid; the \
                     services it sold {}",
                    fmt_minor(c.start),
                    fmt_minor(c.end),
                    fmt_minor(c.lowest),
                    c.lowest_day,
                    c.days_in_arrears,
                    fmt_minor(self.homes_services.value - self.homes_services.short_value)
                ),
                "the supplier's cash at the close of each day: with nothing recorded it sells every service the homes \
                 had the cash for, so what the anchor took from it on edet would come off this margin"
                    .into(),
            ));
        }
        let pct = |s: &Share| match s.value {
            0 => "n/a".to_string(),
            v => format!("{:.1}%", 100.0 * s.short_value as f64 / v as f64),
        };
        let terms: Vec<String> = self
            .homes_by_term
            .iter()
            .enumerate()
            .map(|(i, s)| {
                format!("days {}-{} {}", i as u64 * MONTH + 1, ((i as u64 + 1) * MONTH).min(self.ticks), pct(s))
            })
            .collect();
        out.push((
            "    by term".into(),
            terms.join("; "),
            "the homes' share by value, by the thirty days the trade was lived in".into(),
        ));
        let in_units: Vec<String> = self
            .homes_by_term
            .iter()
            .enumerate()
            .map(|(i, s)| {
                format!(
                    "days {}-{} {}",
                    i as u64 * MONTH + 1,
                    ((i as u64 + 1) * MONTH).min(self.ticks),
                    fmt_minor(s.short_value)
                )
            })
            .collect();
        out.push((
            "    by term, in units".into(),
            format!("{}; the seed declared {}", in_units.join("; "), fmt_minor(self.seed)),
            "the value of the homes' purchases cash could not settle, by the thirty days the trade was lived in: the \
             most a term of this town asks of cover, beside the seed the configuration declares at genesis, which the \
             paper sizes on peak simultaneous covered credit"
                .into(),
        ));
        out.push((
            "  the anchor buying".into(),
            self.anchor_buying.line(),
            "the same, of the trades the anchor buys in".into(),
        ));
        out.push((
            "the anchor's two directions".into(),
            format!(
                "sells {} to the homes in {} trade(s), buys {} from them in {} trade(s), {} of what it buys by value \
                 its cash could not settle",
                fmt_minor(self.anchor_selling.value),
                self.anchor_selling.trades,
                fmt_minor(self.anchor_buying.value),
                self.anchor_buying.trades,
                pct(&self.anchor_buying)
            ),
            "the value of the lived days' trades the anchor sold the homes and bought from them, and the share by \
             value of its purchases its cash was short of when the day's trades were settled"
                .into(),
        ));
        let inputs = |bought: u64, bills: u64| match bought + bills {
            0 => "n/a".to_string(),
            all => format!("{:.1}%", 100.0 * bought as f64 / all as f64),
        };
        let bills: u64 = self.homes_bills_by_term.iter().sum();
        // Where the administration is owed a share of every home's bill, that
        // share is a purchase from a member of the town, and the bills are
        // the rest.
        let shared = self.bills_to_anchor_ppm > 0;
        let town: u64 = self.homes_town_bills_by_term.iter().sum();
        let by_term: Vec<String> = self
            .homes_by_term
            .iter()
            .zip(&self.homes_bills_by_term)
            .zip(&self.homes_town_bills_by_term)
            .enumerate()
            .map(|(i, ((s, &b), &t))| {
                format!(
                    "days {}-{} {}",
                    i as u64 * MONTH + 1,
                    ((i as u64 + 1) * MONTH).min(self.ticks),
                    inputs(s.value + t, b)
                )
            })
            .collect();
        let bought = self.homes.value + town;
        let value = match shared {
            false => format!(
                "{} of {}: {} bought from townspeople, {} in bills; {}",
                inputs(bought, bills),
                fmt_minor(bought + bills),
                fmt_minor(bought),
                fmt_minor(bills),
                by_term.join("; ")
            ),
            true => format!(
                "{} of {}: {} bought from townspeople, {} of it the administration's bills, {} in bills outside the \
                 town; {}",
                inputs(bought, bills),
                fmt_minor(bought + bills),
                fmt_minor(bought),
                fmt_minor(town),
                fmt_minor(bills),
                by_term.join("; ")
            ),
        };
        let defined = match shared {
            false => {
                "the value of the homes' purchases from anybody in the town on the lived days, over that and the bills \
                 their notes carried on the same days, which go outside the town in cash: of everything the homes pay \
                 for, the share the town sells them, overall and by the thirty days it was lived in"
            }
            true => {
                "the value of the homes' purchases from anybody in the town on the lived days, the administration's \
                 share of the bills their notes carried among them (`economy.bills_to_anchor_ppm`), as it is paid \
                 to a member of the town, over that and the rest of those bills, which go outside the town in cash: of \
                 everything the homes pay for, the share the town sells them, overall and by the thirty days it was \
                 lived in"
            }
        };
        out.push(("homes' inputs from the town".into(), value, defined.into()));
        if shared {
            let b = &self.town_bills;
            let share = match b.value {
                0 => "n/a".to_string(),
                v => format!("{:.1}%", 100.0 * b.unpaid as f64 / v as f64),
            };
            out.push((
                "  bills to the administration".into(),
                format!(
                    "{} bill(s), {}; cash could not pay {} of them whole, {} by value ({share}); {} of them, {}, on the \
                     note of a day their home lived; {} still owed to it at the end",
                    b.bills,
                    fmt_minor(b.value),
                    b.short,
                    fmt_minor(b.unpaid),
                    b.on_notes,
                    fmt_minor(b.on_notes_value),
                    fmt_minor(b.owed_at_end)
                ),
                "the administration's share of every home's bill that fell due over the readout \
                 (`economy.bills_to_anchor_ppm`), counted apart from the drawn trades: on the note of a day its home \
                 lived, paid in cash when the day ends, nothing being recorded on edet, and on any other day paid at \
                 once; of their value, what the home's cash could not pay when it was paid, owed to the \
                 administration, which the home's income pays after what it owes outside the town; and what the homes \
                 owed it on the last day"
                    .into(),
            ));
        }
        for (card, s) in &self.by_card {
            out.push((format!("  buyer {card}"), s.line(), "the same, by the buyer's card".into()));
        }
        let present: Vec<&Household> = self.households.iter().filter(|h| h.late_days > 0).collect();
        let in_arrears = present.iter().filter(|h| h.arrears > 0).count();
        let owed: u64 = present.iter().map(|h| h.arrears).sum();
        out.push((
            "in arrears at the end".into(),
            format!("{in_arrears} of {} households, {} in all", present.len(), fmt_minor(owed)),
            "households in the town on the last day with unpaid bills at its close".into(),
        ));
        let stuck: Vec<&&Household> = present
            .iter()
            .filter(|h| h.late_days_in_arrears * 10 >= h.late_days * 9)
            .collect();
        let mut stuck_cards: BTreeMap<&str, u64> = BTreeMap::new();
        for h in &stuck {
            *stuck_cards.entry(h.card.as_str()).or_default() += 1;
        }
        out.push((
            "in arrears through the second half".into(),
            format!(
                "{} households{}",
                stuck.len(),
                if stuck_cards.is_empty() {
                    String::new()
                } else {
                    format!(
                        " ({})",
                        stuck_cards
                            .iter()
                            .map(|(c, n)| format!("{n} {c}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            ),
            "households in arrears at the close of at least nine in ten of the days of the second half they were in \
             the town"
                .into(),
        ));
        out.push((
            "bill above income, by construction".into(),
            format!("{} households", self.households.iter().filter(|h| h.bill_above_income).count()),
            "households whose monthly bill, as drawn, is above the monthly income they were drawn, before any price \
             moves or income cut: in arrears for good whatever they trade"
                .into(),
        ));
        let a = &self.anchor;
        let per = |n: u64, d: u64| if d == 0 { "n/a".to_string() } else { format!("{:.1}", n as f64 / d as f64) };
        out.push((
            "the anchor's days".into(),
            format!(
                "{} day(s); {} trade(s) on its own note, {} a day it lived, at most {} on one",
                a.days,
                a.on_its_note,
                per(a.on_its_note, a.days),
                a.most_on_its_note
            ),
            "days the anchor lived, and the trades its own note carried on them: each one it records is an offer it \
             opens"
                .into(),
        ));
        out.push((
            "the anchor asked to sign".into(),
            format!(
                "{} trade(s), {} a day, at most {} on one day; if everybody held an account {}, {} a day, at most {}",
                a.to_sign,
                per(a.to_sign, self.ticks),
                a.most_to_sign,
                a.to_sign_if_members,
                per(a.to_sign_if_members, self.ticks),
                a.most_to_sign_if_members
            ),
            "trades naming the anchor on the notes of the lived days of members: each one recorded is an offer the \
             anchor signs; and the same counting the notes of people with no account, who cannot open one"
                .into(),
        ));
        let spread = |xs: &[u64]| {
            format!(
                "median {}, 90th percentile {}, at most {}",
                percentile(xs, 50),
                percentile(xs, 90),
                xs.iter().max().copied().unwrap_or(0)
            )
        };
        out.push((
            "the anchor's sessions".into(),
            format!(
                "a day on {} of {} tick(s){}, and a notified session on any tick a request reaches it; {} call(s) a \
                 session",
                a.days,
                self.ticks,
                if a.every_tick { ", its card's every tick" } else { "" },
                a.calls
            ),
            "the days the anchor lived out of the schedule, and the calls each of its sessions may make, its card's \
             own or the town's (`RunConfig::sessions_by_card`): at one tool call a reply, the acts a session holds"
                .into(),
        ));
        out.push((
            "  to open, on its own day".into(),
            spread(&a.opens),
            "the trades on its own note, each day it lived: each recorded is an offer its scheduled day opens".into(),
        ));
        out.push((
            "  to sign, members".into(),
            spread(&a.signs),
            "a tick's trades naming it on the lived notes of members: each recorded is an offer its notified session \
             signs"
                .into(),
        ));
        out.push((
            "  to sign, everybody seated".into(),
            spread(&a.signs_if_seated),
            "a tick's trades naming it on the lived notes of everybody else, a sale to it counted on its seller's note: \
             what its notified session signs once the town holds accounts, when its own note carries its own trades \
             alone"
                .into(),
        ));
        if let Some(r) = &self.stock {
            self.stock_text(r, &mut out);
        }
        let mut text = String::new();
        for (name, value, definition) in out {
            text.push_str(&format!("{name}: {value}\n    defined: {definition}\n"));
        }
        text
    }

    /// The town's goods and hours, where it has them: the lines `text` adds.
    fn stock_text(&self, r: &StockReading, out: &mut Vec<(String, String, String)>) {
        let span = |i: usize| format!("days {}-{}", i as u64 * MONTH + 1, ((i as u64 + 1) * MONTH).min(self.ticks));
        let of =
            |a: u64, b: u64| if b == 0 { "n/a".to_string() } else { format!("{:.1}%", 100.0 * a as f64 / b as f64) };
        let by_term = |f: &dyn Fn(usize) -> String| {
            (0..r.goods_asked.len())
                .map(|i| format!("{} {}", span(i), f(i)))
                .collect::<Vec<_>>()
                .join("; ")
        };
        let delivered = match r.delivered_unpaid {
            true => ", every purchase delivered whatever the buyer's cash",
            false => "",
        };
        out.push((
            format!("goods homes supplied{delivered}"),
            by_term(&|i| {
                format!(
                    "{} of {} asked ({}), lost {} for want of goods and {} of hours",
                    fmt_minor(r.goods_supplied[i]),
                    fmt_minor(r.goods_asked[i]),
                    of(r.goods_supplied[i], r.goods_asked[i]),
                    fmt_minor(r.goods_lost_goods[i]),
                    fmt_minor(r.goods_lost_hours[i])
                )
            }),
            "what homes whose trade works with goods were asked to sell on the lived days, settled in cash with \
             nothing recorded (a sale to the anchor apart, which it does not buy left off edet), and what their goods \
             and their day let them supply of it, by the thirty days it was lived in"
                .into(),
        ));
        out.push((
            "  hours homes lost".into(),
            by_term(&|i| format!("{} of {} asked", fmt_minor(r.hours_lost[i]), fmt_minor(r.hours_asked[i]))),
            "the same for homes that sell their hours alone: what their day could not supply".into(),
        ));
        out.push((
            "  goods held".into(),
            by_term(&|i| {
                format!(
                    "costing {}, {} of {} with none, {} covering less than a day's work",
                    fmt_minor(r.held_cost[i]),
                    r.empty[i],
                    r.goods_homes,
                    r.under_a_day[i]
                )
            }),
            "at the close of each term's last day, the goods homes in the town: what the goods they held cost them, \
             how many held none, and how many held goods covering less than a full day of their work"
                .into(),
        ));
        if r.restocks_on {
            out.push((
                "  restocks".into(),
                by_term(&|i| format!("{}; {} restocking at the close", r.restocks[i].line(), r.restocking[i])),
                "the goods homes' restocks on the lived days (`world::restock`), each a purchase from the trades its \
                 card restocks from back to its opening goods, and of them those the buyer's cash could not settle; \
                 and the goods homes with a restock under way at the close of each term's last day"
                    .into(),
            ));
        }
        let tags = ["goods", "IOUs", "next income", "none of these"];
        for (class, name) in [(0, "goods homes"), (1, "other homes")] {
            let line = tags
                .iter()
                .enumerate()
                .map(|(n, t)| format!("{t} {} ({})", r.why[class][n].0, fmt_minor(r.why[class][n].1)))
                .collect::<Vec<_>>()
                .join("; ");
            out.push((
                format!("  why short, {name}"),
                line,
                "the homes' purchases cash could not settle, by what the buyer held then: goods costing at least what \
                 its cash lacked, IOUs on others on edet at least that, its next income at least that, and none of \
                 these; a purchase may carry more than one"
                    .into(),
            ));
        }
        if r.priced.iter().any(|p| p.iter().any(|&n| n > 0)) {
            out.push((
                "  goods homes' prices".into(),
                by_term(&|i| {
                    let [above, at, below] = r.priced[i];
                    format!("{above} above the town's, {at} at it, {below} below")
                }),
                "the goods homes' sales on the lived days, by the price their goods set that morning".into(),
            ));
            let [up, down] = r.priced_short;
            out.push((
                "  cash short by price".into(),
                format!(
                    "priced above the town's {} of {} ({}); at or below it {} of {} ({})",
                    fmt_minor(up.1),
                    fmt_minor(up.0),
                    of(up.1, up.0),
                    fmt_minor(down.1),
                    fmt_minor(down.0),
                    of(down.1, down.0)
                ),
                "the value of the goods homes' sales whose buyer's cash fell short, priced above the town's and at or \
                 below it"
                    .into(),
            ));
        }
        let last = r.goods_asked.len().saturating_sub(1);
        let (supplied, asked, empty) = (r.goods_supplied[last], r.goods_asked[last], r.empty[last]);
        let trips = supplied * 2 < asked || empty * 2 > r.goods_homes;
        out.push((
            "stop bar".into(),
            format!(
                "goods homes supplied {} of what was asked in {}, and {} of {} held no goods at its close: {}",
                of(supplied, asked),
                span(last),
                empty,
                r.goods_homes,
                if trips { "the bar trips" } else { "under the bar" }
            ),
            "declared before the reading: where nothing is recorded, the run does not start if goods homes supply less \
             than half of what is asked of them in the last term, or more than half of them hold no goods at its close"
                .into(),
        ));
    }
}
