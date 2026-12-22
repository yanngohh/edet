//! How each applied sale was paid, read off the ledger at its own transition, and how its parties are told.

use std::collections::BTreeMap;

use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::{ContractId, ContractStatus, MemberId, Owed, Party};

use crate::fmt_minor;

use super::{Sale, World};

/// What the ledger held, as a sale's transition began, that the four parts
/// are read against.
pub(super) struct Before {
    seller: Party,
    buyer: Party,
    amount: u64,
    /// What the seller owed the buyer in kind (`edet_state::in_kind_part`),
    /// its IOUs and carried pieces: what the purchase nets first.
    in_kind: u64,
    /// The seller's tally of this term (`State::sold_minor`).
    sold: u64,
    /// What the seller owed on each of its rows.
    owed: BTreeMap<ContractId, u64>,
    next_contract: ContractId,
    /// What each member the seller's listing names owed (`Member.debt_out`),
    /// the buyer and the seller aside: what its support may pay down.
    supported: BTreeMap<MemberId, u64>,
}

fn member_of(st: &State, p: &Party) -> Option<MemberId> {
    match p {
        Party::Member(id) => st.members.contains_key(id).then_some(*id),
        Party::Key(k) => st.member_of_key(k),
    }
}

impl World {
    /// The ledger as a sale's transition begins; `None` for any other
    /// transaction.
    pub(super) fn sale_before(&self, tx: &Tx) -> Option<Before> {
        let Tx::Sale { seller, buyer, amount, .. } = tx else { return None };
        let st = self.st();
        let (s, b) = (member_of(st, seller), member_of(st, buyer));
        let live = |c: &&edet_state::shared::Shared<edet_state::types::Contract>| {
            matches!(c.status, ContractStatus::Active | ContractStatus::Expired)
        };
        let in_kind = match (s, b) {
            (Some(s), Some(b)) => st
                .contracts
                .values()
                .filter(|c| c.debtor == s && c.creditor == b)
                .filter(live)
                .map(|c| edet_state::in_kind_part(st, c))
                .sum(),
            _ => 0,
        };
        let owed = match s {
            Some(s) => st
                .contracts
                .values()
                .filter(|c| c.debtor == s && c.outstanding > 0)
                .filter(live)
                .map(|c| (c.id, c.outstanding))
                .collect(),
            None => BTreeMap::new(),
        };
        let supported = s
            .and_then(|s| st.members.get(&s))
            .map(|m| {
                m.beneficiaries
                    .keys()
                    .filter(|&&x| Some(x) != s && Some(x) != b)
                    .filter_map(|x| st.members.get(x).map(|bm| (*x, bm.debt_out)))
                    .collect()
            })
            .unwrap_or_default();
        Some(Before {
            seller: *seller,
            buyer: *buyer,
            amount: State::to_minor(*amount),
            in_kind,
            sold: s.map_or(0, |s| st.sold_minor(s).1),
            owed,
            next_contract: st.next_contract,
            supported,
        })
    }

    /// **How the sale `before` began was paid**, read off the ledger as its
    /// transition left it, never off a later close and never by this crate's
    /// reading of a split (`tools::split`): the netting, what the seller owed
    /// the buyer in kind up to the price; the buyer's balance, what the
    /// seller's tally counts (`Member.sold`: the price less the netting) less
    /// what the row booked; and the cover and the IOU, the row as it was
    /// booked (`Contract.original`, `Contract.uncovered`). The four add up to
    /// the price, but for a remainder at dust that books nothing, which the
    /// seller forgoes. Beside them, what the transition paid down of what the
    /// seller owed, row by row, and of what each member the seller's support
    /// lists owes (`Member.beneficiaries`): the drop in what they owe across
    /// the transition, which nothing told anybody of while probe 20's
    /// cooperative sent 98% of its sales that way.
    pub(super) fn sale_after(&self, before: Before, tx_id: String) -> Option<Sale> {
        let st = self.st();
        let (s, b) = (member_of(st, &before.seller)?, member_of(st, &before.buyer)?);
        let written: Vec<&edet_state::types::Contract> = (before.next_contract..st.next_contract)
            .filter_map(|id| st.contracts.get(&id).map(|c| &**c))
            .collect();
        let booked = written
            .iter()
            .find(|c| c.owed == Owed::Purchase && c.debtor == b && c.creditor == s);
        let r = booked.map_or(0, |c| c.original);
        let counted = st.sold_minor(s).1.saturating_sub(before.sold);
        let netted = before.in_kind.min(before.amount);
        let (covered, iou) = booked.map_or((0, 0), |c| (c.original - c.uncovered.min(c.original), c.uncovered));
        let balance = counted.saturating_sub(r);
        debug_assert!(
            booked.is_none() || netted + counted == before.amount,
            "the netting read {netted} and the seller's tally {counted} of a booked sale of {}",
            before.amount
        );
        debug_assert!(
            before.amount.saturating_sub(netted + balance + covered + iou) <= st.params.dust_minor(),
            "a sale of {} read as {netted} netted, {balance} from the balance, {covered} covered, {iou} owed",
            before.amount
        );
        let paid_down = before
            .owed
            .iter()
            .map(|(&id, &was)| (id, was.saturating_sub(st.contracts.get(&id).map_or(0, |c| c.outstanding))))
            .filter(|&(_, paid)| paid > 0)
            .collect();
        let supported = before
            .supported
            .iter()
            .filter_map(|(&m, &was)| {
                let now = st.members.get(&m).map_or(was, |x| x.debt_out);
                let person = self.person_of_member(m)?;
                (was > now).then_some((person, was - now))
            })
            .collect();
        Some(Sale {
            tx_id,
            seller: self.person_of_member(s)?,
            buyer: self.person_of_member(b)?,
            amount: before.amount,
            netted,
            balance,
            covered,
            iou,
            contract: written.first().map(|c| c.id),
            paid_down,
            supported,
            bill: None,
        })
    }

    /// **What a sale's parties are told it did**, when it is applied: how it
    /// was paid, part by part, and what of the seller's own debts it paid
    /// down, row by row — or that it paid down nothing the seller still
    /// owes — and what it paid down of what the seller's support lists. A sale to the holder of the seller's IOU nets that IOU first, and
    /// a debt to the community due sooner is paid only by what is left of
    /// the price in negative debt: the line says which happened.
    pub fn paid_line(&self, s: &Sale) -> String {
        let (seller, buyer) = (self.name_of(s.seller), self.name_of(s.buyer));
        let mut parts = Vec::new();
        if s.netted > 0 {
            parts.push(format!("{} netted against what {seller} owed {buyer} in kind", fmt_minor(s.netted)));
        }
        if s.balance > 0 {
            parts.push(format!("{} from {buyer}'s balance", fmt_minor(s.balance)));
        }
        if s.covered > 0 {
            parts.push(format!("{} covered by the community", fmt_minor(s.covered)));
        }
        if s.iou > 0 {
            parts.push(format!("{} as an IOU {buyer} owes {seller}", fmt_minor(s.iou)));
        }
        let mut out = match parts.is_empty() {
            true => String::new(),
            false => format!("How it was paid: {}.", parts.join(", ")),
        };
        let still_owes = self.persons[s.seller].member.is_some_and(|m| {
            self.st().contracts.values().any(|c| {
                c.debtor == m
                    && c.outstanding > 0
                    && matches!(c.status, ContractStatus::Active | ContractStatus::Expired)
            })
        });
        let rows: Vec<String> = s
            .paid_down
            .iter()
            .map(|&(id, paid)| format!("contract {id} by {}", fmt_minor(paid)))
            .collect();
        match (rows.is_empty(), still_owes) {
            (false, _) => out.push_str(&format!(" Of what {seller} owed, it paid down {}.", rows.join(", "))),
            (true, true) => out.push_str(&format!(" It paid down nothing of what {seller} owes.")),
            (true, false) => {}
        }
        if !s.supported.is_empty() {
            let shares: Vec<String> = s
                .supported
                .iter()
                .map(|&(p, a)| format!("what {} owes by {}", self.name_of(p), fmt_minor(a)))
                .collect();
            out.push_str(&format!(" As {seller}'s support lists them, it paid down {}.", shares.join(", ")));
        }
        out.trim_start().to_string()
    }
}
