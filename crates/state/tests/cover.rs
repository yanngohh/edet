//! **A claim is covered as far as capacity reaches, and uncovered above it.**
//!
//! One row carries both parts: `outstanding − uncovered` is what the seed
//! stands behind and exactly what the row holds; `uncovered` is the creditor's
//! own. A payment comes off the covered part first, since the seed is the
//! fallback for a debtor who does not pay, so the creditor's risk is exactly
//! what they lent past capacity; a default hands the seed members what is
//! still covered and leaves the creditor the rest.

mod common;

use common::{key, Chain};
use edet_state::errors::*;
use edet_state::invariants::audit;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

fn minor(x: f64) -> u64 {
    State::to_minor(x)
}

/// One seed member (0), a debtor (1) holding 100.00 of standing, and a
/// creditor (2) who sells it 250.00: 100.00 covered, paid to the seller in new
/// negative debt, and 150.00 the seller's own IOU. Member 3 holds a balance of
/// 100.00, earned selling to the seller, to pay the debtor with.
fn scene() -> (Chain, ContractId) {
    let mut c = Chain::founded(1, 3);
    c.back(0, 1, 100.0);
    assert_eq!(c.cap(1), 100.0);
    let cid = c.lend(2, 1, 250.0);
    // Member 3 is backed so it can pay the bond on its own sale.
    c.back(0, 3, 50.0);
    buy(&mut c, 3, 2, 100.0);
    assert_eq!(c.st.members[&3].pos, minor(100.0));
    (c, cid)
}

/// `buyer` buys `amount` from `seller` for no term: paid from its balance.
fn buy(c: &mut Chain, seller: MemberId, buyer: MemberId, amount: f64) {
    c.ok(
        Tx::Sale {
            seller: Party::Member(seller),
            buyer: Party::Member(buyer),
            amount,
            maturity_epochs: 0,
            arb: None,
            offline: None,
        },
        &[key(seller as usize), key(buyer as usize)],
    );
}

#[test]
fn a_claim_past_capacity_is_covered_up_to_it() {
    let (c, cid) = scene();
    let row = &c.st.contracts[&cid];
    assert!(row.covered);
    assert_eq!(row.outstanding, minor(250.0));
    assert_eq!(row.covered_part(), minor(100.0), "the whole of the debtor's capacity");
    assert_eq!(row.uncovered, minor(150.0), "and the creditor risks what lies past it");
    assert_eq!(c.st.committed_total(), 100.0, "the seed stands behind exactly the covered part");
    assert_eq!(c.cap(1), 0.0);
}

/// **A payment releases the cover first.** Any balance the debtor receives
/// pays the community's part before the seller's: the seed is the fallback for
/// a debtor who does not pay, so paying releases it, and the seller risks
/// exactly what it sold past capacity. Mutation that bites: `sale::receive`
/// paying the creditor's part first.
#[test]
fn a_payment_releases_the_cover_first() {
    let (mut c, cid) = scene();
    buy(&mut c, 1, 3, 60.0);
    let row = &c.st.contracts[&cid];
    assert_eq!(row.covered_part(), minor(40.0), "the payment released the seed first");
    assert_eq!(row.uncovered, minor(150.0), "and left the creditor's part whole");
    assert_eq!(c.st.committed_total(), 40.0);
    // What the payment released the debtor may draw again, beside the stake
    // the payer placed for paying it down (capped by what member 3 confers).
    let staked = State::from_minor(c.st.edges.get(&(3, 1)).copied().unwrap_or(0));
    assert_eq!(staked, 50.0, "whoever pays stakes, up to what they may confer");
    assert_eq!(c.cap(1), 60.0 + staked, "what it released the debtor may draw again");

    buy(&mut c, 1, 3, 40.0);
    let row = &c.st.contracts[&cid];
    assert!(!row.covered, "past its cover nothing stands behind it");
    assert_eq!(row.outstanding, minor(150.0));
    assert_eq!(row.uncovered, minor(150.0), "the rest is the creditor's own");
    assert_eq!(c.st.committed_total(), 0.0, "and the seed is wholly given back");
}

/// Mutation that bites: dropping the remnant in `loss::substitute`, which
/// hands the seed members the whole claim — or none of it moving at all.
#[test]
fn a_partly_covered_default_moves_only_the_covered_part() {
    let (mut c, cid) = scene();
    let debt_before = c.st.members[&1].debt_out;
    c.default_on(cid);

    let row = &c.st.contracts[&cid];
    assert_eq!(row.creditor, 2, "the row stays the creditor's");
    assert_eq!(row.status, ContractStatus::Expired, "still in default");
    assert_eq!(row.outstanding, minor(150.0), "for exactly what it lent past the cover");
    assert!(!row.covered, "and nobody stands behind that");

    let owed = |c: &Chain, debtor: MemberId, creditor: MemberId| -> u64 {
        c.st.contracts
            .values()
            .filter(|x| x.debtor == debtor && x.creditor == creditor)
            .filter(|x| matches!(x.status, ContractStatus::Active | ContractStatus::Expired))
            .map(|x| x.outstanding)
            .sum()
    };
    assert_eq!(owed(&c, 1, 0), minor(100.0), "the defaulter owes the seed member the covered part");
    assert_eq!(owed(&c, 0, 0), minor(100.0), "and the seed member owes the community the same, as a leg");
    assert_eq!(owed(&c, 1, 2), minor(150.0), "the creditor keeps the rest on the defaulter");
    assert_eq!(c.st.members[&1].debt_out, debt_before, "the defaulter owes what it owed");
    assert_eq!(c.st.committed_total(), 100.0, "and the default releases no flow");
}

/// A claim repaid past its cover defaults onto its creditor alone: the seed
/// was released as the debtor paid, and what they did not pay is exactly
/// what the creditor lent past capacity.
#[test]
fn a_claim_repaid_past_its_cover_defaults_onto_its_creditor_alone() {
    let (mut c, cid) = scene();
    buy(&mut c, 1, 3, 100.0);
    assert!(!c.st.contracts[&cid].covered);
    let rows = c.st.contracts.len();
    c.default_on(cid);
    let row = &c.st.contracts[&cid];
    assert_eq!(row.creditor, 2, "nobody is substituted");
    assert_eq!(row.outstanding, minor(150.0), "the creditor bears exactly the part they chose");
    assert_eq!(c.st.contracts.len(), rows, "and no leg is minted");
    assert_eq!(c.st.committed_total(), 0.0);
}

/// **A debt to the community is never extended.** Its covered part is owed
/// to nobody who could consent to a later date, so past its date it is a
/// default the seed members step in for; only an IOU moves, by its holder.
/// Mutation that bites: drop the community test in `apply::extend`.
#[test]
fn a_covered_claim_is_not_extended_and_an_iou_is() {
    let (mut c, cid) = scene();
    let later = c.st.contracts[&cid].maturity_epoch + 10;
    c.err(Tx::Extend { contract: cid, new_maturity_epoch: later }, &[key(1), key(2)], ET_CTR_BAD_STATE);
    // An uncovered claim, owed wholly to its creditor, moves on both
    // signatures: member 2 has no standing, so what it buys is an IOU.
    let iou = c.lend(0, 2, 50.0);
    assert_eq!(c.st.contracts[&iou].community_part(), 0);
    let later = c.st.contracts[&iou].maturity_epoch + 10;
    c.ok(Tx::Extend { contract: iou, new_maturity_epoch: later }, &[key(2), key(0)]);
    assert_eq!(c.st.contracts[&iou].maturity_epoch, later);
}

/// A re-denomination scales the creditor's part with everything else, and
/// the row still holds exactly what it covers.
#[test]
fn a_redenomination_keeps_a_partly_covered_row_exact() {
    for pi in [0.5, 2.0 / 3.0, 3.0, 7.0] {
        let (mut c, cid) = scene();
        c.st.rescale(pi);
        audit(&c.st).unwrap_or_else(|v| panic!("pi {pi}: {v:?}"));
        let row = &c.st.contracts[&cid];
        assert!(row.covered, "pi {pi}");
        assert_eq!(row.uncovered, State::to_minor(150.0 * pi), "pi {pi}");
    }
}

/// **The bound, over a set of creditors and over time.** Many partly covered
/// claims on one thin debtor draw no more than its cut together, and
/// repeated rounds of lend-past-capacity and repay never let the seed cover
/// more than it declared at once.
#[test]
fn partial_cover_never_exceeds_the_cut_across_creditors_or_rounds() {
    let mut c = Chain::founded_with(&[500.0], 6);
    c.back(0, 1, 300.0);
    for round in 0..6 {
        let ids: Vec<ContractId> = (2..=6).map(|cr| c.lend(cr, 1, 90.0 + round as f64)).collect();
        let covered: u64 = ids.iter().map(|id| c.st.contracts[id].covered_part()).sum();
        assert!(covered <= minor(300.0), "round {round}: five creditors covered {covered} past a cut of 300");
        assert!(c.st.committed_total() <= 500.0);
        for id in ids {
            let owed = c.outstanding(id);
            c.repay(id, owed);
        }
    }
}
