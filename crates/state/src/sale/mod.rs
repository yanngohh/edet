//! **The purchase, and how negative debt moves.**
//!
//! A purchase of `δ` from seller to buyer pays the seller at once. In order:
//!
//! 1. **Netting.** What the seller owes the buyer, by IOU or as a carried
//!    piece (`carry`), extinguishes first, earliest due first: the buyer is
//!    paid in kind, and the stake is the buyer's on the seller, as every
//!    repayment's was.
//! 2. **The buyer's balance**, the part stamped last first, so a part keeps
//!    its stamp with whoever keeps it.
//! 3. **Cover, as far as the community covers the buyer**: a reservation on
//!    the pool for the cover `c`, the most of what is left the buyer's room
//!    carries, and the buyer's debt to the COMMUNITY grown by exactly `c`,
//!    falling due at the term the buyer signed; the seller is paid `c` in new
//!    negative debt stamped `Params::fade_epochs` from now. Cover is priced
//!    by nothing: what the two parties agreed is what the buyer owes and what
//!    the seller is paid.
//! 4. **An IOU** the seller holds on the buyer for whatever the community did
//!    not cover, due on the same date: the seller's own risk, and its own
//!    consent to take (the one consent a client cannot carry).
//!
//! What the seller receives pays down what the SELLER owes, to anybody,
//! earliest due first — the covered part of a debt to the community, then its
//! IOU part to its holder, who receives in turn — and only the rest is the
//! seller's balance. **A creditor never has to buy from its debtor to be
//! repaid**: whoever the debtor sells to pays them, which is the whole reason
//! this medium replaced a book of bilateral claims.
//!
//! **Only a balance pays a debt**, and that is conservation rather than a
//! rule: an IOU is not a balance, so a purchase on credit nobody covers pays
//! the seller nothing it could pay a debt with. A fresh key buying from an
//! indebted member leaves that member's debt exactly where it was.
//!
//! **Whoever pays stakes.** A receipt that pays down a member's debt stakes
//! that member from the PAYER, by the amount it paid down, capped by what the
//! payer may confer once its own payment has settled. In a book of bilateral
//! claims the payer was always the creditor who bought; here it is anybody
//! with a balance, and an accomplice passes on only what it holds, which is
//! the cut's own bound. A member who only sells owes nothing, so no receipt of
//! theirs pays anything down, and selling still earns no standing.

mod carry;
pub mod count;
mod cover;
mod netting;
mod receipts;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;

use crate::apply::{below_installment_floor, horizon};
use crate::errors::*;
use crate::state::State;
use crate::types::*;

pub(crate) use carry::carry;
#[cfg(test)]
use carry::{split_hold, takes};
use cover::repay;
pub(crate) use cover::{
    covered_after_release, hand_back, lapse, levy_legs, mirror_term, purchase, spend_stood, stake_relieved, Mode, Spec,
};
#[cfg(test)]
pub(crate) use cover::{Searches, SEARCHES};
pub(crate) use netting::{net_hop, nettable_rows};
use receipts::{drain, exited, obligations, receive, total, write_stakes, Earned, Trail};
pub(crate) use receipts::{spend_newest, spend_oldest, Parts};

/// Pay `parts` to `m` with no stake — an award — and let the negative debt run
/// on through every IOU it pays. A receiver that has exited is paid nothing:
/// the parts go to the reserve (`credit`). An award's buyer cannot have left
/// while its panel was open (`apply::exit`), so this is the guard, not a path.
pub(crate) fn pay_unstaked(state: &mut State, m: MemberId, parts: Parts) -> Res<()> {
    if exited(state, m) {
        state.recovered = state.recovered.saturating_add(total(&parts));
        return Ok(());
    }
    let mut queue = VecDeque::new();
    let mut earned = Earned::new();
    receive(state, m, parts, None, Trail::default(), None, &mut queue, &mut earned)?;
    drain(state, queue, &mut earned)?;
    write_stakes(state, earned)
}

/// **The supporter's split** of what a sale brings in: its own obligations
/// falling due within a third of the term first (`Params::direct_after_own_epochs`),
/// then each listed
/// beneficiary its share of the rest, the supporter what remains. A share
/// naming the buyer stays with the seller — a purchase does not pay its own
/// buyer — and the seller's rows owed to the buyer are not counted among its
/// own: the purchase nets them in kind before any negative debt moves.
///
/// **A share pays down what its beneficiary owes and nothing more.** It is
/// capped at the beneficiary's `debt_out`, which is exactly the rows its
/// receipt walks, so what the beneficiary does not owe stays with the
/// supporter. Handed over as negative debt, a share would stake nobody and
/// park the medium where nobody need spend it: negative debt is the other face
/// of what the community is owed, so a unit parked is a unit its debtors cannot
/// find to repay (`just swarm-producer`, `swarm-municipality`). A member who
/// stops takes nothing once it owes nothing and is carried again the day it
/// borrows, and nobody has to judge who has stopped; handing a member negative
/// debt is a purchase from it, which the supporter signs.
fn split(state: &State, seller: MemberId, buyer: MemberId, amount: u64) -> (u64, Vec<(MemberId, u64)>) {
    let Some(m) = state.members.get(&seller) else { return (amount, Vec::new()) };
    if m.beneficiaries.is_empty() {
        return (amount, Vec::new());
    }
    let near = horizon(state.epoch, state.params.direct_after_own_epochs());
    let own: u64 = obligations(state, seller)
        .into_iter()
        .map(|cid| &state.contracts[&cid])
        .filter(|c| c.maturity_epoch <= near && c.creditor != buyer)
        .map(|c| c.outstanding)
        .sum();
    let shared = amount.saturating_sub(own);
    let mut shares = Vec::new();
    let mut given: u64 = 0;
    for (&b, &w) in &m.beneficiaries {
        let Some(owes) = state.members.get(&b).map(|bm| bm.debt_out) else { continue };
        if b == buyer || b == seller {
            continue;
        }
        // A share is a fraction the listing admitted in (0, 1]; floored onto
        // the grid by one IEEE multiplication every replica performs alike.
        let a = ((shared as f64) * w).floor().max(0.0) as u64;
        let a = a.min(owes).min(shared - given);
        if a > 0 {
            shares.push((b, a));
            given += a;
        }
    }
    (amount - given, shares)
}

/// **Is this sale a repayment?** Decided by the ledger, never by a flag.
///
/// A sale is a repayment when both parties hold accounts and the whole amount
/// nets against what the seller owes the buyer BY IOU or as a carried piece,
/// walked exactly as `net_mutual` walks it: every row it reaches but the last
/// closes, the last takes at least its installment floor, and nothing at or
/// below dust is left over. Such a sale moves no balance, books nothing and seats nobody,
/// whatever term it names.
///
/// **Why it is free.** Paying back in kind must stay open to two parties with
/// no allowance between them: the shopkeeper who only sells has none, and a
/// debtor in default has none. A zero on the schedule must destroy its own
/// precondition, and this does: it only lowers rows bonded when they were
/// booked, and the installment floor bounds how often.
pub fn repays(state: &State, seller: &Party, buyer: &Party, amount: f64) -> Option<(MemberId, MemberId)> {
    let member_of = |p: &Party| match p {
        Party::Member(id) => state.members.contains_key(id).then_some(*id),
        Party::Key(k) => state.member_of_key(k),
    };
    let (s, b) = (member_of(seller)?, member_of(buyer)?);
    if s == b || !amount.is_finite() || amount <= 0.0 || !State::amount_representable(amount) {
        return None;
    }
    let dust = state.params.dust_minor();
    let mut left = State::to_minor(amount);
    if left <= dust {
        return None;
    }
    for cid in nettable_rows(state, s, b) {
        if left <= dust {
            return None;
        }
        let c = &state.contracts[&cid];
        let owed = in_kind_part(state, c);
        let take = left.min(owed);
        if take < owed && below_installment_floor(c, take) {
            return None;
        }
        left -= take;
        if left == 0 {
            return Some((s, b));
        }
    }
    None
}

/// **Is this sale a payment that only pays debts down?** Free, like a
/// repayment in kind, for the same reason: paying what one owes must stay open
/// to two parties with no allowance between them.
///
/// It is when both parties hold accounts, the seller directs nothing, the sale
/// books nothing — what it does not net the buyer pays from its balance — and
/// every unit the seller receives pays down what the seller owes, earliest due
/// first, the row it stops on taking at least its installment floor. Such a
/// sale shrinks two things and grows none: the buyer's balance and the
/// seller's debt, which is its own precondition destroyed, and the floor
/// bounds how often one row can be reached. `repays` is the part of it that
/// moves no balance.
pub fn pays_down(state: &State, seller: &Party, buyer: &Party, amount: f64) -> Option<(MemberId, MemberId)> {
    let member_of = |p: &Party| match p {
        Party::Member(id) => state.members.contains_key(id).then_some(*id),
        Party::Key(k) => state.member_of_key(k),
    };
    let (s, b) = (member_of(seller)?, member_of(buyer)?);
    if s == b || !amount.is_finite() || amount <= 0.0 || !State::amount_representable(amount) {
        return None;
    }
    if state.members.get(&s).is_some_and(|m| !m.beneficiaries.is_empty()) {
        return None;
    }
    // Dust included: a cent owed to the community is a cent of somebody's
    // balance and is never forgiven, so paying it must stay possible. The
    // installment floor below still bounds how often one row is reached.
    let amount = State::to_minor(amount);
    if amount == 0 {
        return None;
    }
    // What each of the seller's rows still owes, after the netting takes the
    // creditor parts owed to the buyer, earliest due first.
    let mut rows: Vec<(u64, ContractId, u64)> = obligations(state, s)
        .into_iter()
        .map(|cid| {
            let c = &state.contracts[&cid];
            (c.maturity_epoch, cid, c.outstanding)
        })
        .collect();
    let mut left = amount;
    for cid in nettable_rows(state, s, b) {
        if left == 0 {
            break;
        }
        let owed = in_kind_part(state, &state.contracts[&cid]);
        let take = left.min(owed);
        // The netting half takes the floor too: a free partial netting below
        // it is the one-minor-unit write the floor exists to price.
        if take < owed && below_installment_floor(&state.contracts[&cid], take) {
            return None;
        }
        if let Some(r) = rows.iter_mut().find(|r| r.1 == cid) {
            r.2 -= take;
        }
        left -= take;
    }
    if left > state.members.get(&b)?.pos {
        return None;
    }
    for (_, cid, owed) in rows {
        if left == 0 {
            return Some((s, b));
        }
        if owed == 0 {
            continue;
        }
        let take = left.min(owed);
        if take < owed && below_installment_floor(&state.contracts[&cid], take) {
            return None;
        }
        left -= take;
    }
    (left == 0).then_some((s, b))
}

/// **What a creditor may be paid in kind on a row**: its creditor part, less
/// the leg it still owes for it. A seed member holds its defaulter's piece
/// beside a leg it owes for the same loss — to the community for a term, then
/// back to the levy once the levy has lent it (`levy_legs`) — and while the
/// leg stands, whomever it is owed to, the piece may be netted in kind only
/// above it: what the seed member paid itself. Netted whole, with nothing
/// delivered, a seed member's own key would hand the seed back while the leg
/// stood unpaid (`a_seed_members_own_key_cannot_ride_the_float`). A receipt of
/// the defaulter's pays the whole piece as any payment does; only the three
/// in-kind paths read this: a purchase's netting, a repayment, a ring.
pub fn in_kind_part(state: &State, c: &Contract) -> u64 {
    let part = c.creditor_part();
    if part == 0 {
        return 0;
    }
    let live = |x: &Contract| x.outstanding > 0 && matches!(x.status, ContractStatus::Active | ContractStatus::Expired);
    let owed: u64 = state
        .members
        .get(&c.creditor)
        .map(|m| {
            m.legs
                .iter()
                .filter(|&&(_, piece)| piece == c.id)
                .filter_map(|&(leg, _)| state.contracts.get(&leg))
                .filter(|l| live(l))
                .map(|l| l.outstanding)
                .fold(0u64, u64::saturating_add)
        })
        .unwrap_or(0);
    part.saturating_sub(owed)
}

/// **The purchase.** See the module note for the order; this is where it is
/// kept. `offline` is what a purchase made with no node answering carries
/// (`count`), and `not_after` the end of the envelope's window, which its
/// terms bound.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sale(
    state: &mut State,
    seller: Party,
    buyer: Party,
    amount: f64,
    maturity_epochs: u64,
    arb: Option<ArbTermsWire>,
    offline: Option<OfflineTerms>,
    not_after: u64,
    signers: &[Key],
    sponsor: Option<crate::apply::Sponsor>,
) -> Res<()> {
    let repaid = if arb.is_none() { repays(state, &seller, &buyer, amount) } else { None };
    // A payment that only pays debts down may be dust-sized: the one cent
    // left owed to the community is paid this way.
    let pays_a_debt = repaid.is_none() && arb.is_none() && pays_down(state, &seller, &buyer, amount).is_some();
    let minor = ((amount > state.params.dust || pays_a_debt) && State::amount_representable(amount))
        .then(|| State::to_minor(amount));
    let spec = Spec {
        seller,
        buyer,
        amount: minor,
        maturity_epochs,
        arb,
        pays_a_debt,
        mode: Mode::Ordinary,
        offline,
        not_after,
    };
    if let Some((s, b)) = repaid {
        return repay(state, s, b, amount, &spec, signers);
    }
    purchase(state, spec, signers, sponsor).map(|_| ())
}
