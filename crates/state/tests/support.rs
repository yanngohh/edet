//! **Support is directed proceeds.** A supporter lists beneficiaries with a
//! share each, and every sale it makes sends each its share of what the sale
//! brings in — after the supporter's own debts falling due within a third of
//! the term (`Params::direct_after_own_epochs`) — to pay down what it owes, and
//! never more: what a beneficiary does not owe stays with the supporter. The
//! supporter is the payer, so it stakes the beneficiary it pays down, as any
//! payer does. Nobody is asked to approve: being paid cannot hurt.

mod common;

use common::*;
use edet_kernel::constants as k;
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

fn buy(c: &mut Chain, buyer: MemberId, seller: MemberId, amount: f64) -> ContractId {
    c.lend(seller, buyer, amount)
}

fn list(c: &mut Chain, supporter: MemberId, entries: Vec<(MemberId, f64)>) {
    c.ok(Tx::ListBeneficiaries { supporter, entries }, &[key(supporter as usize)]);
}

fn edge(c: &Chain, from: MemberId, to: MemberId) -> u64 {
    c.st.edges.get(&(from as usize, to as usize)).copied().unwrap_or(0)
}

/// **A share of every sale pays the beneficiary's debt down**, and stakes it
/// from the supporter's standing. The beneficiary nobody buys from is carried
/// through its season by the sales of those who list it.
///
/// Mutation that bites: `sale::split` answering no shares.
#[test]
fn a_supporters_sale_pays_its_beneficiarys_debt_down() {
    let mut c = Chain::founded(1, 4);
    let (sup, ben, buyer, farm) = (1u64, 2u64, 3u64, 4u64);
    c.back(0, sup, 500.0);
    c.back(0, ben, 200.0);
    c.back(0, buyer, 500.0);
    buy(&mut c, ben, farm, 100.0); // the beneficiary owes the community 100
    list(&mut c, sup, vec![(ben, 0.25)]);
    let before = edge(&c, sup, ben);

    buy(&mut c, buyer, sup, 200.0);
    assert_eq!(c.st.members[&ben].debt_out, State::to_minor(50.0), "a quarter of 200 paid its debt down");
    assert_eq!(c.st.members[&sup].pos, State::to_minor(150.0), "the supporter keeps the rest");
    assert_eq!(edge(&c, sup, ben) - before, State::to_minor(50.0), "and stakes the beneficiary it paid down");
}

/// **The supporter's own near debts come first.** Directed off the gross, the
/// supporters defaulted in place of the beneficiaries they carried; a share
/// is of what is left once the supporter's own debts due within a third of the
/// term (`Params::direct_after_own_epochs`) are paid.
///
/// Mutation that bites: `split` reading the whole amount as `shared`.
#[test]
fn a_supporter_pays_its_own_near_debts_before_any_share() {
    let mut c = Chain::founded(1, 5);
    let (sup, ben, buyer, farm, other) = (1u64, 2u64, 3u64, 4u64, 5u64);
    c.back(0, sup, 500.0);
    c.back(0, ben, 200.0);
    c.back(0, buyer, 500.0);
    buy(&mut c, ben, farm, 100.0);
    buy(&mut c, sup, other, 120.0); // the supporter owes 120, due in a term
    c.goto(c.st.epoch + k::MIN_MATURITY_EPOCHS - c.st.params.direct_after_own_epochs());
    list(&mut c, sup, vec![(ben, 0.5)]);

    buy(&mut c, buyer, sup, 200.0);
    assert_eq!(c.st.members[&sup].debt_out, 0, "its own debt, due within the window, paid first");
    assert_eq!(
        c.st.members[&ben].debt_out,
        State::to_minor(60.0),
        "then half of the 80 left: 40 off the beneficiary's 100"
    );
}

/// **A share pays down what its beneficiary owes and nothing more.** A
/// beneficiary owing nothing takes nothing: the whole sale stays with the
/// supporter, and no negative debt is parked where nobody need spend it.
///
/// Mutation that bites: `split` without the cap at what the beneficiary owes.
#[test]
fn a_share_to_a_beneficiary_owing_nothing_stays_with_the_supporter() {
    let mut c = Chain::founded(1, 3);
    let (sup, idle, buyer) = (1u64, 2u64, 3u64);
    c.back(0, sup, 500.0);
    c.back(0, buyer, 500.0);
    list(&mut c, sup, vec![(idle, 0.25)]);
    buy(&mut c, buyer, sup, 400.0);
    assert_eq!(c.st.members[&idle].pos, 0, "it owes nothing, so it takes nothing");
    assert_eq!(c.st.members[&sup].pos, State::to_minor(400.0), "the whole sale stays with the supporter");
}

/// **What the beneficiary owes caps its share**: a quarter of 400 would be
/// 100, and a beneficiary owing 30 takes 30, owing nothing after it and
/// holding nothing; the supporter keeps the other 370 and stakes the 30 it
/// paid down.
///
/// Mutation that bites: `split` without the cap at what the beneficiary owes.
#[test]
fn a_share_is_capped_at_what_its_beneficiary_owes() {
    let mut c = Chain::founded(1, 4);
    let (sup, ben, buyer, farm) = (1u64, 2u64, 3u64, 4u64);
    c.back(0, sup, 500.0);
    c.back(0, ben, 200.0);
    c.back(0, buyer, 500.0);
    buy(&mut c, ben, farm, 30.0);
    list(&mut c, sup, vec![(ben, 0.25)]);
    let before = edge(&c, sup, ben);

    buy(&mut c, buyer, sup, 400.0);
    let b = &c.st.members[&ben];
    assert_eq!((b.debt_out, b.pos), (0, 0), "its 30 paid down, nothing held beside it");
    assert_eq!(c.st.members[&sup].pos, State::to_minor(370.0), "the supporter keeps the rest");
    assert_eq!(edge(&c, sup, ben) - before, State::to_minor(30.0), "and stakes what it paid down");
}

/// **A project is carried by being paid down.** It buys its inputs on its own
/// credit — here an IOU its maker holds, since nobody has backed it yet — and
/// its supporter's next sale pays the maker, staking the project for what it
/// paid down: standing a balance handed over would not have earned it.
#[test]
fn a_project_is_carried_by_being_paid_down() {
    let mut c = Chain::founded(1, 4);
    let (sup, project, buyer, maker) = (1u64, 2u64, 3u64, 4u64);
    c.back(0, sup, 500.0);
    c.back(0, buyer, 500.0);
    c.back(0, maker, 100.0);
    list(&mut c, sup, vec![(project, 0.25)]);
    buy(&mut c, project, maker, 100.0);
    assert_eq!(c.st.members[&project].debt_out, State::to_minor(100.0), "its inputs, on an IOU the maker holds");
    let before = edge(&c, sup, project);

    buy(&mut c, buyer, sup, 400.0);
    assert_eq!(c.st.members[&project].debt_out, 0, "a quarter of the sale paid the maker");
    assert_eq!(c.st.members[&maker].pos, State::to_minor(100.0));
    assert_eq!(edge(&c, sup, project) - before, State::to_minor(100.0), "and staked the project");
}

/// **A member who stops takes nothing once it owes nothing, and is carried
/// again the day it borrows**: nobody judges who has stopped, and the listing
/// never lapses. Over a run of sales, not at one.
#[test]
fn a_member_who_stops_is_carried_again_the_day_it_borrows() {
    let mut c = Chain::founded(1, 4);
    let (sup, ben, buyer, farm) = (1u64, 2u64, 3u64, 4u64);
    c.back(0, sup, 500.0);
    c.back(0, ben, 200.0);
    c.back(0, buyer, 1000.0);
    buy(&mut c, ben, farm, 40.0);
    list(&mut c, sup, vec![(ben, 0.5)]);

    buy(&mut c, buyer, sup, 100.0);
    assert_eq!((c.st.members[&ben].debt_out, c.st.members[&ben].pos), (0, 0), "40 of the 50 paid its debt");
    for sale in 0..3 {
        buy(&mut c, buyer, sup, 100.0);
        assert_eq!(c.st.members[&ben].pos, 0, "sale {sale}: it owes nothing, so the share passes it by");
    }
    assert_eq!(c.st.members[&sup].pos, State::to_minor(360.0), "the supporter kept all but the 40");

    buy(&mut c, ben, farm, 30.0);
    buy(&mut c, buyer, sup, 100.0);
    assert_eq!(c.st.members[&ben].debt_out, 0, "borrowing again, it is carried again");
    assert_eq!(c.st.members[&sup].pos, State::to_minor(430.0));
}

/// **A share naming the buyer stays with the seller**: a purchase does not
/// pay its own buyer back.
#[test]
fn a_purchase_does_not_pay_its_own_buyer_a_share() {
    let mut c = Chain::founded(1, 3);
    let (sup, buyer, farm) = (1u64, 2u64, 3u64);
    c.back(0, sup, 500.0);
    c.back(0, buyer, 500.0);
    buy(&mut c, buyer, farm, 100.0);
    list(&mut c, sup, vec![(buyer, 0.5)]);
    let owed = c.st.members[&buyer].debt_out;
    buy(&mut c, buyer, sup, 100.0);
    assert_eq!(c.st.members[&buyer].debt_out, owed + State::to_minor(100.0), "the buyer is paid nothing back");
    assert_eq!(c.st.members[&sup].pos, State::to_minor(100.0));
}

/// **A listing is a set of shares of one whole**: each in (0, 1], naming
/// somebody else, summing to at most one. The beneficiary signs nothing.
#[test]
fn a_listing_is_shares_of_one_whole_naming_others() {
    let mut c = Chain::founded(1, 3);
    let (sup, a, b) = (1u64, 2u64, 3u64);
    c.back(0, sup, 500.0);
    for bad in [vec![(a, 0.0)], vec![(a, 1.5)], vec![(sup, 0.2)], vec![(a, 0.6), (b, 0.6)], vec![(a, f64::NAN)]] {
        c.err(Tx::ListBeneficiaries { supporter: sup, entries: bad }, &[key(sup as usize)], ET_CAS_BAD_WEIGHT);
    }
    list(&mut c, sup, vec![(a, 0.6), (b, 0.4)]);
    assert!(c.st.members[&a].supporters_of.contains(&sup), "listed without a's signature");
    list(&mut c, sup, vec![(b, 0.1)]);
    assert!(!c.st.members[&a].supporters_of.contains(&sup), "a new listing replaces the old");
}

/// A purchase at `term`, for a chain founded on a term other than the
/// fixtures' default.
fn buy_at(c: &mut Chain, buyer: MemberId, seller: MemberId, amount: f64, term: u64) {
    c.ok(
        Tx::Sale {
            seller: Party::Member(seller),
            buyer: Party::Member(buyer),
            amount,
            maturity_epochs: term,
            arb: None,
            offline: None,
        },
        &[key(seller as usize), key(buyer as usize)],
    );
}

/// **The window is a third of the chain's term.** On a chain whose ceremony
/// chose a term of sixty, a supporter's own debt falling due in fifteen epochs
/// is paid before any share, and one falling due in twenty-five is not: the
/// window is twenty, where a fixed ten would have left the first to its
/// beneficiaries too.
///
/// Mutation that bites: `Params::direct_after_own_epochs` answering ten
/// whatever the term.
#[test]
fn the_own_debt_window_is_a_third_of_the_term() {
    for (due_in, own_first) in [(15u64, true), (25, false)] {
        let mut c = Chain::founded(1, 5);
        let (sup, ben, buyer, farm, other) = (1u64, 2u64, 3u64, 4u64, 5u64);
        c.back(0, sup, 500.0);
        c.back(0, ben, 200.0);
        c.back(0, buyer, 500.0);
        let term = 60;
        c.st.params.min_maturity_epochs = term;
        assert_eq!(c.st.params.direct_after_own_epochs(), 20);
        buy_at(&mut c, ben, farm, 100.0, term);
        buy_at(&mut c, sup, other, 120.0, term);
        c.goto(c.st.epoch + term - due_in);
        list(&mut c, sup, vec![(ben, 0.5)]);

        buy_at(&mut c, buyer, sup, 200.0, term);
        let (sup_owes, ben_owes) = (c.st.members[&sup].debt_out, c.st.members[&ben].debt_out);
        if own_first {
            assert_eq!((sup_owes, ben_owes), (0, State::to_minor(60.0)), "due in {due_in}: its own debt first");
        } else {
            assert_eq!((sup_owes, ben_owes), (State::to_minor(20.0), 0), "due in {due_in}: the share first");
        }
    }
}

/// **A member who has left takes no share.** `Exit` unwound every listing
/// naming it, and listing it again is refused: it left owing nothing a share
/// could pay down, and it can never borrow again.
///
/// Mutation that bites: `list_beneficiaries` asking only that the beneficiary
/// exist.
#[test]
fn a_listing_cannot_name_a_member_who_has_left() {
    let mut c = Chain::founded(1, 2);
    let (sup, gone) = (1u64, 2u64);
    c.back(0, sup, 500.0);
    c.ask_to_leave(gone, &[key(gone as usize)]);
    c.ok(Tx::Exit { member: gone }, &[key(gone as usize)]);
    c.err(
        Tx::ListBeneficiaries { supporter: sup, entries: vec![(gone, 0.5)] },
        &[key(sup as usize)],
        ET_MEM_NOT_ACTIVE,
    );
}
