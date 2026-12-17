//! How people come to the ledger: the adoption count, what each door into it did, and the book that tells the
//! doors apart.

use serde_json::{json, Value};

use edet_state::state::State;

use crate::acts::Act;
use crate::world::World;

/// **Adoption is what a member did with a trade the note brought them
/// against somebody with no account**, never the member count. Pilot-6 read
/// "42 members": eight from the first day and thirty-four strangers that
/// `new` had minted, while 655 trade lines named one of the town's own
/// account-less people and not one of them was ever seated. A line is counted
/// on a member's own day in a tick (`World::own_day`), from the draws its note
/// showed; what became of it is read off the same tick's acts.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Adoption {
    /// Trade lines a member's note carried naming a person with no account.
    pub outsider_lines: u64,
    /// Of those, offered to that person on the ledger the same day.
    pub offered_to_them: u64,
    /// Of those, paid for in cash the same day: the trade done off the
    /// ledger. Never a ledger debt, which no cash pays. Where the town settles
    /// a day's trades itself (`EconomyConfig::settle_unrecorded`) that is the
    /// buyer paying the seller when the day ends; on an older tape it is a
    /// payment by hand by either side, which counted sellers paying their own
    /// customers as settled.
    pub settled_in_cash: u64,
    pub unanswered: u64,
    /// Offers that minted a stranger instead of naming anybody the town had.
    pub strangers_minted: u64,
    pub seated_from_the_town: u64,
    pub seated_minted: u64,
    /// People who came to the town after its first day (`RunConfig::arrivals`)
    /// and were there by the end, and how many of them were seated.
    pub arrived: u64,
    pub seated_arrived: u64,
    pub doors: Doors,
}

impl Adoption {
    pub fn line(&self) -> String {
        format!(
            "adoption: {} trade line(s) named somebody with no account, {} offered to them on the ledger, {} settled in cash, {} unanswered; {} stranger(s) minted; seated {} from the town and {} minted{}",
            self.outsider_lines,
            self.offered_to_them,
            self.settled_in_cash,
            self.unanswered,
            self.strangers_minted,
            self.seated_from_the_town,
            self.seated_minted,
            match self.arrived {
                0 => String::new(),
                n => format!("; {n} came to the town after its first day, {} of them seated", self.seated_arrived),
            }
        )
    }
}

/// **What each door into the ledger did**, per offer naming somebody with no
/// account, and seated by which: the SELLER door, a member buying from them,
/// split by whether the buyer's own balance and cover paid all of it
/// (`seller_funded`) or left the newcomer an IOU for the rest
/// (`seller_iou`); and the BUYER door, a member selling them their first
/// purchase on its own standing. The split is the buyer's exact figures as
/// the day that opened the offer closed.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Doors {
    pub seller_funded: Door,
    pub seller_iou: Door,
    pub buyer: Door,
}

/// One door's offers and what came of them. An offer neither signed,
/// refused, declined nor withdrawn is still open, or lapsed.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Door {
    pub offers: u64,
    /// The newcomer's signature completed it and the ledger applied it.
    pub signed: u64,
    /// The newcomer signed and the ledger refused it.
    pub refused: u64,
    /// The newcomer declined it.
    pub declined: u64,
    /// The member that opened it withdrew it.
    pub withdrawn: u64,
    /// Of the signed, those that seated somebody.
    pub seated: u64,
}

impl Door {
    fn line(&self, name: &str) -> String {
        let answered = self.signed + self.refused + self.declined + self.withdrawn;
        format!(
            "{name}: {} offered, {} signed ({} seated), {} declined, {} refused, {} withdrawn, {} open or lapsed",
            self.offers,
            self.signed,
            self.seated,
            self.declined,
            self.refused,
            self.withdrawn,
            self.offers.saturating_sub(answered)
        )
    }
}

impl Doors {
    pub fn line(&self) -> String {
        format!(
            "doors: {}; {}; {}",
            self.seller_funded.line("seller door, funded"),
            self.seller_iou.line("seller door, an IOU past the buyer's balance and cover"),
            self.buyer.line("buyer door")
        )
    }

    fn door(&mut self, which: Which) -> &mut Door {
        match which {
            Which::SellerFunded => &mut self.seller_funded,
            Which::SellerIou => &mut self.seller_iou,
            Which::Buyer => &mut self.buyer,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Which {
    SellerFunded,
    SellerIou,
    Buyer,
}

/// Which door an offer is, if it names somebody with no account: who of the
/// two sides has none, and on the seller door whether the buyer pays all of
/// it. A lend is a sale from its creditor to its debtor.
pub(super) fn door_of(w: &World, ask: &crate::acts::Ask) -> Option<Which> {
    use crate::acts::{Ask, Side};
    let (seller, buyer, amount, term) = match ask {
        Ask::Sell { seller, buyer, amount_minor, term } => (*seller, *buyer, *amount_minor, *term),
        Ask::Lend { creditor, debtor, amount_minor, term } => (*creditor, *debtor, *amount_minor, *term),
        _ => return None,
    };
    let st = w.st();
    match (seller, buyer) {
        (Side::Member(_), Side::Member(_)) => None,
        (Side::Member(_), _) => Some(Which::Buyer),
        (_, Side::Member(b)) => {
            let exact = |id: u64, field: &str| {
                edet_view::disclose::member(st, id, Some(id))
                    .get(field)
                    .and_then(Value::as_f64)
                    .map_or(0, State::to_minor)
            };
            Some(match crate::tools::split(st, None, Some(b), amount, term, &exact).iou {
                0 => Which::SellerFunded,
                _ => Which::SellerIou,
            })
        }
        _ => None,
    }
}

/// The offers through a door still waiting, by digest, with the door and
/// who opened them, so what a later day does to one is counted against it.
#[derive(Default)]
pub(super) struct DoorBook {
    open: std::collections::BTreeMap<String, (Which, usize)>,
}

impl DoorBook {
    pub(super) fn act(&mut self, w: &World, person: usize, act: &Act, r: &crate::acts::ActResult, doors: &mut Doors) {
        use crate::acts::ActResult;
        match (act, r) {
            (Act::Offer { ask, .. }, ActResult::Opened { digest }) => {
                if let Some(which) = door_of(w, ask) {
                    doors.door(which).offers += 1;
                    self.open.insert(digest.clone(), (which, person));
                }
            }
            (Act::Sign { digest }, ActResult::Applied { seated, .. }) => {
                if let Some((which, _)) = self.open.remove(digest) {
                    let d = doors.door(which);
                    d.signed += 1;
                    d.seated += u64::from(!seated.is_empty());
                }
            }
            (Act::Sign { digest }, ActResult::Refused { .. }) => {
                if let Some((which, _)) = self.open.remove(digest) {
                    doors.door(which).refused += 1;
                }
            }
            (Act::Decline { digest }, ActResult::Declined { .. }) => {
                if let Some((which, opener)) = self.open.remove(digest) {
                    match opener == person {
                        true => doors.door(which).withdrawn += 1,
                        false => doors.door(which).declined += 1,
                    }
                }
            }
            _ => {}
        }
    }
}

/// What a tick's opening dealt everybody: the draws their notes will carry.
pub(super) fn draws_at(w: &World) -> Vec<Value> {
    w.persons
        .iter()
        .filter(|p| p.money.buy_from.is_some() || p.money.sell_to.is_some())
        .map(|p| json!({ "person": p.index, "buy_from": p.money.buy_from, "sell_to": p.money.sell_to }))
        .collect()
}
