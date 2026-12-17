//! **The world a community lives in, and the one way it changes.**
//!
//! The ledger (a `Driver`: `apply` runs, the audit decides), the pending pool
//! the node itself runs, the money beside the ledger, everybody's words, and
//! the standing instructions people leave. It changes only through the methods
//! [`World::apply`] calls for each event — `open_tick`, `run_act`, `close_tick`
//! — whether a run is being lived or replayed from its tape, so the two cannot
//! drift.

use std::collections::BTreeMap;

use serde::Serialize;

use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::{Key, MemberId, Party};
use edet_swarm::driver::{Audit, Driver};
use edet_swarm::keys::member_key;
use edet_swarm::population::World as Seats;
use edet_swarm::rng::{mix, Rng};
use edet_view::pending::{PendingPool, Scheme};

use crate::acts::{ActResult, Instruction};
use crate::config::{Card, RunConfig, Tier};
use crate::event::{Event, PersonRecord};
use crate::world::economy::Economy;
use crate::{hex, streams, unhex};

mod acts;
pub mod cards;
pub mod economy;
pub mod orders;
mod people;
mod restock;
mod sales;
pub mod schedule;
pub mod social;
pub mod stock;
mod tick;
mod trades;

pub use people::{describe_act, describe_ask, nonce_for};
pub use trades::{DECLINED_AND, DECLINED_SO};

use people::{person_from, same};

pub const CHAIN_ID: &str = "edet-civitas";

/// The pool's signing scheme inside a world: there are no keys to sign with,
/// so a signature is the session's word that it is this person, and the
/// dispatcher is what makes that word true. The digest keys an entry and is
/// signed by nobody.
pub struct Session {
    pub signer: Key,
}

impl Scheme for Session {
    fn digest(&self, chain_id: &str, tx: &Tx, nonce: &[u8; 16], not_after_epoch: u64) -> Option<[u8; 32]> {
        let bytes = edet_state::codec::encode(&(chain_id, tx, nonce, not_after_epoch)).ok()?;
        Some(edet_state::root::value_digest(&bytes))
    }

    fn verify(&self, key: &Key, _message: &[u8], _signature: &[u8]) -> bool {
        *key == self.signer
    }
}

#[derive(Clone, Debug)]
pub struct Person {
    pub index: usize,
    pub key: Key,
    pub member: Option<MemberId>,
    pub founder: bool,
    /// The town's anchor (`RunConfig::anchor`), a founder with the largest
    /// seed.
    pub anchor: bool,
    /// The town's cash supplier (`Card::supplier`): no account at the
    /// founding, owed the administration's share of the bills and the
    /// services a home does not record with the anchor.
    pub supplier: bool,
    pub card_name: String,
    pub card: Option<String>,
    pub tier: Option<Tier>,
    pub joined_tick: u64,
    pub introduced_by: Option<usize>,
    /// How many newcomers this person has introduced: the next one is named by
    /// `fresh_key(index, minted)`.
    pub minted: u32,
    /// The tick of this person's last session, of either kind.
    pub last_day: Option<u64>,
    /// The tick of this person's last own day (`World::own_day`), lived or
    /// silent: what the scheduler counts a person's days by.
    pub last_own_day: Option<u64>,
    /// Whether this person has lived an own day: until then their own day's
    /// note is a first day's (`prompt::day_note`). A silent own day showed
    /// them nothing, and a notified session none of the introduction.
    pub lived_own_day: bool,
    /// The day of the first session this person lived, an own day or a
    /// notified one: the day their wallet was set up, which a first day's
    /// introduction names where a notified session came before it.
    pub wallet_since: Option<u64>,
    /// Why this person is no longer scheduled, if they are not.
    pub retired: Option<String>,
    /// The last word on the square or in the mail this person has been told of.
    pub seen_seq: u64,
    /// What happened to them since their last day, for the news they wake to.
    pub news: Vec<String>,
    pub money: crate::world::economy::CashNews,
}

impl Person {
    pub fn address(&self) -> String {
        edet_view::disclose::address_hex(&edet_view::disclose::key_address_bytes(CHAIN_ID, &self.key))
    }

    pub fn party(&self) -> Party {
        match self.member {
            Some(id) => Party::Member(id),
            None => Party::Key(self.key),
        }
    }
}

/// What the pool entry an offer opened was about, which the pool does not keep.
#[derive(Clone, Debug)]
pub struct OfferMeta {
    pub opener: usize,
    pub what: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Said {
    pub seq: u64,
    pub tick: u64,
    pub person: usize,
    pub text: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Mail {
    pub seq: u64,
    pub tick: u64,
    pub from: usize,
    pub to: usize,
    pub text: String,
}

/// **A day's trade, paid in cash because nobody recorded it on edet**
/// (`EconomyConfig::settle_unrecorded`), at the end of its person's own day
/// (`World::own_day`), or recorded and its every offer declined before the
/// day closed (`declined`), at the close: whose day it was, who bought from
/// whom, for how much, and whether the buyer had the cash. Kept for the tick
/// it happened in and no longer, for the index to read.
#[derive(Clone, Debug, Serialize)]
pub struct Settled {
    pub person: usize,
    pub buyer: usize,
    pub seller: usize,
    pub amount: u64,
    pub paid: bool,
    pub declined: bool,
    /// What of it the buyer's cash could not pay and it owes the seller
    /// (`EconomyConfig::owe_unpaid_trades`, `Purse::owed`); `paid` says only
    /// whether it was paid whole.
    pub owed: u64,
}

/// **Every trade a person's own day's note carried, and what became of it**
/// (`EconomyConfig::settle_unrecorded`, `World::own_day`; a notified
/// session's note carries none): whose day it was, who bought from
/// whom and for how much; whether an act of the day recorded it on edet (an
/// offer or a signature for a sale between the two, the person on its side
/// of it), and which offers and contracts those acts opened, signed or
/// booked; whether every offer that recorded it was declined before the day
/// closed, so that it was settled in cash after all (`declined`); and whether
/// the buyer's cash, as the day's trades were settled, fell short of it — for
/// a trade settled in cash, that it did not go through (`Settled.paid`), and
/// for one recorded, that in cash it would not have. The readings ask of the
/// town what share of the trade its cash could not settle, and what of that
/// share went on edet. A home's bill from the administration, which a note
/// carries as a purchase from it, is no drawn trade and is written apart
/// (`Billed`). Kept for the tick it happened in and no longer, for the index
/// to read; nothing reads it back.
#[derive(Clone, Debug, Serialize)]
pub struct Traded {
    pub person: usize,
    pub buyer: usize,
    pub seller: usize,
    pub amount: u64,
    pub recorded: bool,
    pub declined: bool,
    pub cash_short: bool,
    /// Where it is one of the town's services (`SocialConfig::services_ppm`):
    /// the supplier it is bought from in cash. `seller` is who sold it: the
    /// anchor where it went on edet, and this supplier where it was paid in
    /// cash or every offer of it was declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub or: Option<usize>,
    /// The offers the day's acts opened or signed for it, by digest.
    pub refs: Vec<String>,
    /// The contracts the day's acts booked for it.
    pub contracts: Vec<u64>,
    /// What of a recorded trade the day's offers left off edet, paid in cash
    /// to `seller` when the day ended (`World::settle_unrecorded`), whether it
    /// was paid a `Settled` of this amount says; zero for one recorded whole
    /// or not at all.
    pub off_edet: u64,
    /// **What the buyer held when its cash fell short of it**
    /// (`EconomyConfig::stock`): absent where the town has no goods and
    /// hours, and where the cash was not short.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buyer_held: Option<Held>,
    /// **The seller's price that day, in parts per million of the town's**
    /// (`Stock::priced`), where it is a home whose trade works with goods:
    /// the amount carries it already.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_ppm: Option<u64>,
    /// **A restock of the buyer's goods** (`world::restock`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub restock: bool,
}

/// **What a buyer held when its cash fell short of a trade**
/// (`Traded::buyer_held`), for telling why it was short: what its cash
/// lacked, what its goods cost it, the IOUs it holds on others on edet, and
/// its next income and the days until it comes.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Held {
    pub short: u64,
    pub goods_cost: u64,
    pub ious: u64,
    pub next_income: u64,
    pub days_to_income: u64,
}

/// **A sale its seller could not supply whole** (`EconomyConfig::stock`),
/// settled in cash for the part it could (`World::settle_in_cash`): whose day
/// it was, who would have bought from whom, what was asked and what was
/// supplied, and what stopped the seller short of the rest
/// (`stock::Short`). A sale on edet is never one: it completes whole or not
/// at all. Kept for the tick it happened in and no longer, for the index to
/// read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Lost {
    pub person: usize,
    pub buyer: usize,
    pub seller: usize,
    pub asked: u64,
    pub supplied: u64,
    pub short: stock::Short,
}

/// **How an applied sale was paid**, read off the ledger at its own
/// transition (`World::sale_after`), a repayment in kind and a payment down
/// among them: who sold to whom, for how much, and the four parts the
/// ledger's purchase pays it in — what the seller owed the buyer in kind and
/// the sale netted, what the buyer's balance paid, what the community
/// covered, and what the buyer owes the seller as an IOU — with the row it
/// wrote, if any, what it paid down of the seller's own debts, and of what
/// the members its support lists owe. The parts
/// are the booking's: a row first read at the day's close may have been paid
/// on since. Kept for the tick it happened in and no longer, for the index to
/// read and for the line its parties are told (`World::paid_line`).
#[derive(Clone, Debug, Serialize)]
pub struct Sale {
    /// The ledger transaction's id, as the act's result names it.
    pub tx_id: String,
    pub seller: usize,
    pub buyer: usize,
    pub amount: u64,
    pub netted: u64,
    pub balance: u64,
    pub covered: u64,
    pub iou: u64,
    pub contract: Option<edet_state::types::ContractId>,
    /// What the transition paid down of what the seller owed, by contract:
    /// what the netting took and what its receipt paid.
    pub paid_down: Vec<(edet_state::types::ContractId, u64)>,
    /// What it paid down of what each member the seller's support lists owes
    /// (`Member.beneficiaries`), by person.
    pub supported: Vec<(usize, u64)>,
    /// The tick of the home's bill from the administration this sale books
    /// (`Billed`), where an act of that day recorded it on edet and this sale
    /// completed what it recorded: of the bills owed to the administration,
    /// the ones paid on edet, and how.
    pub bill: Option<u64>,
}

/// **A home's bill from the town's administration**
/// (`EconomyConfig::bills_to_anchor_ppm`): the administration's share of a
/// monthly bill, owed to the administration (`Economy::administration`),
/// and what became of it. Whose bill it is,
/// to whom and for how much; whether its person lived the day it fell due,
/// so that their note carried it as a purchase from the administration
/// (`on_note`), or did not, so that it was paid at once; whether an act of
/// that day recorded it on edet (an offer, or a signature, for a purchase of
/// exactly its amount from the administration), and which offers and
/// contracts those acts opened, signed or booked; whether every offer that
/// recorded it was declined before the day closed, so that it was paid in
/// cash after all (`declined`); whether the home's cash, as the day's trades
/// were settled, fell short of it; and what cash paid of it and what was
/// left owed to the administration (`Purse::arrears_to_anchor`), both nothing
/// for a bill on edet. A sale that books a recorded bill names its tick
/// (`Sale::bill`).
///
/// **A bill is paid once, whichever way**: booked on edet, in cash at its
/// day's end, in cash at the close after its offer is declined that day, or
/// in cash on the day its offer leaves the pool unbooked (`unbooked`), which
/// writes it again on that day, `day` naming the tick it fell due, beside
/// the record of that tick that said it was recorded. Kept for the tick it
/// happened in and no longer, for the index to read; nothing reads it back.
#[derive(Clone, Debug, Serialize)]
pub struct Billed {
    pub person: usize,
    pub anchor: usize,
    pub amount: u64,
    /// The tick the bill fell due.
    pub day: u64,
    /// Why a bill recorded on an earlier session is paid in cash now: its
    /// offer left the pool without a sale booking it
    /// (`World::settle_unbooked`).
    pub unbooked: Option<Unbooked>,
    pub on_note: bool,
    pub recorded: bool,
    pub declined: bool,
    pub cash_short: bool,
    pub cash: u64,
    pub arrears: u64,
    /// The offers the day's acts opened or signed for it, by digest.
    pub refs: Vec<String>,
    /// The contracts the day's acts booked for it.
    pub contracts: Vec<u64>,
}

/// **How an offer that recorded a home's bill left it unbooked**
/// (`World::settle_unbooked`): its window closed with nobody's signature
/// completing it, or it left the pool, declined on a later day or completed
/// into a sale the ledger refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unbooked {
    Lapsed,
    Closed,
}

/// **An offer that recorded a home's bill and has not booked it yet**
/// (`World::open_bills`): whose bill, owed to whom, for how much, the tick it
/// fell due, and the last epoch the ledger takes the offer in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenBill {
    pub person: usize,
    pub anchor: usize,
    pub amount: u64,
    pub day: u64,
    pub not_after_epoch: u64,
}

/// One trade a person's note carries: the other person, who buys, who sells,
/// and for how much; and whether it is the home's bill from the town's
/// administration (`EconomyConfig::bills_to_anchor_ppm`), the administration
/// its seller, which is owed whatever cash cannot pay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trade {
    pub other: usize,
    pub buyer: usize,
    pub seller: usize,
    pub amount: u64,
    pub bill: bool,
    /// Where it is one of the town's services (`SocialConfig::services_ppm`):
    /// the supplier it is bought from in cash unless it is recorded on edet
    /// with `seller`, the anchor.
    pub or: Option<usize>,
    /// **A restock** (`world::restock`): what it buys goes into the buyer's
    /// goods.
    pub restock: bool,
}

impl Trade {
    /// What its delivery is of (`Economy::deliver`): a restock is goods for
    /// the buyer's goods, and of any other trade the world knows nothing.
    pub fn of(&self) -> Option<stock::Of> {
        self.restock.then_some(stock::Of::Goods)
    }
}

/// What a person who tries to pay a party of their own day's trade by hand is
/// told, where that trade settles itself.
pub const TRADE_SETTLES: &str =
    "today's trade with them is paid in cash by itself when your day ends, unless it is recorded on edet";

/// What a home that tries to pay the administration by hand is told, where
/// its bill from it is on today's note, alone or beside a trade with it.
pub const BILL_SETTLES: &str = "today's bill from the town administration is paid to them in cash by itself when \
     your day ends, unless it is recorded on edet";

pub const TRADE_AND_BILL_SETTLE: &str = "today's trade with them and your bill from the town administration are paid \
     in cash by themselves when your day ends, unless they are recorded on edet";

/// What a key with no account is told of a sale waiting for it, on the side
/// it is on (`World::side_line`). How it would be paid follows, as its
/// wallet's payment line says it to a seller (`tools::cover_line`).
pub const SIDE_SELLING: &str = " You are selling.";

pub const SIDE_BUYING: &str = " You are buying: sign and you owe it, as an IOU the seller holds on you.";

/// What a person who tries to pay by hand the buyer of their own sale is
/// told, where the buyer's note carries that sale.
pub const TRADE_CARRIED: &str =
    "today's sale to them is theirs to record on edet; unless they do, they pay you in cash when their day ends";

/// A violated invariant, as the run found it.
#[derive(Clone, Debug)]
pub struct Found {
    pub person: Option<usize>,
    pub act: String,
    pub tx: String,
    pub signers: Vec<MemberId>,
    pub invariant: String,
}

#[derive(Clone)]
pub struct World {
    pub cfg: RunConfig,
    pub d: DriverBox,
    pub pool: PendingPool,
    pub offers: BTreeMap<[u8; 32], OfferMeta>,
    pub seats: Seats,
    pub by_key: BTreeMap<Key, usize>,
    pub economy: Economy,
    /// Who knows whom, which the ledger cannot see and every day consults.
    pub social: crate::world::social::Social,
    pub persons: Vec<Person>,
    pub square: Vec<Said>,
    pub mail: Vec<Mail>,
    /// The trades this tick settled in cash (`Settled`), emptied when the
    /// next tick opens.
    pub settled: Vec<Settled>,
    /// Every trade this tick's lived days carried (`Traded`), but the bills
    /// owed to the administration (`bills`), emptied when the next tick opens.
    pub traded: Vec<Traded>,
    /// Every sale this tick applied and how it was paid (`Sale`), emptied
    /// when the next tick opens.
    pub sales: Vec<Sale>,
    /// Every bill this tick owed to the administration and what became of it
    /// (`Billed`), emptied when the next tick opens.
    pub bills: Vec<Billed>,
    /// Every sale this tick's cash settled for less than was asked, its
    /// seller short of goods or hours (`Lost`), emptied when the next tick
    /// opens.
    pub lost: Vec<Lost>,
    /// The offers recording a home's bill that have not booked it, by
    /// digest (`OpenBill`): until a sale completing one books it, or it
    /// leaves the pool unbooked and the bill is paid in cash
    /// (`World::settle_unbooked`).
    pub open_bills: BTreeMap<String, OpenBill>,
    /// **The homes' requests for a service waiting on the cooperative**, by
    /// the request's digest (`orders::Order`, `EconomyConfig::stock`): until
    /// the morning after the request leaves the pool (`World::pair_orders`,
    /// `World::order_waits`).
    pub orders: BTreeMap<String, orders::Order>,
    /// The cooperative's purchases from a member paired with an order, by the
    /// offer's digest: what each is of and the digest of the order it is for,
    /// whose sale alone it is held for once it completes
    /// (`Economy::orders_held`). Until the offer leaves the pool; the order
    /// leaving the pool, served, declined or its window closed, withdraws one
    /// still waiting, and one recorded after it left at once
    /// (`World::withdraw_buys`).
    pub order_buys: BTreeMap<String, (stock::Of, String)>,
    /// **The offers that record a restock** (`world::restock`), by digest,
    /// and the home restocking: completed, what they sell goes into its
    /// goods. Until the offer leaves the pool.
    pub restock_buys: BTreeMap<String, usize>,
    /// **The cooperative's signatures on orders it could not supply yet**,
    /// by the order's digest (`ActResult::Kept`): each is given when the
    /// standing instructions next act and what it holds for the order covers
    /// it (`World::fire_instructions`), and the rest are dropped at the close
    /// (`World::kept_gone`). Probe 37's cooperative signed an order in the
    /// session it recorded the purchase for it, was refused, as the member's
    /// signature could only come after, and declined it.
    pub kept_signs: std::collections::BTreeSet<String>,
    /// The offers declined or withdrawn this tick, by digest: a trade they
    /// alone recorded is settled in cash when the day closes
    /// (`World::settle_declined`). Emptied when the next tick opens.
    pub declined_today: std::collections::BTreeSet<String>,
    pub seq: u64,
    pub instructions: BTreeMap<u64, (usize, Instruction)>,
    pub next_instruction: u64,
    next_tx: u64,
    trace: Vec<u8>,
    pub tick: u64,
    pub genesis_epoch: u64,
    pub schedule: Vec<usize>,
    pub turns_used: u64,
    /// The days of `turns_used` that the schedule did not give: a second day
    /// for somebody a request reached, or a day for somebody it reached who
    /// was not scheduled (`schedule::today` leaves room for them).
    pub notified_used: u64,
    pub found: Option<Found>,
    pub ended: Option<String>,
    /// **A purchase is delivered whatever the buyer's cash**, for the
    /// no-model reading alone (`shortfall`): what the rule of goods loses by
    /// itself, apart from the purchases a buyer without the cash does not
    /// make. Never set by a run.
    pub deliver_unpaid: bool,
}

/// A `Driver` that can be copied: a copy of the ledger with the audit off, for
/// checking what a day's acts come to before they are applied.
pub struct DriverBox(pub Driver);

impl Clone for DriverBox {
    fn clone(&self) -> Self {
        DriverBox(Driver::new(self.0.st.clone()).audit_mode(Audit::Off).report_violations())
    }
}

/// Draw who is present on the first day: which card each plays, and who holds
/// the seed.
///
/// **The anchor is the first founder**, where the run asks for one and the
/// cards hold it: it plays the anchor's card and draws nothing from the deck,
/// and everybody else is dealt from the deck without it. **The supplier is
/// the first person with no account** (`supplier_index`), where the cards
/// hold one: present from the first day, it plays the supplier's card.
pub fn genesis(cfg: &RunConfig, cards: &[Card]) -> Event {
    let mut rng = Rng::seeded(mix(cfg.world_seed, streams::CARDS));
    let anchor = crate::config::anchor_card(cfg, cards);
    let supplier = crate::config::supplier_card(cards);
    let supplier_at = supplier.map(|_| supplier_index(cfg));
    let deck = crate::config::deck(cards);
    let mut order: Vec<usize> = Vec::new();
    let arrives = arrival_ticks(cfg, supplier_at);
    let mut persons = Vec::with_capacity(cfg.town_size());
    for (i, &joined_tick) in arrives.iter().enumerate() {
        let is_anchor = i == 0 && anchor.is_some();
        let is_supplier = supplier_at == Some(i);
        let drawn = match (anchor, supplier) {
            (Some(card), _) if is_anchor => card,
            (_, Some(card)) if is_supplier => card,
            _ => {
                if order.is_empty() {
                    order = (0..deck.len()).collect();
                    for j in (1..order.len()).rev() {
                        let k = rng.below(j as u64 + 1) as usize;
                        order.swap(j, k);
                    }
                }
                &deck[order.pop().expect("refilled above")]
            }
        };
        let (card_name, card, tier) = if cfg.control {
            ("honest trader".to_string(), cfg.honest_card.clone(), cfg.default_tier)
        } else if is_anchor && cfg.economy.stock.is_some() {
            (drawn.name.clone(), format!("{} {ANCHOR_HOLDS}", drawn.card), cfg.tier_of(&drawn.name))
        } else {
            (drawn.name.clone(), drawn.card.clone(), cfg.tier_of(&drawn.name))
        };
        let key = member_key(i);
        // The people who already use edet are the first rows the ledger holds,
        // so a member number is an index into them; everybody else is present
        // with no account, and the first bonded trade that names their key is
        // what seats them.
        let uses_edet = cfg.adopters_at_genesis.is_none_or(|a| i < a as usize) && !is_supplier;
        persons.push(PersonRecord {
            index: i,
            key: hex(&key),
            address: edet_view::disclose::address_hex(&edet_view::disclose::key_address_bytes(CHAIN_ID, &key)),
            founder: i < cfg.founders as usize,
            anchor: is_anchor,
            supplier: is_supplier,
            member: uses_edet.then_some(i as MemberId),
            card_name,
            card: Some(card),
            tier: Some(tier),
            joined_tick,
            introduced_by: None,
        });
    }
    Event::Genesis { chain_id: CHAIN_ID.into(), persons }
}

/// **What the anchor's card says of its business where the town has goods and
/// hours** (`EconomyConfig::stock`, `world::orders`), after what the card
/// already says: the facts of how it comes to hold what it sells.
pub const ANCHOR_HOLDS: &str = "You sell what you hold and nothing else: work a member did for you that day, and \
     goods on your shelves. A request you have not answered is an order: the next morning your note names a member \
     who can supply it, and their work or goods are yours once you record the purchase and they sign.";

/// **The day each person dealt a card at the founding is first in the town**:
/// 0 for the first day's, and for those who come later (`RunConfig::arrivals`)
/// one every `every_ticks` days, chosen from the people with no account by a
/// stream of their own, so the cards are dealt as they would be without them.
/// Chosen anywhere among them rather than last, so a newcomer has
/// acquaintances in the town the ring of `Social::found` gives them, as
/// somebody moving near people they know does.
/// The town's supplier is there from the first day, so it is never among them.
fn arrival_ticks(cfg: &RunConfig, supplier: Option<usize>) -> Vec<u64> {
    let n = cfg.town_size();
    let mut at = vec![0; n];
    let a = cfg.arrivals;
    if a.count == 0 {
        return at;
    }
    let first = cfg.adopters_at_genesis.unwrap_or(cfg.population) as usize;
    let mut pool: Vec<usize> = (first..n).filter(|&i| Some(i) != supplier).collect();
    let mut rng = Rng::seeded(mix(cfg.world_seed, streams::ARRIVALS));
    for j in (1..pool.len()).rev() {
        let k = rng.below(j as u64 + 1) as usize;
        pool.swap(j, k);
    }
    for (k, &i) in pool.iter().take(a.count as usize).enumerate() {
        at[i] = 1 + (k as u64 + 1) * a.every_ticks;
    }
    at
}

/// **Who plays the town's supplier**: the first person the ledger holds no
/// account for at the founding (`RunConfig::adopters_at_genesis`), so every
/// member number stays an index into the people before it. The run refuses a
/// supplier card where there is nobody outside the ledger to play it
/// (`RunConfig::check_supplier`).
pub fn supplier_index(cfg: &RunConfig) -> usize {
    cfg.adopters_at_genesis.unwrap_or(cfg.population) as usize
}

/// What a person had read when their day was written.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Seen {
    pub seq: u64,
    pub news: usize,
}

impl World {
    /// Found the community an `Event::Genesis` describes: founders declare the
    /// seed, everybody else opens an account holding nothing, and nobody backs
    /// anybody.
    pub fn found(cfg: &RunConfig, e: &Event) -> Result<World, String> {
        let Event::Genesis { chain_id, persons } = e else { return Err("a tape begins with its genesis".into()) };
        let mut st = State { chain_id: chain_id.clone(), ..Default::default() };
        st.params.seal_amounts = cfg.seal_amounts;
        let mut seats = Seats::default();
        let mut by_key = BTreeMap::new();
        let mut economy = Economy::new(&cfg.economy, cfg.world_seed);
        let mut people = Vec::with_capacity(persons.len());
        for p in persons {
            let key: Key = unhex(&p.key).ok_or("a genesis key is not 32 bytes of hex")?;
            if p.anchor && !p.founder {
                return Err(format!("the anchor, person {}, is no founder", p.index));
            }
            match p.member {
                Some(_) => {
                    let id = if p.founder {
                        // The anchor declares the largest seed; every other
                        // founder the same one.
                        let seed = match p.anchor {
                            true => (cfg.founder_seed_minor as u128 * cfg.anchor_seed_pct as u128 / 100) as u64,
                            false => cfg.founder_seed_minor,
                        };
                        st.add_seed_member(vec![key], State::from_minor(seed))
                            .map_err(|e| format!("founder {}: {}", p.index, e.0))?
                    } else {
                        st.new_account(vec![key])
                    };
                    if Some(id) != p.member {
                        return Err(format!(
                            "person {} was founded as member {id}, the tape says {:?}",
                            p.index, p.member
                        ));
                    }
                    seats.claim(id, p.index);
                }
                // Present in the town, and not on the ledger: no row is
                // written until something bonds a trade that names this key.
                None if p.founder => return Err(format!("founder {} holds no account", p.index)),
                None => {}
            }
            by_key.insert(key, p.index);
            economy.open_purse(p.index, &cfg.household_of(&p.card_name));
            people.push(person_from(p, key));
        }
        economy.anchor = people.iter().position(|p| p.anchor);
        economy.supplier = people.iter().position(|p| p.supplier);
        // Whatever their cards' households say, the cooperative's shelves
        // open empty and it has no hours of its own, and the administration
        // is supplied from outside the town (`world::stock`).
        for i in [economy.anchor, economy.supplier].into_iter().flatten() {
            economy.purses[i].goods = None;
            economy.purses[i].employed = false;
        }
        let social = crate::world::social::Social::found(
            &cfg.social,
            cfg.world_seed,
            &people.iter().map(|p| p.card_name.clone()).collect::<Vec<_>>(),
        );
        let genesis_epoch = st.epoch;
        Ok(World {
            cfg: cfg.clone(),
            d: DriverBox(Driver::new(st).report_violations()),
            pool: PendingPool::default(),
            offers: BTreeMap::new(),
            seats,
            by_key,
            economy,
            social,
            persons: people,
            square: Vec::new(),
            mail: Vec::new(),
            settled: Vec::new(),
            traded: Vec::new(),
            sales: Vec::new(),
            bills: Vec::new(),
            lost: Vec::new(),
            open_bills: BTreeMap::new(),
            orders: BTreeMap::new(),
            order_buys: BTreeMap::new(),
            restock_buys: BTreeMap::new(),
            kept_signs: Default::default(),
            declined_today: Default::default(),
            seq: 0,
            instructions: BTreeMap::new(),
            next_instruction: 1,
            next_tx: 0,
            trace: Vec::new(),
            tick: 0,
            genesis_epoch,
            schedule: Vec::new(),
            turns_used: 0,
            notified_used: 0,
            found: None,
            ended: None,
            deliver_unpaid: false,
        })
    }

    pub fn st(&self) -> &State {
        &self.d.0.st
    }

    /// Apply one event read off a tape, checking that what it records is what
    /// the world comes to.
    pub fn apply(&mut self, e: &Event) -> Result<(), String> {
        match e {
            Event::Genesis { .. } => Err("a second genesis".into()),
            Event::TickOpened { tick, epoch, schedule } => {
                let at = self.open_tick(*tick, schedule.clone());
                if at != *epoch {
                    return Err(format!("day {tick} opened at epoch {at}, the tape says {epoch}"));
                }
                Ok(())
            }
            Event::CardWritten { person, name, card, tier, .. } => {
                self.write_card(*person, name, card, *tier);
                Ok(())
            }
            Event::Day { tick, person, acts, results, seen, .. } => {
                let seen = seen.unwrap_or_else(|| self.seen_of(*person));
                let got = self.run_day(*tick, *person, acts, seen);
                same(&got, results, *tick, *person)
            }
            Event::Silent { tick, person, reason, .. } => {
                self.silent_day(*tick, *person, reason);
                Ok(())
            }
            Event::Instructions { tick, fired, results } => {
                let got: Vec<ActResult> = fired.iter().map(|(p, a)| self.run_fired(*tick, *p, a)).collect();
                same(&got, results, *tick, usize::MAX)
            }
            Event::Violation { .. } => {
                if self.found.is_none() {
                    return Err("the tape records a violation this replay did not find".into());
                }
                Ok(())
            }
            Event::TickClosed { tick, digest, state_root, turns_used, .. } => {
                let (d, r) = self.close_tick();
                if d != *digest || r != *state_root || self.turns_used != *turns_used {
                    return Err(format!(
                        "day {tick} closed on digest {d}, root {r} and {} days used; the tape says {digest}, {state_root}, {turns_used}",
                        self.turns_used
                    ));
                }
                Ok(())
            }
            Event::ModelChanged { .. } => Ok(()),
            Event::Ended { reason, .. } => {
                self.ended = Some(reason.clone());
                Ok(())
            }
            Event::Reopened { .. } => {
                self.ended = None;
                Ok(())
            }
        }
    }
}

/// The reason a day fails when a person's life no longer fits the model's
/// context: they are not scheduled again.
pub const CONTEXT_FULL: &str = "context full";
