//! Where an epoch begins, and whose clock ends it.
//!
//! A block's time is its proposer's clock, and an honest validator votes for
//! one up to `MAX_FUTURE_SKEW_SECS` ahead of its own. The block that crosses a
//! boundary runs the sweep that marks the day's matured obligations in
//! default, so were epoch N to begin at `N × EPOCH_SECS`, a proposer running
//! fast by the whole skew would end the day ten minutes before midnight, and a
//! settlement both parties signed before it would reach a row already expired.
//! An epoch begins at least the skew later (`epoch_at`, `EPOCH_OFFSET_SECS`), so the proposer's discretion
//! over the boundary is spent after midnight.

mod common;

use common::{key, Chain};
use edet_kernel::constants::{epoch_start, EPOCH_SECS};

/// The node's `MAX_FUTURE_SKEW_SECS` (`crates/node/src/block.rs`), which the
/// state crate cannot name; the node asserts it at most `EPOCH_OFFSET_SECS`.
const MAX_FUTURE_SKEW_SECS: u64 = 600;
use edet_state::tx::Tx;
use edet_state::types::*;

/// A backed debtor owing a backed creditor 300.00, covered, maturing at the
/// epoch returned.
fn matured_claim() -> (Chain, ContractId, u64) {
    let mut c = Chain::founded(1, 2);
    let (u, cr, d) = (0, 1, 2);
    c.back(u, cr, 500.0);
    c.back(u, d, 500.0);
    let cid = c.lend(cr, d, 300.0);
    let due = c.st.contracts[&cid].maturity_epoch;
    assert!(c.st.contracts[&cid].covered, "the fixture is the case where a default costs the community");
    c.goto(due);
    (c, cid, due)
}

/// **The probe.** Both parties sign the settlement at 23:52 UTC on the day the
/// claim falls due; the block that carries it is proposed by a validator whose
/// clock runs the full skew fast, which every honest voter accepts. The
/// settlement lands on a live row: no default, no substitution.
#[test]
fn a_proposer_running_fast_cannot_default_a_settlement_signed_before_midnight() {
    let (mut c, cid, due) = matured_claim();
    let midnight = (due + 1) * EPOCH_SECS;
    let signed = midnight - 8 * 60;
    let block_time = signed + MAX_FUTURE_SKEW_SECS;

    let c0 = c.st.contracts[&cid].clone();
    let id = c.tx_id();
    let paid = c.apply_at(
        Tx::repayment(c0.debtor, c0.creditor, 300.0),
        id,
        due + 5,
        &[key(c0.debtor as usize), key(c0.creditor as usize)],
        block_time,
    );

    assert_eq!(c.st.epoch, due, "a block no honest two thirds would date past midnight has not closed the day");
    assert_eq!(paid, Ok(()), "the settlement reaches a live row");
    assert_eq!(c.st.contracts[&cid].status, ContractStatus::Settled);
    assert_eq!(c.st.members[&c0.debtor].rep.open_default, 0, "nothing on the debtor's record");
}

/// The day still ends: the shift moves the boundary, it does not remove it.
/// One second before `epoch_start(due + 1)` the unpaid claim is live; at it,
/// the sweep marks it in default and the community pays.
#[test]
fn an_unpaid_claim_is_still_marked_at_the_boundary() {
    let (mut c, cid, due) = matured_claim();
    c.begin(epoch_start(due + 1) - 1);
    assert_eq!(c.st.contracts[&cid].status, ContractStatus::Active, "the last second of the day is still the day");

    c.begin(epoch_start(due + 1));
    assert_eq!(c.st.epoch, due + 1);
    assert_eq!(c.st.contracts[&cid].status, ContractStatus::Expired, "the first second of the next one is not");
}
