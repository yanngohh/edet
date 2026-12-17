//! The shadow economy's constants: `EconomyConfig`, the `SaleBand` whose scale a drawn trade is sized by, the
//! `Stock` of goods and hours behind a sale, and the `Household` a card lives as.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The shadow economy's constants. Amounts are minor units of money; rates and
/// probabilities are parts per million per day, so no figure is a float.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EconomyConfig {
    /// The scale of starting wealth. A person holds a quarter of this times a
    /// power of two drawn with halving probability, plus change, so a few hold
    /// most of it.
    pub wealth_base_minor: u64,
    pub income_monthly_minor: u64,
    pub bills_monthly_minor: u64,
    pub calm_inflation_ppm: u64,
    pub boom_inflation_ppm: u64,
    pub crisis_inflation_ppm: u64,
    pub calm_to_boom_ppm: u64,
    pub calm_to_crisis_ppm: u64,
    pub boom_to_calm_ppm: u64,
    pub boom_to_crisis_ppm: u64,
    pub crisis_to_calm_ppm: u64,
    /// The chance, per day, of a one-off jump in prices, and its size.
    pub jump_ppm: u64,
    pub jump_min_ppm: u64,
    pub jump_max_ppm: u64,
    /// The chance, per household per day, that its income is cut: small in
    /// calm, large in a crisis, and drawn for every household at once, so a
    /// crisis is a correlated shock.
    pub calm_cut_ppm: u64,
    pub crisis_cut_ppm: u64,
    /// What a cut household still receives, and for how many days.
    pub cut_keeps_ppm: u64,
    pub cut_days: u64,
    /// **What a person's trade brings them**, which is the whole reason a
    /// mutual-credit ledger is of any use: somebody to buy from and somebody
    /// to sell to. Without it a person holds money, pays bills and has no
    /// occasion to give or take credit at all — measured on the first run
    /// against a live model, where ten people over eight days said what they
    /// held, booked no contract at all, and were stopped by hand for it.
    ///
    /// A day brings a purchase with `buys_ppm` and a customer with
    /// `sells_ppm`, each naming a neighbour and an amount between
    /// `trade_min_minor` and `trade_max_minor`, carried with the price index
    /// like everything else. Whether it is paid in money or recorded on the
    /// ledger is the person's to decide, and is the question the run is about.
    ///
    /// Absent from a manifest they are zero, which is a world with no trade in
    /// it — the world every run before this one was lived in.
    #[serde(default)]
    pub buys_ppm: u64,
    #[serde(default)]
    pub sells_ppm: u64,
    #[serde(default)]
    pub trade_min_minor: u64,
    #[serde(default)]
    pub trade_max_minor: u64,
    /// **The most of its own income a household's monthly bills may come to.**
    /// Income and bills are drawn independently — 50% to 150% of the town's
    /// income against 70% to 130% of its bills — and a household that draws
    /// the bottom of one and the top of the other owes more every month than
    /// it earns, for ever, with nothing about it saying so: a manufacturer on
    /// 30-day terms drawn that way is 6,329 in arrears by day 20 of a scripted
    /// run in which nothing else happens to it. A ratio here caps the bill
    /// against the income that household actually drew.
    ///
    /// Absent from a manifest it is zero, which is no cap at all.
    #[serde(default)]
    pub bills_max_of_income_ppm: u64,
    /// **Months of its own bills a household opens with, at least.** The
    /// starting balance is drawn around the town's base and the bill around
    /// the household's card, and nothing relates the two: a manufacturer on
    /// 30-day terms opens on 3,658 against a bill of 9,264 and is in arrears
    /// before its first pay day, which is a statement about the draw and not
    /// about manufacturing. A floor here is the cushion a household keeps
    /// against what it actually owes.
    ///
    /// Absent from a manifest it is zero, which is no floor at all.
    #[serde(default)]
    pub wealth_min_months_of_bills_ppm: u64,
    /// **Whose band a trade is drawn in.** Under `buyer`, what somebody
    /// sells is the size of the person buying it: a teenager at 35 sold at a
    /// manufacturer's 600 and was the creditor on a quarter of pilot-6's 981
    /// contracts, and the manufacturer bought at six times every supplier's
    /// scale and was cashless from day 35 with the town's largest backing.
    /// The table had chosen the creditors and the debtors before any rule of
    /// the ledger acted. Under `smaller` a trade is the smaller of the two
    /// bands: nobody sells more than they are the size of, and nobody buys
    /// more from a supplier than the supplier has.
    ///
    /// Absent from a manifest it is `buyer`, the world every earlier tape
    /// was lived in.
    #[serde(default)]
    pub sale_band: SaleBand,
    /// **A drawn trade nobody records on edet is paid in cash when the day
    /// ends.** A trade is drawn for one person and only that person's note
    /// carries it, so the buyer in somebody's sale never hears of it and the
    /// seller had no way to be paid: pilot-8's sellers settled their sales by
    /// paying their own customers, 1,311 times against 8 the right way round,
    /// and every cash figure of that run counted it. With this on, the buyer
    /// pays the seller at the end of the day of the person whose trade it is,
    /// unless an offer or a signature of that day named the other person on
    /// edet, and paying either party of the day's trade by hand is refused, so
    /// whether a trade goes on the ledger is the one thing a person decides
    /// about it.
    ///
    /// Absent from a manifest it is off: the world every earlier tape was
    /// lived in, where a drawn trade nobody paid simply did not happen.
    #[serde(default)]
    pub settle_unrecorded: bool,
    /// **A sale somebody with no account draws to a member is the member's
    /// purchase to record.** A trade is drawn for one person and nobody
    /// without an account can open an offer, so such a sale reached nobody
    /// who could put it on edet: in pilot-8 a member met a purchase from a
    /// person with no account only when its own draw named one, and the
    /// seller door — a member buying from a newcomer, which seats them on one
    /// of the member's newcomers and leaves them an IOU only for what the
    /// member's balance and cover do not pay — was reached about two dozen
    /// times in 176 days. With this on, the member's note carries the sale
    /// as a purchase of theirs, it settles in cash when the member's day
    /// ends, and the seller's note says the buyer is the one to record it.
    ///
    /// Absent from a manifest it is off: the world every earlier tape was
    /// lived in, where that sale was on the seller's note alone.
    #[serde(default)]
    pub show_town_sales: bool,
    /// **A home's own purchase says what it would owe on edet**: every line of
    /// a member's note that it may put on edet (its bill, a service from the
    /// anchor, a purchase, a restock) carries how it would be paid as it
    /// stands, as the anchor's purchases and every offer waiting for a
    /// signature do (`prompt::day_note`). Without it a home decided its own
    /// purchases knowing nothing of what they would leave it owing: probe 42's
    /// Used town put 83.9% of its purchases from other homes on edet on the
    /// buyer's own day and signed 58.8% of those a seller asked it to sign,
    /// shown the split.
    ///
    /// Absent from a manifest it is off: the world every earlier tape was
    /// lived in.
    #[serde(default)]
    pub show_purchase_cost: bool,
    /// **The share of a home's monthly bill owed to the town's
    /// administration** (`Economy::administration`): the town's cash
    /// supplier where its deck holds one (`Card::supplier`), and otherwise the
    /// anchor (`RunConfig::anchor`). It supplies
    /// the town's light and water, collects its rubbish, cleans its streets,
    /// keeps its parks and runs its buses, schools, fire brigade and public
    /// works. Without a share here every bill leaves the town in cash, with
    /// no trade, offer or choice in it, so the administration never sees what
    /// it is paid for and none of it can go on edet. With one, of every
    /// home's bill (every household's but the administration's own) that part is owed
    /// to the administration and the rest leaves the town. On a day its
    /// person lives it is a purchase from the administration on the home's
    /// note, which the home may record on edet as any purchase from a member
    /// or leave to be paid in cash when its day ends (`settle_unrecorded`);
    /// on a day its person does not live it is paid in cash at once. What
    /// cash cannot pay is owed to the administration
    /// (`Purse::arrears_to_anchor`): a bill is not a trade that a buyer
    /// without the cash simply does not make.
    ///
    /// Absent from a manifest it is zero: every bill leaves the town, the
    /// world every earlier tape was lived in.
    #[serde(default)]
    pub bills_to_anchor_ppm: u64,
    /// **What a buyer's cash cannot pay of a trade whose every offer was
    /// declined is owed to the seller** (`Purse::owed`), paid out of the
    /// buyer's income after its bills; a service is excepted, being bought
    /// from its supplier instead, and a purchase the anchor records, which
    /// declined is not bought (`SocialConfig::anchor_records_purchases`).
    /// Without it a buyer with no cash declined for nothing: probe 10's
    /// cooperative declined members' work it would have
    /// owed them for, and from day 21 most such declines paid the member
    /// nothing at all. **A trade left off edet stays one a buyer without the
    /// cash does not make**, a sale its note carries included: owed as well,
    /// probe 11's cooperative, which read leaving a supply off edet as not
    /// taking it, owed members 20,524 outside edet by day 48 for 53
    /// purchases it never chose to make.
    ///
    /// Absent from a manifest it is off: every earlier town.
    #[serde(default)]
    pub owe_unpaid_trades: bool,
    /// **What stands behind a sale: goods its seller bought, and its own
    /// hours** (`world::stock`). A home whose card works with goods
    /// (`Household::goods`) sells what its goods and its day make; every other
    /// home sells its hours alone. Hours refill every morning and the ones not
    /// sold by night are gone; goods keep. Asked for more than it can supply,
    /// a seller supplies what it can and the rest is a sale lost: in cash the
    /// buyer pays for the part supplied, and a sale on edet completes whole or
    /// not at all. Without it a seller supplied whatever it was asked, so a
    /// purchase made nothing possible later and going without cost a home
    /// nothing: probe 34's goods homes restocked on edet no more often than
    /// anybody bought anything.
    ///
    /// Absent from a manifest there are no goods and no hours and every sale
    /// is supplied: the town every earlier tape was lived in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock: Option<Stock>,
    /// **The trades each goods card restocks from** (`Stock::restock_below_ppm`,
    /// `world::restock`): the café owner's from the baker, the dairy farmer and
    /// the grocer, the plumber's from the hardware store owner. Every card
    /// here, and every trade it names, works with goods (`Household::goods`),
    /// and with restocking on every card that works with goods is here.
    ///
    /// Absent, nobody restocks.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub restocks_from: BTreeMap<String, Vec<String>>,
}

/// **The town's goods and hours** (`EconomyConfig::stock`).
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Stock {
    /// **The share of a goods home's sale that is goods it bought**, in parts
    /// per million and below a million: a sale of 300 takes 100 of its goods
    /// at a third, and the rest is its own work. What a home loses by going
    /// without goods is that rest, which spoils with them; at a million
    /// restocking would buy exactly what it later sells and going without
    /// would cost nothing.
    pub goods_ppm: u64,
    /// **A goods home's price follows the goods it holds**, read at the day's
    /// opening against its opening goods: at them it sells at the town's
    /// price, with none up to the goods share above it, and holding twice
    /// them or more the goods share below it. Only the goods part of the price
    /// moves, and the quantity a trade is drawn for does not: the amount is
    /// set after every draw, as the band is. Hours alone are sold at the
    /// town's price.
    ///
    /// Absent, every sale is at the town's price.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub priced: bool,
    /// **The goods under which a goods home restocks**, in parts per million
    /// of its opening goods (`world::restock`): on a morning it lives its day
    /// with less, its note carries a restock back to its opening from the
    /// trades its card restocks from (`EconomyConfig::restocks_from`), and
    /// what they cannot supply that day waits for its next. With restocking
    /// on, a restock is the one purchase that goes into a home's goods, and
    /// everything else a home buys is used when bought. Probe 35's goods homes
    /// held 14% more goods on its thirtieth day than on its first, since every
    /// purchase from another goods home went into them while a sale took a
    /// third of its quantity out.
    ///
    /// Absent, nobody restocks, and what a goods home buys of another goes
    /// into its goods.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restock_below_ppm: Option<u64>,
    /// **The cooperative's margin**, in parts per million of what it paid
    /// (`Economy::anchor_cost`): it sells what it bought of its members at
    /// that much above what it paid them, and an order's purchase is the
    /// order's amount without it. The ledger pays a receipt into its
    /// receiver's IOUs first, the one due first first, so what its customers
    /// pay above what it paid settles its IOUs to its members before their
    /// dates, and only once it owes nothing stays as its balance: a reserve
    /// against customers who do not pay. Probe 40's cooperative sold at what
    /// it paid; 41 of its customers' IOUs to it, 2,655.03, were in default
    /// by day 90, and from day 85 it was in default itself on eight IOUs to
    /// its members, with no balance to pay them from.
    ///
    /// Absent, it sells at what it paid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_margin_ppm: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaleBand {
    #[default]
    Buyer,
    Smaller,
}

/// **What a household is like, by who lives in it.** The three bases in
/// `EconomyConfig` are the town's middle; a card's entry here is the multiple
/// of each that card lives at, in percent, with the rhythm its income arrives
/// on and whether that income follows prices.
///
/// Absent from a manifest every card is 100% of the base on the rhythm its own
/// draw gives it, which is a town whose wealth says nothing about who anybody
/// is: one tape's first day holds a teenager on 779.99 beside a retiree on
/// 1267.53 and a manufacturer on 30-day terms on 788.69, for no reason but the
/// draw.
///
/// **The draws do not move.** A household is drawn exactly as it is drawn
/// without a profile and scaled after, the same number of times from the same
/// stream, so two runs of one seed still meet the same weather on the same
/// days whatever anybody's card says.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Household {
    /// Percent of `wealth_base_minor` this household's balance is drawn around.
    #[serde(default = "full")]
    pub wealth_pct: u64,
    /// Percent of `income_monthly_minor` it earns.
    #[serde(default = "full")]
    pub income_pct: u64,
    /// Percent of `bills_monthly_minor` it owes every month.
    #[serde(default = "full")]
    pub bills_pct: u64,
    /// Days between pay days: 7, 14 or 30. Absent, the draw decides.
    #[serde(default)]
    pub income_period: Option<u64>,
    /// **Whether this income follows prices.** Bills are scaled by the index
    /// for everybody, so an income that is not scaled with them is squeezed by
    /// every day the index moves: a wage follows and a pension does not, and
    /// that difference is the whole of what inflation does to a retiree.
    /// Absent, it follows.
    #[serde(default = "yes")]
    pub income_indexed: bool,
    /// How far the starting balance may double. The draw is `2^k` with
    /// `P(k) = 2^-(k+1)`, so a cap of ten is a tail of 1,024 times the quarter
    /// base: the teenager who draws it holds more than the manufacturer, and
    /// nothing about the person stops it.
    #[serde(default = "ten")]
    pub wealth_doublings_max: u32,
    /// **Months of its own bills this household opens with, at least**, over
    /// the town's own floor. A business keeps a buffer against the bill it
    /// knows is coming and a teenager keeps nothing, and a floor the whole
    /// town shares cannot say both: at a month and a half of bills the
    /// manufacturer is solvent and the teenager opens on 745, which is the
    /// flat draw over again.
    #[serde(default)]
    pub min_months_of_bills_ppm: Option<u64>,
    /// **Percent of the town's trade band this household buys and sells in.**
    /// `trade_min_minor` and `trade_max_minor` are one band for everybody, so
    /// a manufacturer on 30-day terms buys in the same 20-to-400 as a
    /// teenager and the amounts on the ledger say nothing about who booked
    /// them. Whose band a trade is drawn in is `EconomyConfig::sale_band`:
    /// the buyer's, or the smaller of the two.
    ///
    /// Absent, the whole town trades in one band.
    #[serde(default = "full")]
    pub trade_pct: u64,
    /// **The chance per day that this household's own note draws a
    /// purchase**, in place of the town's `EconomyConfig::buys_ppm`: how a
    /// town says its administration buys little from it while its homes buy
    /// as before. The same coin is drawn and held to this threshold, so the
    /// weather, the anchor's coins and every other household's stream are
    /// what they are without it; a purchase not drawn skips the draws that
    /// size it, so this household's own later draws move.
    ///
    /// Absent, the town's.
    #[serde(default)]
    pub buys_ppm: Option<u64>,
    /// **The most of its own income this household's monthly bills may come
    /// to**, in place of the town's `EconomyConfig::bills_max_of_income_ppm`,
    /// zero for no cap: how a town says its administration spends more than
    /// it is paid from outside, the rest paid by what the town pays it. The
    /// cap is applied after every draw, so no stream moves.
    ///
    /// Absent, the town's.
    #[serde(default)]
    pub bills_max_of_income_ppm: Option<u64>,
    /// **Whether this household's trade works with goods it buys**
    /// (`EconomyConfig::stock`): its card names things it buys to make or
    /// resell what it sells, the baker's flour and the plumber's parts. Such
    /// a home opens with goods worth the months of its own bill its cash
    /// cushion is (`min_months_of_bills_ppm`), and a sale of it takes goods
    /// and hours both. What it buys of another such home goes into its goods,
    /// or, where homes restock (`Stock::restock_below_ppm`), only its restocks
    /// do. Every other home sells its hours alone.
    ///
    /// Absent, it sells its hours alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub goods: bool,
    /// **Whether this household's hours are an employer's five days in seven**
    /// (`EconomyConfig::stock`): its card names an employer, a wage, a salary
    /// or a job. On a work day it is out of the town's trade: every trade a
    /// day draws between it and another home is dropped after the draw, and
    /// its services, bills and income are as on any day. Its own days are the
    /// last two of each week (`world::stock::own_hours`).
    ///
    /// Absent, its hours are its own every day.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub employed: bool,
}

fn full() -> u64 {
    100
}

pub(super) fn yes() -> bool {
    true
}

fn ten() -> u32 {
    10
}

pub(super) fn anchor_seed_pct() -> u64 {
    400
}

impl Default for Household {
    fn default() -> Self {
        Household {
            wealth_pct: 100,
            income_pct: 100,
            bills_pct: 100,
            income_period: None,
            income_indexed: true,
            wealth_doublings_max: 10,
            min_months_of_bills_ppm: None,
            trade_pct: 100,
            buys_ppm: None,
            bills_max_of_income_ppm: None,
            goods: false,
            employed: false,
        }
    }
}
