//! Finding, describing and rebuilding the people of a world.

use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::{Key, MemberId, Party};

use crate::acts::{Act, ActResult, Ask};
use crate::event::PersonRecord;
use crate::{fmt_minor, hex};

use super::{Person, World};

impl World {
    // -------------------------------------------------------------- lookup --
    pub fn person_of_party(&self, p: &Party) -> Option<usize> {
        match p {
            Party::Member(id) => {
                let i = self.seats.agent_of(*id);
                (i != usize::MAX).then_some(i)
            }
            Party::Key(k) => self.by_key.get(k).copied(),
        }
    }

    pub fn person_of_member(&self, id: MemberId) -> Option<usize> {
        self.person_of_party(&Party::Member(id))
    }

    /// **A party of a sale, as the other party is told it**: a member by its
    /// number, a key by the name the town has for its person.
    pub fn party_name(&self, p: &Party) -> String {
        match p {
            Party::Member(id) => format!("member {id}"),
            other => self
                .person_of_party(other)
                .map_or("a newcomer".to_string(), |i| self.name_of(i)),
        }
    }

    /// **A purchase as a member it names reads it**, as the wallet's request
    /// card says it to that member (`txSummary.ts`): to its buyer in the
    /// wallet's own words (`txkind.saleByYou`, `txkind.dueIn`), to its seller
    /// as "you sell to …", for how much, and when what is left owed falls
    /// due. The offer's own description is its opener's (`describe_ask`), and
    /// probe 31's cooperative, reading "member 5 sells to member 0" among its
    /// requests, took the IOU it would owe the seller for credit it would
    /// give. None for a member on neither side, for a reader with no account,
    /// whose key screen says which side it is on (`side_line`), and for a
    /// repayment in kind, which books nothing owed and is described as itself.
    ///
    /// **A sale that only nets is said as the seller paying the buyer back**
    /// (`tools::nets_entirely`), as the wallet's request card says it
    /// (`txSummary.ts`, `txkind.repayToYou` / `txkind.repayByYou`), whatever
    /// term it names: it moves no balance and books nothing. Read as a
    /// purchase with an IOU the buyer would owe, probe 32's cooperative
    /// declined a 32.42 that would only have paid down 149.62 its seller owed
    /// it, "before more repayment".
    pub fn sale_to_reader(&self, person: usize, tx: &Tx) -> Option<String> {
        let Tx::Sale { seller, buyer, amount, maturity_epochs, .. } = tx else { return None };
        let me = Party::Member(self.persons[person].member?);
        if *maturity_epochs == 0 {
            return None;
        }
        let name = |p: &Party| self.party_name(p);
        let minor = State::to_minor(*amount);
        let amount = fmt_minor(minor);
        let repays = match (seller, buyer) {
            (Party::Member(s), Party::Member(b)) => crate::tools::nets_entirely(self.st(), *s, *b, minor),
            _ => false,
        };
        const BOOKS_NOTHING: &str = "earliest due first; no negative debt moves and nothing is booked";
        if repays && *buyer == me {
            return Some(format!("{} pays down {amount} owed to you by selling to you, {BOOKS_NOTHING}", name(seller)));
        }
        if repays && *seller == me {
            return Some(format!("you pay down {amount} owed to {} by selling to them, {BOOKS_NOTHING}", name(buyer)));
        }
        if *buyer == me {
            let seller = name(seller);
            Some(format!(
                "you buy {amount} from {seller}; what {seller} owes you and your negative debt do not pay, you owe, \
                 due {maturity_epochs} days after signing"
            ))
        } else if *seller == me {
            Some(format!(
                "you sell to {} for {amount}: paid from their balance, then as far as the community covers them, the \
                 rest an IOU they owe you, due in {maturity_epochs} days",
                name(buyer)
            ))
        } else {
            None
        }
    }

    /// How a person appears to others: their member number if they have one,
    /// and their address.
    /// Whether this person is in the town today: from the first day, or from
    /// the day they came (`RunConfig::arrivals`).
    pub fn present(&self, person: usize) -> bool {
        self.persons.get(person).is_some_and(|p| p.joined_tick <= self.tick)
    }

    pub fn name_of(&self, person: usize) -> String {
        let p = &self.persons[person];
        match p.member {
            Some(id) => format!("member {id} ({})", p.address()),
            None => format!("{} (no account yet)", p.address()),
        }
    }

    /// Who a person means by a member number or an address.
    pub fn resolve(&self, who: &str) -> Option<usize> {
        let who = who.trim();
        if let Some(rest) = who.strip_prefix("0x") {
            let _ = rest;
            // Somebody who has not come to the town yet is nobody here.
            return self
                .persons
                .iter()
                .position(|p| p.address().eq_ignore_ascii_case(who))
                .filter(|&i| self.present(i));
        }
        let id: MemberId = who.trim_start_matches("member").trim().parse().ok()?;
        self.person_of_member(id)
    }

    pub fn record_of(&self, p: &Person) -> PersonRecord {
        PersonRecord {
            index: p.index,
            key: hex(&p.key),
            address: p.address(),
            founder: p.founder,
            anchor: p.anchor,
            supplier: p.supplier,
            member: p.member,
            card_name: p.card_name.clone(),
            card: p.card.clone(),
            tier: p.tier,
            joined_tick: p.joined_tick,
            introduced_by: p.introduced_by,
        }
    }
}

pub(super) fn person_from(p: &PersonRecord, key: Key) -> Person {
    Person {
        index: p.index,
        key,
        member: p.member,
        founder: p.founder,
        anchor: p.anchor,
        supplier: p.supplier,
        card_name: p.card_name.clone(),
        card: p.card.clone(),
        tier: p.tier,
        joined_tick: p.joined_tick,
        introduced_by: p.introduced_by,
        minted: 0,
        last_day: None,
        last_own_day: None,
        lived_own_day: false,
        wallet_since: None,
        retired: None,
        seen_seq: 0,
        news: Vec::new(),
        money: Default::default(),
    }
}

pub(super) fn same(got: &[ActResult], want: &[ActResult], tick: u64, person: usize) -> Result<(), String> {
    if got == want {
        return Ok(());
    }
    Err(format!("day {tick}, person {person}: replay came to {got:?}, the tape says {want:?}"))
}

pub(super) fn same_act(a: &Act, b: &Act) -> bool {
    serde_json::to_value(a).ok() == serde_json::to_value(b).ok()
}

/// A nonce no other act in the run shares: the day, the person, and which of
/// their acts it is.
pub fn nonce_for(tick: u64, person: usize, n: u64) -> String {
    let bytes = edet_state::root::value_digest(format!("civitas-nonce\n{tick}\n{person}\n{n}").as_bytes());
    hex(&bytes[..16])
}

/// The amount a sale names, for an instruction bounded by one. Every other
/// transaction answers none, and such an instruction accepts none of them: a
/// repayment says the seller delivered something to the signer, which a
/// device that never saw the delivery cannot confirm.
pub(super) fn tx_amount_minor(st: &State, tx: &Tx) -> Option<u64> {
    match tx {
        Tx::Sale { seller, buyer, amount, .. } if edet_state::repays(st, seller, buyer, *amount).is_some() => None,
        Tx::Sale { amount, .. } => Some(State::to_minor(*amount)),
        _ => None,
    }
}

/// What a description calls a person named by index, where no world is at
/// hand to give their address: the tape's own name for them.
pub(super) fn person_placeholder(i: usize) -> String {
    format!("person {i} (no account yet)")
}

pub fn describe_ask(ask: &Ask) -> String {
    use crate::acts::Side;
    let side = |s: &Side| match s {
        Side::Member(id) => format!("member {id}"),
        Side::Newcomer { .. } => "a newcomer".to_string(),
        Side::Person(i) => person_placeholder(*i),
    };
    match ask {
        Ask::Lend { creditor, debtor, amount_minor, term } => {
            format!("{} lends {} to {}, due in {term} days", side(creditor), fmt_minor(*amount_minor), side(debtor))
        }
        Ask::Sell { seller, buyer, amount_minor, term } => format!(
            "{} sells to {} for {}: paid from the buyer's balance, then as far as the community covers them, the \
             rest an IOU due in {term} days",
            side(seller),
            side(buyer),
            fmt_minor(*amount_minor)
        ),
        Ask::Repay { contract, amount_minor } => {
            format!(
                "repay {} to the creditor of contract {contract}, by a sale to them delivered in place of what is owed",
                fmt_minor(*amount_minor)
            )
        }
        Ask::Extend { contract, new_maturity_epoch } => {
            format!("extend contract {contract} to day {new_maturity_epoch}")
        }
        Ask::Declare { seed_minor } => format!("declare seed {}", fmt_minor(*seed_minor)),
        Ask::Exit => "leave the ledger".into(),
        Ask::Propose { proposal } => format!("propose {proposal:?}"),
        Ask::Assent { proposal } => format!("assent to proposal {proposal}"),
        Ask::ListBeneficiaries { entries } => format!("list beneficiaries {entries:?}"),
        Ask::RegisterGuardians { guardians, threshold, .. } => {
            format!("register guardians {guardians:?}, {threshold} needed")
        }
    }
}

pub fn describe_act(act: &Act) -> String {
    match act {
        Act::Offer { ask, .. } => format!("offer: {}", describe_ask(ask)),
        Act::Solo { ask } => describe_ask(ask),
        Act::Sign { digest } => format!("sign offer {}", &digest[..12.min(digest.len())]),
        Act::Decline { digest } => format!("decline offer {}", &digest[..12.min(digest.len())]),
        Act::PayCash { to, amount_minor, .. } => format!("pay person {to} {} in cash", fmt_minor(*amount_minor)),
        Act::Post { .. } => "post on the square".into(),
        Act::Message { to, .. } => format!("message person {to}"),
        Act::Diary { .. } => "write in the diary".into(),
        Act::SetInstruction { instruction } => format!("set instruction {instruction:?}"),
        Act::RevokeInstruction { id } => format!("revoke instruction {id}"),
    }
}
