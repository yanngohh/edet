//! Readings the paper cites, measured: how covered capacity grows, what a
//! suspension can and cannot freeze, what a seat costs, and what decay measures
//! — each the sentence a claim rests on,
//! against the real transition function, audited after every call.

mod common;

use common::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

fn k(id: MemberId) -> Key {
    key(id as usize)
}

/// The claim "every increase in covered credit is preceded by an uncovered
/// loan of the same size". Measured across THREE creditors the seed reaches.
#[test]
fn capacity_grows_through_covered_loans_alone() {
    let mut c = Chain::founded_with(&[10_000.0], 4);
    let (u, s, t, w, n) = (0, 1, 2, 3, 4);
    c.back(u, s, 1000.0);
    c.back(u, t, 1000.0);
    c.back(u, w, 1000.0);
    assert_eq!(c.cap(n), 0.0);

    // The one uncovered loan: the first.
    let first = c.lend(s, n, 50.0);
    assert!(!c.st.contracts[&first].covered, "nobody has staked on N yet");
    c.repay(first, 50.0);
    assert_eq!(c.cap(n), 50.0);

    // From here every loan is inside N's capacity, covered, and each
    // settlement writes a NEW creditor's edge or raises an old one.
    let mut uncovered = 50.0;
    let mut covered = 0.0;
    let plan = [(t, 50.0), (w, 100.0), (s, 200.0), (t, 350.0), (w, 650.0), (s, 1200.0), (t, 2000.0), (w, 2650.0)];
    let mut caps = vec![c.cap(n)];
    for &(cred, amt) in &plan {
        assert!(amt <= c.cap(n), "the plan lends inside capacity: {amt} vs {}", c.cap(n));
        let id = c.lend(cred, n, amt);
        assert!(c.st.contracts[&id].covered, "a loan inside capacity holds a reservation");
        covered += amt;
        c.repay(id, amt);
        caps.push(c.cap(n));
    }
    eprintln!("capacity after each covered round: {caps:?}");
    eprintln!("uncovered lent {uncovered:.2}, covered lent {covered:.2}, final capacity {:.2}", c.cap(n));
    uncovered += 0.0;
    assert_eq!(c.cap(n), 3000.0, "the whole reach of the three creditors, all of it earned on covered loans");
    assert!(c.cap(n) >= 60.0 * uncovered);
}

/// The honest half of the same claim: within ONE creditor the stake is a peak, so
/// growth needs a loan above the peak — and only its INCREMENT is the
/// creditor's risk. The loan is covered as far as capacity reaches and uncovered
/// above it, one row, so its repayment stakes the whole of it.
#[test]
fn within_one_creditor_growth_risks_only_the_increment() {
    let mut c = Chain::founded_with(&[10_000.0], 2);
    let (u, s, n) = (0, 1, 2);
    c.back(u, s, 1000.0);
    c.back(s, n, 50.0);
    assert_eq!(c.cap(n), 50.0);

    let same = c.lend(s, n, 50.0);
    assert!(c.st.contracts[&same].covered);
    c.repay(same, 50.0);
    assert_eq!(c.cap(n), 50.0, "a repeated cycle at the peak grows nothing (the wash rule)");

    let bigger = c.lend(s, n, 60.0);
    let row = &c.st.contracts[&bigger];
    assert!(row.covered, "60 does not fit 50, and 50 of it is covered anyway");
    assert_eq!(row.covered_part(), State::to_minor(50.0), "exactly what capacity reached");
    assert_eq!(row.uncovered, State::to_minor(10.0), "the creditor risks the increment and nothing more");
    c.repay(bigger, 60.0);
    assert_eq!(c.cap(n), 60.0, "and the one row's repayment stakes all 60");
    eprintln!("one creditor: 50 covered repeats hold 50; the 60 that raises it risks 10");
}

/// The claim "every member costs the community real liability". A seat is a
/// reservation on a layer credit never reads.
#[test]
fn a_seat_consumes_no_seedable_capacity_and_no_seed() {
    let mut c = Chain::founded_with(&[10_000.0], 1);
    let (u, s) = (0, 1);
    c.back(u, s, 1000.0);
    let (cap_before, seat_before, seed_before, committed_before) =
        (c.cap(s), c.st.seat_reach(s), c.st.external_seed(), c.st.committed_total());
    let newcomer = stranger_key(1);
    c.ok(
        Tx::Sale {
            seller: Party::Member(s),
            buyer: Party::Key(newcomer),
            amount: 10.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        &[k(s), newcomer],
    );
    let seated = c.st.member_of_key(&newcomer).expect("the trade seated the row");
    eprintln!(
        "seating one row: credit capacity of the sponsor {cap_before:.2} → {:.2}, seat reach {seat_before:.2} → {:.2}, seed {seed_before:.2} → {:.2}, committed {committed_before:.2} → {:.2}",
        c.cap(s), c.st.seat_reach(s), c.st.external_seed(), c.st.committed_total()
    );
    // The seat moves no credit. The purchase that seated the row does: a
    // newcomer's first purchase is covered by the member that invites it, as
    // far as its standing reaches (`sale::guarantee`), so the sponsor's
    // capacity moves by exactly the purchase and by nothing for the seat.
    assert_eq!(
        c.cap(s),
        cap_before - 10.0,
        "credit capacity never reads the seat layer: the purchase, and only it, draws"
    );
    assert_eq!(c.st.seat_reach(s), seat_before - 10.0, "one bond unit of SEAT reach, at the genesis unit");
    assert_eq!(c.st.external_seed(), seed_before, "no seed moved");
    assert_eq!(
        c.st.committed_total(),
        committed_before + 10.0,
        "and what was drawn is the purchase: covered by the inviter's standing"
    );
    assert_eq!(c.cap(seated), 0.0, "and the row itself has nothing");
}

/// The claim "the sanction can freeze governance". The bar is half the seed
/// with the suspended weight still in the denominator, so no sequence of
/// suspensions takes the live electorate below half.
#[test]
fn a_suspension_cannot_take_the_live_electorate_below_half() {
    let mut c = Chain::founded_with(&[3000.0, 3000.0, 4000.0], 1);
    let (a, b, cc) = (0, 1, 2);
    c.ok(Tx::Propose { author: a, kind: ProposalKind::Suspend { member: b } }, &[k(a)]);
    let pid = *c.st.proposals.keys().max().unwrap();
    c.ok(Tx::Assent { member: a, proposal: pid }, &[k(a)]);
    assert!(!c.st.proposals[&pid].enacted, "0.3 of the seed is under the bar");
    c.ok(Tx::Assent { member: cc, proposal: pid }, &[k(cc)]);
    assert!(c.st.proposals[&pid].enacted, "0.7 of the seed enacts");
    assert_eq!(c.status(b), MemberStatus::Suspended);

    // Now C alone (0.4) tries to suspend A (0.3): the live non-target mass is
    // 0.4 < 0.5, and B may vote on nothing but reinstatement.
    c.ok(Tx::Propose { author: cc, kind: ProposalKind::Suspend { member: a } }, &[k(cc)]);
    let pid2 = *c.st.proposals.keys().max().unwrap();
    c.ok(Tx::Assent { member: cc, proposal: pid2 }, &[k(cc)]);
    assert!(!c.st.proposals[&pid2].enacted);
    c.err(Tx::Assent { member: b, proposal: pid2 }, &[k(b)], edet_state::errors::ET_MEM_NOT_ACTIVE);
    assert_eq!(c.status(a), MemberStatus::Active);

    // And the suspended 0.3 needs only 0.2 more to come back: A alone suffices.
    // A suspended member has no write budget of its own; A co-signs and pays.
    c.ok(Tx::Propose { author: b, kind: ProposalKind::Unsuspend { member: b } }, &[k(a), k(b)]);
    let pid3 = *c.st.proposals.keys().max().unwrap();
    c.ok(Tx::Assent { member: b, proposal: pid3 }, &[k(a), k(b)]);
    assert!(!c.st.proposals[&pid3].enacted, "a minority cannot reinstate itself");
    c.ok(Tx::Assent { member: a, proposal: pid3 }, &[k(a)]);
    assert!(c.st.proposals[&pid3].enacted);
    assert_eq!(c.status(b), MemberStatus::Active);
    eprintln!("30/30/40: B suspended by A+C; C alone cannot suspend A; B+A reinstate B");
}

/// The seasonal producer. Three members with the same 500 of
/// evidence, aged one season (180 epochs): one repaid on day 0 and went quiet
/// at the genesis ratio, which keeps about seven tenths of it, one the same at
/// the top of the governed range, and one who carried the debt to harvest and
/// repaid then.
#[test]
fn the_decay_dial_and_the_maturity_are_what_a_season_is_sized_with() {
    let season = 180;
    let mut quiet = Chain::founded_with(&[10_000.0], 2);
    let (u, s, n) = (0, 1, 2);
    quiet.back(u, s, 1000.0);
    quiet.back(s, n, 500.0);
    let mut slow = quiet.clone_for_control();
    slow.st.params.stake_decay = 999.0;
    let mut carried = quiet.clone_for_control();
    // The producer borrows for the season, covered on the 500 they earned.
    carried.ok(
        Tx::Sale {
            seller: Party::Member(s),
            buyer: Party::Member(n),
            amount: 500.0,
            maturity_epochs: season,
            arb: None,
            offline: None,
        },
        &[k(s), k(n)],
    );
    let loan = *carried.st.contracts.keys().max().unwrap();
    assert!(carried.st.contracts[&loan].covered);

    quiet.goto(season - 1);
    slow.goto(season - 1);
    carried.goto(season - 1);
    let carried_gross = State::from_minor(carried.st.gross_capacity_of_set_minor(&[n]));
    carried.repay(loan, 500.0);
    eprintln!(
        "after {season} epochs from 500: quiet at the genesis ratio → {:.2}; quiet at 999/1000 → {:.2}; carried to harvest: gross {carried_gross:.2} through the season, {:.2} after repaying",
        quiet.cap(n), slow.cap(n), carried.cap(n)
    );
    assert!(quiet.cap(n) > 300.0 && quiet.cap(n) < 400.0, "about seven tenths survive a quiet season");
    assert!(slow.cap(n) > 400.0);
    assert_eq!(carried.cap(n), 500.0);
}
