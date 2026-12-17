//! Netting: the IOUs a seller owes a buyer that a purchase extinguishes in
//! kind, and the hop of a ring that discharges the same way.

use crate::apply::{discharge_credit, member_mut, rehold_public};
use crate::errors::*;
use crate::state::State;
use crate::types::*;

use super::in_kind_part;
use super::receipts::{close_if_paid, owed_by, Earned};

/// What a sale from `seller` to `buyer` nets, in the order it nets them: the
/// seller's rows owing the buyer something as their CREDITOR, due earliest
/// first. A debt to the community is not the buyer's to net, nor the part of
/// a piece its holder still owes a leg for (`in_kind_part`). A creditor's
/// part of one minor unit nets like any other: netting pays an exact amount
/// and forgives nothing, so dust matters only where a row is closed.
pub(crate) fn nettable_rows(state: &State, seller: MemberId, buyer: MemberId) -> Vec<ContractId> {
    let mut rows: Vec<(u64, ContractId)> = owed_by(state, seller)
        .filter(|c| {
            matches!(c.status, ContractStatus::Active | ContractStatus::Expired)
                && c.debtor == seller
                && c.creditor == buyer
                && in_kind_part(state, c) > 0
        })
        .map(|c| (c.maturity_epoch, c.id))
        .collect();
    rows.sort_unstable();
    rows.into_iter().map(|(_, id)| id).collect()
}

/// Net the seller's IOUs toward the buyer, earliest due first, up to
/// `budget`. Returns what was extinguished. `earned` collects the buyer's
/// stake on the seller where the netting is part of a larger payment, written
/// with that payment's other stakes. `stake` says each row is staked at once
/// on its own cumulative repayment, as a repayment alone does, and is true
/// only where the creditor signed the act.
pub(super) fn net_mutual(
    state: &mut State,
    budget: u64,
    candidates: &[ContractId],
    mut earned: Option<&mut Earned>,
    stake: bool,
) -> Res<u64> {
    let mut netted: u64 = 0;
    for &cid in candidates {
        let left = budget.saturating_sub(netted);
        if left == 0 {
            break;
        }
        let take = discharge_hop_inner(state, cid, left, stake)?;
        // Paid in kind to its holder, an IOU stakes on its CUMULATIVE
        // repayment, as a repayment does alone: two halves of 1,000 are
        // 1,000 of evidence, whichever act carried the second half.
        if let (Some(e), Some(c)) = (earned.as_deref_mut(), state.contracts.get(&cid)) {
            if take > 0 {
                e.push((c.creditor, c.debtor, c.original.saturating_sub(c.outstanding)));
            }
        }
        netted += take;
    }
    Ok(netted)
}

/// **One hop of a ring of defaults, netted with no signature**: paid in kind as
/// a sale's netting pays it, and staking nobody — no creditor on the ring
/// signed the netting, and a stake is only placed by a transition its payer
/// signed.
pub(crate) fn net_hop(state: &mut State, cid: ContractId, want: u64) -> Res<u64> {
    discharge_hop_inner(state, cid, want, false)
}

/// **One IOU paid in kind by its own debtor to its own creditor**: a sale's
/// netting, and a ring of defaults netted at the boundary. The creditor's part
/// moves, the hold follows it down (`rehold`) and then, where `stake` says the
/// creditor signed, the creditor's stake is written on the residual the
/// payment left, reading the row's cumulative repayment as every discharge
/// does. Returns what was taken.
fn discharge_hop_inner(state: &mut State, cid: ContractId, want: u64, stake: bool) -> Res<u64> {
    let c = state.contracts.get(&cid).ok_or(Error(ET_CTR_UNKNOWN))?.clone();
    let take = want.min(in_kind_part(state, &c));
    if take == 0 {
        return Ok(0);
    }
    state.contracts.get_mut(&cid).ok_or(Error(ET_CTR_UNKNOWN))?.pay_creditor(take);
    let cleared = close_if_paid(state, cid, c.outstanding)?;
    let rep = &mut member_mut(state, c.debtor)?.rep;
    rep.d_out_minor = rep.d_out_minor.saturating_add(take);
    rehold_public(state, cid)?;
    if stake {
        discharge_credit(state, c.debtor, c.creditor, c.original.saturating_sub(c.outstanding - cleared))?;
    }
    Ok(take)
}
