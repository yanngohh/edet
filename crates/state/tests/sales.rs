//! **What a member sold, by term** (`Member.sold`, `State::sold_minor`): a
//! tally no rule reads, kept for the views, so an inviter sees a term of its
//! own sales beside what it stands behind, and members choosing seed members
//! see whether anybody buys from one. These probes hold what counts, how the
//! tally turns over by term, and that a re-denomination moves it with the
//! unit.

mod common;
use common::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

fn minor(x: f64) -> u64 {
    State::to_minor(x)
}

fn sale(seller: MemberId, buyer: MemberId, amount: f64, maturity_epochs: u64) -> Tx {
    Tx::Sale {
        seller: Party::Member(seller),
        buyer: Party::Member(buyer),
        amount,
        maturity_epochs,
        arb: None,
        offline: None,
    }
}

/// **What counts is what the buyer paid the seller, however it paid.** S sells
/// T 100 on T's own signature, an IOU, and its tally counts the 100. S buys
/// 150 from T: 100 nets the IOU T owes S, which is T paying in kind, and T's
/// tally counts the 50 S owes it. S pays that IOU back in kind with a sale of
/// 50, which counts nothing. U, whom S stands behind, buys 80 from T on cover:
/// T counts 80. T pays U 30 out of what it was paid, a payment down of U's
/// debt that books nothing: U counts the 30.
///
/// Mutations that bite: count the whole price in `sale::sale` (`amount`);
/// T's tally reads 150 where the buyer paid it 50. Count a repayment in kind
/// (`sale::repay`); S's tally rises by 50. Count only what books
/// (`r`, not `paid`); U's payment down counts nothing.
#[test]
fn a_sale_counts_what_its_buyer_paid_and_never_what_only_nets() {
    let (s, t, u) = (0u64, 2u64, 3u64);
    let mut c = Chain::founded(2, 2);
    c.goto(1);
    c.lend(s, t, 100.0);
    assert_eq!(c.st.sold_minor(s), (0, minor(100.0)), "an IOU the buyer owes counts");

    c.ok(sale(t, s, 150.0, MATURITY), &[key(t as usize), key(s as usize)]);
    assert_eq!(c.st.sold_minor(t), (0, minor(50.0)), "what netted T's own IOU is T paying in kind");

    c.ok(Tx::repayment(s, t, 50.0), &[key(s as usize), key(t as usize)]);
    assert_eq!(c.st.sold_minor(s), (0, minor(100.0)), "a repayment in kind counts nothing");

    c.back(s, u, 200.0);
    c.ok(sale(t, u, 80.0, MATURITY), &[key(t as usize), key(u as usize)]);
    assert_eq!(c.st.sold_minor(t), (0, minor(130.0)), "a purchase on cover counts its cover");
    assert_eq!(c.st.members[&t].pos, minor(80.0), "fixture: T holds what it was paid");

    let before = c.st.sold_minor(u).1;
    c.ok(sale(u, t, 30.0, 0), &[key(u as usize), key(t as usize)]);
    assert_eq!(c.st.sold_minor(u).1, before + minor(30.0), "a payment down counts what the balance paid");
}

/// **The invitation's guarantee sale counts as any sale.** The inviter is
/// paid the cover whole, a receipt that pays its own debts first, so a
/// newcomer's first purchase is a sale like another on the inviter's tally.
///
/// Mutation that bites: skip the tally where `sale::sale` stakes an
/// invitation (`vouch`); the inviter's sale counts nothing.
#[test]
fn the_invitations_guarantee_sale_counts_on_the_inviters_tally() {
    let mut c = Chain::founded(1, 1);
    c.goto(1);
    c.back(0, 1, 500.0);
    let k = stranger_key(1);
    let row = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Key(k),
            amount: 300.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[k, key(1)],
    );
    assert_eq!(c.st.contracts[&row].guarantor, Some(1), "fixture: the row names the inviter");
    assert_eq!(c.st.sold_minor(1), (0, minor(300.0)));
}

/// **The tally turns over by term, and reads right however long ago the
/// member last sold.** S sells 10 in the first term: this term 10. A term on,
/// last term 10 and this term nothing; a sale of 5 then makes it 10 and 5.
/// Two terms on the 5 is last term's; three on, nothing is either's, and a
/// sale then starts a fresh term with nothing carried. Only once a term the
/// chain ran whole has passed is there a last term to show
/// (`State::last_term_ran`): not in the term the chain started inside, nor
/// the one after it.
///
/// Mutations that bite: in `State::count_sale`, carry `this` into `before`
/// whatever the gap; the sale three terms on reads 5 last term. In
/// `State::sold_minor`, read a tally a term old as this term's; the second
/// term reads 10 this term.
#[test]
fn the_tally_turns_over_by_term_and_reads_right_however_long_ago() {
    let mut c = Chain::founded(1, 1);
    let term = c.st.params.min_maturity_epochs;
    c.goto(1);
    assert_eq!(c.st.started_epoch, 1, "the first block that reached the clock started the chain");
    assert!(!c.st.last_term_ran(), "no last term in the first");
    c.lend(0, 1, 10.0);
    assert_eq!(c.st.sold_minor(0), (0, minor(10.0)));

    c.goto(term);
    assert_eq!(c.st.sold_minor(0), (minor(10.0), 0), "a term on, last term's");
    assert!(!c.st.last_term_ran(), "the chain started inside the last term");
    c.lend(0, 1, 5.0);
    assert_eq!(c.st.sold_minor(0), (minor(10.0), minor(5.0)));

    c.goto(2 * term);
    assert_eq!(c.st.sold_minor(0), (minor(5.0), 0));
    assert!(c.st.last_term_ran(), "the last term ran whole");
    c.goto(3 * term);
    assert_eq!(c.st.sold_minor(0), (0, 0), "two terms on, nothing is either's");
    c.lend(0, 1, 7.0);
    assert_eq!(c.st.sold_minor(0), (0, minor(7.0)), "a fresh term, nothing carried");
    assert_eq!(c.st.members[&0].sold.term, 3, "kept under the term it counts");
}

/// **A re-denomination moves the tally with the unit**, floored like every
/// amount: 100.00 sold reads 66.66 after a re-denomination by two thirds.
///
/// Mutation that bites: leave `Member.sold` out of `State::rescale`; the
/// tally reads 100.00 in the new unit.
#[test]
fn a_re_denomination_moves_the_tally_with_the_unit() {
    let mut c = Chain::founded(2, 1);
    c.goto(1);
    c.lend(0, 2, 100.0);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 2, den: 3 } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
    assert!(c.st.proposals[&pid].enacted, "both founders re-denominate");
    assert_eq!(c.st.sold_minor(0), (0, 6_666));
}

/// **A seated member named by its key buys as that account, and once.** A
/// purchase that travels by hand carries its buyer as the key the buyer's
/// device signs with (the wallet's code names a key, never a number), so a
/// member buying that way is named by the key of a row already seated. The
/// key resolves to the row (`apply::resolve`): nobody is seated, the row the
/// purchase books is owed by that member, and the same envelope arriving a
/// second time, from the other party's device, is a replay that books
/// nothing more.
///
/// Mutation that bites: resolve a `Party::Key` as `Fresh` whatever
/// `member_of_key` answers; the purchase seats a second row for the member's
/// own key instead of booking on its account.
#[test]
fn a_seated_buyer_named_by_its_key_buys_as_its_account_and_once() {
    use edet_state::errors::{Error, ET_TX_REPLAY};
    let (seller, buyer) = (2u64, 1u64);
    let mut c = Chain::founded(1, 2);
    c.goto(1);
    c.back(0, buyer, SEED);
    let members = c.st.members.len();
    let row = c.st.next_contract;
    let owed = c.st.members[&buyer].debt_out;
    let by_key = Tx::Sale {
        seller: Party::Member(seller),
        buyer: Party::Key(key(buyer as usize)),
        amount: 40.0,
        maturity_epochs: MATURITY,
        arb: None,
        offline: None,
    };
    let id = c.tx_id();
    let not_after = c.st.epoch + 30;
    let signers = [key(seller as usize), key(buyer as usize)];
    c.apply_raw(by_key.clone(), id, not_after, &signers)
        .expect("the member's purchase books");
    assert_eq!(c.st.members.len(), members, "nobody is seated");
    assert_eq!(c.st.contracts[&row].debtor, buyer, "the row it books is the member's");
    assert_eq!(c.st.members[&buyer].debt_out, owed + minor(40.0), "and the member owes it");
    assert_eq!(
        c.apply_raw(by_key, id, not_after, &signers),
        Err(Error(ET_TX_REPLAY)),
        "the same envelope sent again books nothing"
    );
    assert_eq!(c.st.members[&buyer].debt_out, owed + minor(40.0), "the second arrival changed nothing");
    assert!(!c.st.contracts.contains_key(&(row + 1)), "and wrote no row");
}
