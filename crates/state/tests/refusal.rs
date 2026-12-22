//! **A creditor who will not buy keeps nobody in default.**
//!
//! In a book of bilateral claims a debt was paid only when its creditor
//! bought from the debtor, so a creditor who would not sign forced a default
//! the debtor was ready to pay, and the community paid the claim. Here any
//! balance a member receives pays what it owes: the covered part of a
//! purchase to the community, its uncovered part to the seller who holds it,
//! automatically. The creditor's signature is asked for nothing but the sale
//! it was party to.

mod common;

use common::{key, repay_tx, Chain, SEED};
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

fn sale(c: &mut Chain, seller: MemberId, buyer: MemberId, amount: f64) {
    c.ok(
        Tx::Sale {
            seller: Party::Member(seller),
            buyer: Party::Member(buyer),
            amount,
            maturity_epochs: common::MATURITY,
            arb: None,
            offline: None,
        },
        &[key(seller as usize), key(buyer as usize)],
    );
}

/// The covered part of a debt is paid by selling to ANYBODY with a balance:
/// the seller it was bought from signs nothing and loses nothing, having been
/// paid at the sale. Mutation that bites: `sale::receive` crediting the
/// receipt to the balance before paying what the receiver owes.
#[test]
fn a_covered_debt_is_paid_by_selling_to_anybody() {
    let mut c = Chain::founded(1, 4);
    let (cr, d, e) = (1, 2, 3);
    c.back(0, d, SEED);
    c.back(0, e, SEED);
    let cid = c.lend(cr, d, 300.0);
    assert!(c.st.contracts[&cid].covered);
    assert_eq!(c.st.members[&cr].pos, State::to_minor(300.0), "the seller was paid at the sale");
    // E, backed by the seed, buys from D on its own cover: D is paid in new
    // negative debt, and the negative debt pays D's debt to the community.
    sale(&mut c, d, e, 300.0);
    assert_eq!(c.st.members[&d].debt_out, 0, "D's debt is paid, and the seller it bought from signed nothing");
    c.goto(c.st.contracts[&cid].maturity_epoch + 2);
    assert_eq!(c.st.members[&d].rep.open_default, 0, "and nothing falls due");
}

/// **An IOU is paid from the debtor's next receipt, without its holder.** The
/// seller who took the uncovered part is paid as soon as the debtor is paid by
/// anybody, the earliest-due row first. Mutation that bites: dropping the
/// queue in `sale::receive`, which strands the holder's negative debt with the debtor.
#[test]
fn an_iou_is_paid_from_the_debtors_next_receipt_without_its_holder() {
    let mut c = Chain::founded(1, 4);
    let (cr, d, e) = (1, 2, 3);
    c.back(0, cr, SEED);
    c.back(0, e, SEED);
    // D has no standing, so all of what it buys is the seller's IOU.
    let cid = c.lend(cr, d, 120.0);
    assert!(!c.st.contracts[&cid].covered);
    assert_eq!(c.st.contracts[&cid].creditor_part(), State::to_minor(120.0));
    let held_before = c.st.members[&cr].pos;
    // E buys from D, covered by its own standing: D is paid in new negative debt.
    sale(&mut c, d, e, 120.0);
    assert_eq!(c.st.members[&d].debt_out, 0, "the receipt paid D's IOU");
    assert_eq!(
        c.st.members[&cr].pos,
        held_before + State::to_minor(120.0),
        "and the negative debt went on to its holder, who signed nothing"
    );
}

/// A repayment in kind still needs the creditor: it is the creditor buying,
/// and a buyer signs its purchase. Refused without them, and refunded — an
/// envelope that authorised nothing leaves no trace.
#[test]
fn a_repayment_in_kind_is_the_creditors_purchase_and_needs_their_signature() {
    let mut c = Chain::founded(1, 3);
    let (cr, d) = (1, 2);
    c.back(0, cr, SEED);
    let cid = c.lend(cr, d, 100.0);
    let root = edet_state::root::state_root(&c.st);
    let enc = c.st.members[&d].bond_enc();
    c.err(repay_tx(&c.st, cid, 100.0), &[key(d as usize)], ET_MEM_NOT_SIGNER);
    assert_eq!(c.st.members[&d].bond_enc(), enc, "nothing was charged for it");
    assert_eq!(edet_state::root::state_root(&c.st), root, "and the state root is bit-identical");
    c.repay(cid, 100.0);
    assert_eq!(c.st.members[&d].debt_out, 0);
}
