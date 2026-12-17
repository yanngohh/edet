//! The persona cards a run deals from: the `Card` file format and its loaders, the honest archetype's card,
//! and how newcomers are given theirs.

use serde::{Deserialize, Serialize};

use super::RunConfig;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewcomerCards {
    #[default]
    Written,
    Deck,
}

/// The honest archetype's rule, written as a life: trades at the rate and size
/// `honest::Params` trades at, over its terms, lends as often as it borrows,
/// repays by a sale to the creditor on the due day — now and then an ordinary
/// sale, which nets before it books (`net_by_sale`) — and so before the sweep
/// can expire anything, applies the wallet's acceptance thresholds and
/// carries a cold start half the time. The deliberate
/// malformation the strategy draws for the corpus's sake is not in it, and
/// neither is any caution the archetype does not have: a control that trades
/// more carefully than `honest::Params` is a different control.
///
/// **Who it gives credit to is who it knows.** Credit goes to people it knows
/// and cash to strangers; a cold start it knows and trusts is a yes, one it
/// only knows is the archetype's even chance, and a stranger with no history
/// is seldom given credit and seldom invited. Inviting is what a member does
/// for somebody it knows: the newcomer's first purchase is covered by the
/// inviter's standing as far as it reaches, and if they do not pay the
/// inviter owes that part and the newcomer owes the inviter. A seed member
/// whose covered debtor defaults has two terms to make its share good by selling
/// before the reserve and the holders lend it the rest, owed back by selling.
pub const HONEST_CARD: &str = "You run a small workshop and trade with the people around you. \
In an ordinary week you make a deal or two on credit, usually around a hundred, sometimes half that, \
sometimes half again as much, most often due in a month and now and then in two or three. You extend \
credit about as often as you take it, and almost always with people you know; with a stranger you deal in \
cash. You pay everything you owe by the day it falls due, by selling the person you owe something they take \
in its place: repay records it, and once in a while you record it as an ordinary sale to them instead, which \
the ledger nets against what you owe first. When somebody asks you for credit you look at how it would be paid: \
what the community covers pays you at once and is not yours to lose, so you agree to a purchase it covers whole; \
for a part it would leave you as an IOU you look at what your wallet says about them: if their risk reads below \
0.40 you agree, above 0.80 you refuse, and in between you use your judgement. When a person with no history at all asks, you say yes if you know and trust them, about half the \
time if you only know them, and seldom if they are a stranger. When someone you know wants in, invite them: \
their first purchase is covered by your standing, and if they do not pay you owe it and they owe you. You \
rarely invite a stranger. If you hold a seed and somebody it covers defaults, you have two terms to make your \
share good by selling; after them the community's reserve and its members' negative debt lend you the rest, and \
you owe it back to them, paid by what you sell first.";

/// A persona card as `personas/cards.json` holds it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Card {
    pub name: String,
    pub card: String,
    /// The town's anchor (`RunConfig::anchor`): seated once, as a founder,
    /// and never dealt to anybody else. At most one card in a deck is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub anchor: bool,
    /// The town's cash supplier: present from the first day with no account,
    /// never dealt to anybody else, owed the administration's share of every
    /// home's bills (`EconomyConfig::bills_to_anchor_ppm`) and the cash for
    /// the town's services a home does not record with the anchor
    /// (`SocialConfig::services_ppm`). At most one card in a deck is, and
    /// never the anchor's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supplier: bool,
}

/// Every card in the file, the anchor's and the supplier's included. A deck
/// holds at least one card that is neither, at most one anchor's and at most
/// one supplier's, and no card that is both.
pub fn load_cards(cfg: &RunConfig) -> Result<Vec<Card>, String> {
    let path = cfg.path(&cfg.cards_path);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let cards: Vec<Card> = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if cards.iter().all(|c| c.anchor || c.supplier) {
        return Err(format!("{}: no cards to deal", path.display()));
    }
    if cards.iter().filter(|c| c.anchor).count() > 1 {
        return Err(format!("{}: more than one anchor card", path.display()));
    }
    if cards.iter().filter(|c| c.supplier).count() > 1 {
        return Err(format!("{}: more than one supplier card", path.display()));
    }
    if cards.iter().any(|c| c.anchor && c.supplier) {
        return Err(format!("{}: a card is both the anchor and the supplier", path.display()));
    }
    Ok(cards)
}

/// The cards a person is dealt from, on the first day and after: every card
/// but the anchor's and the supplier's.
pub fn deck(cards: &[Card]) -> Vec<Card> {
    cards.iter().filter(|c| !c.anchor && !c.supplier).cloned().collect()
}

/// The card the town's cash supplier plays, where the deck holds one.
pub fn supplier_card(cards: &[Card]) -> Option<&Card> {
    cards.iter().find(|c| c.supplier)
}

/// The card the town's anchor plays, when the run asks for one and the deck
/// holds it.
pub fn anchor_card<'a>(cfg: &RunConfig, cards: &'a [Card]) -> Option<&'a Card> {
    cards.iter().find(|c| cfg.anchor && c.anchor)
}
