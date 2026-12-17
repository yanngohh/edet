//! Who is in the town and how they meet: `Arrivals`, `SocialConfig` and `TrustConfig`, what people have read
//! (`KnowledgeConfig`) and the doors by which outsiders take edet up (`AdoptionConfig`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// **How somebody who does not use edet comes to use it.** A person with no
/// account is scheduled only while an offer waits for them, so absent from a
/// manifest the only door in is an invitation — which is the world a run lives
/// in when everybody was seated at genesis and the question never arose.
///
/// The other two doors are the ones people actually walk through: a household
/// whose bills have got ahead of it goes looking for credit, and a person who
/// can see the thing working asks to join. Neither is a belief about the
/// ledger; both are facts about the person's own day.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AdoptionConfig {
    /// Arrears past which a household goes looking for credit. Zero is never.
    #[serde(default)]
    pub arrears_minor: u64,
    /// The chance a day, per contract the community settled in the last thirty
    /// days, that somebody outside asks to join: what seeing it work is worth.
    #[serde(default)]
    pub per_settled_ppm: u64,
    /// The most that chance may come to on any one day.
    #[serde(default)]
    pub max_ppm: u64,
}

/// **Who knows whom, and how often a day brings a stranger.** Absent from a
/// manifest `knows_mean` is zero and there is no graph: everybody knows
/// everybody, every counterparty is drawn evenly from the whole town, and
/// nobody is ever put to the choice a covered claim exists to answer.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SocialConfig {
    /// How many people a person knows, before their card says otherwise.
    #[serde(default)]
    pub knows_mean: u32,
    /// The share of the ring's edges that go to somebody across the town
    /// instead of a near neighbour: what makes a town small-world.
    #[serde(default)]
    pub rewire_ppm: u64,
    /// The share of a day's trades that bring somebody this person has never
    /// dealt with — the new customer, and the only reason to ever need the
    /// community to stand behind a name.
    #[serde(default)]
    pub strangers_ppm: u64,
    /// How many people a person of this card knows, by card name.
    #[serde(default)]
    pub knows_by_card: BTreeMap<String, u32>,
    /// **The share of the first day's acquaintances that are long ones**, the
    /// two of them trusting each other: drawn per acquaintance from a stream
    /// of its own, so the graph of who knows whom is the same graph whatever
    /// this says.
    ///
    /// Absent from a manifest it is zero, and nobody trusts anybody from the
    /// first day.
    #[serde(default)]
    pub trusted_ppm: u64,
    /// **How many dealings make two people trust each other**: trades that
    /// complete on the ledger and, in a town where trust is a relation at
    /// all, payments in cash. Zero is never by dealing.
    ///
    /// With this and `trusted_ppm` both zero there is no trust in the town:
    /// the note names nobody as trusted and a cash payment introduces nobody,
    /// which is the town every earlier tape was lived in.
    #[serde(default)]
    pub trust_after_dealings: u32,
    /// **The share of a day's trades that go on credit**: the supplier sells
    /// on terms, the customer asks to pay later. The rest are paid in cash on
    /// the day. Each trade's note says which kind of trade it is, and whether
    /// it is paid in money or recorded on the ledger is still the person's to
    /// decide.
    ///
    /// Absent from a manifest no terms are drawn, and who a trade brings is
    /// `strangers_ppm`'s alone.
    #[serde(default)]
    pub credit_ppm: Option<u64>,
    /// **The draw's acquaintance share.** Of the trades on credit, the share
    /// drawn among the people this person knows, the rest among strangers; of
    /// the trades in cash, the same share drawn among strangers, the rest
    /// among acquaintances. Credit goes where people know each other and cash
    /// where they do not, which is what a town's trade is like. Read only with
    /// `credit_ppm`, and then in place of `strangers_ppm`.
    #[serde(default)]
    pub acquaintance_ppm: u64,
    /// **How big a trade is between people who have never met**, in percent
    /// of the size the two households' band draws: people rarely buy from or
    /// sell to somebody they do not know, and when they do it is small (the
    /// user's word before pilot-10). It grows with each dealing between the
    /// two, a third of the way to full size a dealing at
    /// `trust_after_dealings` of three, and is full once they trust each
    /// other; people who knew each other before they ever dealt trade at full
    /// size from the first. A fact of the world's draw, never advice to
    /// anybody: the note shows the amount and nothing about why.
    ///
    /// Absent from a manifest every trade is drawn at full size, the town
    /// every earlier tape was lived in.
    #[serde(default)]
    pub stranger_size_pct: Option<u64>,
    /// **The share of a person's drawn trades that are with the town's
    /// anchor** (`RunConfig::anchor`): of the purchases a day draws, this
    /// share is from the anchor, and of the sales, this share is to it, in
    /// place of the person the draw named, and on credit where the town draws
    /// terms. What puts the cooperative on both sides of most of the town's
    /// trade, as one that sells its producers their inputs on terms and buys
    /// back what they make is. The anchor's own draws are what they are, and
    /// a trade with it is sized as any trade is, by the two households' bands
    /// and how well the two know each other.
    ///
    /// **The draws do not move**: whether a trade is the anchor's is drawn
    /// from a stream of its own (`streams::ANCHOR`), by day and person, after
    /// every other draw, so each person's stream is the one it was without
    /// it. Absent from a manifest it is zero: the town every earlier tape was
    /// lived in.
    #[serde(default)]
    pub anchor_ppm: u64,
    /// **The two directions of it, each a dial of its own**: of the purchases
    /// a day draws, the share from the anchor (a home buys from it), and of
    /// the sales, the share to it (a home sells to it). Either absent is
    /// `anchor_ppm`, so a configuration that names only that one draws both at
    /// its value, as every earlier one did; a town whose anchor sells inputs
    /// and buys little names them apart (`SocialConfig::buys_from_anchor`,
    /// `sells_to_anchor`).
    #[serde(default)]
    pub buys_from_anchor_ppm: Option<u64>,
    #[serde(default)]
    pub sells_to_anchor_ppm: Option<u64>,
    /// **A need two can meet**: of the purchases a day draws, the share that
    /// is one of the town's services, which the town's cash supplier
    /// (`Card::supplier`) supplies for cash and the anchor on edet. The
    /// home's note names both; recorded on edet with the anchor that day it
    /// is the anchor's sale, and otherwise the supplier's, paid in cash when
    /// the day ends (`World::settle_unrecorded`). Drawn after the anchor's
    /// two coins from the same stream, so they do not move; a purchase it
    /// makes a service is not the anchor's own. Where the town has goods and
    /// hours (`EconomyConfig::stock`) the anchor sells only what it holds, so
    /// a service recorded with it is an order it fills from a member's work or
    /// goods, the day after at the earliest (`world::orders`). Absent from a
    /// manifest it is zero: no town before had a supplier.
    #[serde(default)]
    pub services_ppm: u64,
    /// **What the services are, small and often or large and seldom**: of
    /// the services a day draws, the share each kind is and the band its
    /// amount is drawn in, before the household's `trade_pct`, the price
    /// index and how well the home knows the anchor size it as they size any
    /// purchase. Groceries and subscriptions are small and come often; a
    /// school or a holiday is large and comes seldom, and a home can move its
    /// small ones to edet first. With none, a service is drawn in the town's
    /// trade band like any purchase. Drawn after the three coins of the
    /// anchor's stream, so they do not move. The home's note names the kind.
    ///
    /// Absent from a manifest it is empty: every earlier town.
    #[serde(default)]
    pub service_kinds: Vec<ServiceKind>,
    /// **The anchor trades by its dials alone**: a home's purchase from it is
    /// a service, a home's sale to it is the home's work
    /// (`sells_to_anchor`), and nothing else. Without it the anchor drew its
    /// own customers and suppliers at the town's rate, and a home's own draw
    /// could name it as anybody else: probe 10's cooperative was handed
    /// sixteen sales it never asked for, offered every one on edet, and seven
    /// became IOUs worth half of all it let anybody owe, a home's 1,463 among
    /// them. The draws are made as before and dropped after, so no stream
    /// moves.
    ///
    /// Absent from a manifest it is off: every earlier town.
    #[serde(default)]
    pub anchor_by_dials: bool,
    /// **A home's sale to the anchor is the anchor's purchase to record**, as
    /// a sale somebody with no account draws to a member is
    /// (`EconomyConfig::show_town_sales`): it goes on the anchor's note as
    /// its own trade, and the seller's note says the anchor records it. What
    /// arrived as a request the cooperative mostly declined (members' work,
    /// 17 of 78 in probe 10) and what was on its own note it did (purchases
    /// from people with no account, 24 of 25); a member selling it work is
    /// now met the same way as a newcomer. Its line says how the purchase
    /// would be paid as it stands, as a request's does. **Left off edet or
    /// declined, such a purchase is not bought**: no cash of the anchor's
    /// moves and nothing is owed (`World::settle_unrecorded`,
    /// `World::settle_declined`), its cash being for its bills. Where the
    /// town has goods and hours (`EconomyConfig::stock`), its note also
    /// carries, each morning, its purchase from the member paired with each
    /// order waiting on it (`World::pair_orders`).
    ///
    /// Absent from a manifest it is off: every earlier town.
    #[serde(default)]
    pub anchor_records_purchases: bool,
}

/// One kind of service (`SocialConfig::service_kinds`): what the home's note
/// calls it, its share of the services drawn in parts per million (the
/// shares add up to a million), and the band its amount is drawn in.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServiceKind {
    pub name: String,
    pub share_ppm: u64,
    pub min_minor: u64,
    pub max_minor: u64,
    /// **Whether it is goods** (`EconomyConfig::stock`): groceries, firewood,
    /// furniture and books are goods a member's trade made, and the
    /// cooperative supplies them from its shelves, which keep; every other
    /// kind is a member's work, which the cooperative holds for the day it
    /// bought it and no longer (`world::stock`).
    ///
    /// Absent, it is work.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub goods: bool,
    /// **The trades that supply it** (`EconomyConfig::stock`): the cards of
    /// the members an order of it is paired with (`World::pair_orders`). A
    /// cleaning order goes to a cleaning company and not to the carpenter,
    /// who in probe 35 answered the cooperative that its trade was kitchens,
    /// doors and shelves. A goods kind names cards that work with goods.
    ///
    /// Absent, any member supplies it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trades: Vec<String>,
}

/// **How far a town that has never used a ledger trusts one.** Trust is the
/// person's to give, and a run cannot set it; what a run can do is tell the
/// person the truth about what the ledger has and has not yet done, and say
/// that being careful with an untried thing is ordinary. Pilot-3's members
/// lent to strangers at full size on the first day and 11 of 15 ended in
/// default; a town that had never seen edet pay out behaved as if it had.
///
/// Absent from a manifest both are off, which is the town every run before
/// this was lived in.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct TrustConfig {
    /// The note carries the ledger's record so far — accounts, contracts
    /// settled through it, defaults standing — and, beside each of the day's
    /// trades, how that counterparty has dealt with this person on edet: paid,
    /// defaulted, or never traded. What distrust rests on and what dissolves
    /// it, as facts, so the person can extend trust as fast as the evidence
    /// and no faster.
    #[serde(default)]
    pub evidence: bool,
    /// What everybody is told about the town says the ledger is new here and
    /// mostly untried — a fact, with no advice after it — and the card writer
    /// is told the same, so a newcomer's card can carry whatever a person
    /// actually feels towards a thing they have watched nobody use.
    #[serde(default)]
    pub wary: bool,
}

impl SocialConfig {
    /// The kind a roll below a million falls on, and its band.
    pub fn service_kind(&self, roll: u64) -> Option<(usize, &ServiceKind)> {
        let mut at = 0;
        self.service_kinds.iter().enumerate().find(|(_, k)| {
            at += k.share_ppm;
            roll < at
        })
    }

    pub fn degree_of(&self, card_name: &str) -> u32 {
        self.knows_by_card.get(card_name).copied().unwrap_or(self.knows_mean)
    }

    /// The share of a person's drawn purchases that are from the anchor.
    pub fn buys_from_anchor(&self) -> u64 {
        self.buys_from_anchor_ppm.unwrap_or(self.anchor_ppm)
    }

    /// The share of a person's drawn sales that are to the anchor.
    pub fn sells_to_anchor(&self) -> u64 {
        self.sells_to_anchor_ppm.unwrap_or(self.anchor_ppm)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KnowledgeConfig {
    /// What a paper-reader has read, relative to the repository. The paper's
    /// own sections are tens of thousands of tokens on every turn of every
    /// such person's life, so the default is the brief written from them;
    /// naming the sections instead is a configuration change and nothing else.
    #[serde(alias = "paper_sections", default)]
    pub paper_reading: Vec<String>,
    /// README headings a README-reader has read, each to the next heading of
    /// its own level.
    pub readme_headings: Vec<String>,
    /// The wallet's English copy a wallet user has seen, by top-level key of
    /// `ui/wallet/src/locales/en.json`. Everybody has seen it. `errors` is NOT among
    /// them by default and does not need to be: a refusal carries the wallet's
    /// sentence for its own code, on the turn it happens.
    pub wallet_namespaces: Vec<String>,
}

/// Who comes to the town after its first day, and how often.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Arrivals {
    /// How many come.
    pub count: u32,
    /// The days between one arrival and the next; the first comes this many
    /// days after the first day.
    pub every_ticks: u64,
}
