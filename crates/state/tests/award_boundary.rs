//! **An award never halts the set on a member's own acts.** The award is
//! minted by the epoch sweep (`apply::arb_award`, run from `sweep_cranks`
//! inside `begin_block`), where no proposer can leave it out: a refusal
//! after it has written anything leaves the book as the refusal found it,
//! and the audit halts every node at that boundary. The award refuses after
//! a write only where its reservation finds less than its reading (a book
//! already wrong) or a party's row is missing, which the panel prevents (a
//! party's row is named while the panel is kept, and its exit is refused
//! until the window closes, `ET_LIF_OPEN_PANEL`). These scenes are the ones
//! the award's own suite (`alphabet.rs`, `loss.rs`, `denomination.rs`,
//! `adversarial.rs`, `medium.rs`) does not drive: the loser a seed member (a
//! fixed hold), a buyer whose leave falls due inside the window, a default
//! of the loser's on the same boundary, and a loser paying part from its
//! negative debt. The
//! driver audits after every epoch crank and panics on a violation, so each
//! scene reaching its assertions is the boundary holding.
//!
//! Mutation that bites: reserve half the reading in `arb_award`
//! (`reserve_capacity_up_to_minor(terms.creditor, covered / 2)`); the
//! refusal leaves the half it took on the book, and every scene whose award
//! draws cover panics at the boundary.

mod common;

use common::{key, Chain, MATURITY, SEED};
use edet_state::count::EXIT_DELAY_EPOCHS;
use edet_state::errors::ET_LIF_OPEN_PANEL;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

const AWARD: f64 = 100.0;

/// A purchase of `AWARD` from `seller` to `buyer` under a panel of two, paid
/// in full; returns the contract.
fn paid_under_panel(
    c: &mut Chain,
    seller: MemberId,
    buyer: MemberId,
    window: u64,
    arbiters: [MemberId; 2],
) -> ContractId {
    let cid = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(seller),
            buyer: Party::Member(buyer),
            amount: AWARD,
            maturity_epochs: MATURITY,
            arb: Some(ArbTermsWire { arbiters: arbiters.into(), quorum: 2, window_epochs: window, award_cap: 5000.0 }),
            offline: None,
        },
        &[key(seller as usize), key(buyer as usize)],
    );
    c.repay(cid, AWARD);
    assert_eq!(c.st.contracts[&cid].status, ContractStatus::Settled, "fixture: paid in full");
    cid
}

/// Both arbiters attest far above the cap, and the clock runs to `epoch`,
/// past the window.
fn attest_and_close(c: &mut Chain, cid: ContractId, arbiters: [MemberId; 2], epoch: u64) {
    for a in arbiters {
        c.ok(Tx::ArbAttest { contract: cid, arbiter: a, amount: 9999.0 }, &[key(a as usize)]);
    }
    c.goto(epoch);
    assert!(c.st.contracts[&cid].arb_awarded, "the sweep minted the award");
}

/// The row the award opened, the one contract booked between `from` and the
/// next id with the loser as debtor and the buyer as creditor.
fn award_row(c: &Chain, from: ContractId, loser: MemberId, buyer: MemberId) -> Contract {
    let rows: Vec<&Contract> =
        c.st.contracts
            .range(from..)
            .map(|(_, r)| &**r)
            .filter(|r| r.debtor == loser && r.creditor == buyer)
            .collect();
    assert_eq!(rows.len(), 1, "the award opened one row: {rows:?}");
    rows[0].clone()
}

/// **The loser a seed member**: its debt is a fixed hold on the arcs the
/// other seed member's stake gave it, read by today's forward search that
/// leaves its own seed arc out (`State::cover_reader`), and reserved by
/// `flow::reserve_up_to` on the same seeds.
#[test]
fn an_award_against_a_seed_member_is_a_fixed_hold_and_the_boundary_holds() {
    let mut c = Chain::founded(2, 3);
    c.back(1, 0, SEED);
    c.back(0, 2, SEED);
    let arbiters = [3, 4];
    let cid = paid_under_panel(&mut c, 0, 2, MATURITY - 10, arbiters);
    let close = c.st.epoch + MATURITY - 9;
    let mut control = c.clone_for_control();
    control.goto(close);
    let minted = c.st.next_contract;
    attest_and_close(&mut c, cid, arbiters, close);
    let row = award_row(&c, minted, 0, 2);
    assert!(row.covered_part() > 0, "the seed member's cover carries part of it: {row:?}");
    assert!(row.pooled == 0 && !row.held.edges.is_empty(), "a seed member's own debt is a fixed hold: {row:?}");
    assert_eq!(
        c.st.members[&2].pos,
        control.st.members[&2].pos + State::to_minor(AWARD) - row.uncovered,
        "the buyer is paid the cover and the loser's balance at once"
    );
}

/// **A buyer whose leave falls due inside the window**: paid in full, it
/// asks to leave and waits the whole delay, which ends before the panel's
/// window does; its leaving is refused until the award is minted
/// (`ET_LIF_OPEN_PANEL`), so the award pays a member that is still there.
#[test]
fn a_buyer_that_asked_to_leave_is_paid_the_award_and_the_boundary_holds() {
    let mut c = Chain::founded(1, 4);
    c.back(0, 1, SEED);
    c.back(0, 2, SEED);
    let arbiters = [3, 4];
    let window = EXIT_DELAY_EPOCHS + 5;
    let opened = c.st.epoch;
    let cid = paid_under_panel(&mut c, 2, 1, window, arbiters);
    c.ok(Tx::Exit { member: 1 }, &[key(1)]);
    c.goto(c.st.epoch + EXIT_DELAY_EPOCHS);
    assert!(c.st.epoch <= opened + window, "fixture: the leave falls due inside the window");
    c.err(Tx::Exit { member: 1 }, &[key(1)], ET_LIF_OPEN_PANEL);
    let close = opened + window + 1;
    let mut control = c.clone_for_control();
    control.goto(close);
    let minted = c.st.next_contract;
    attest_and_close(&mut c, cid, arbiters, close);
    assert_eq!(c.status(1), MemberStatus::Active, "the buyer is still there");
    let row = award_row(&c, minted, 2, 1);
    assert!(row.covered_part() > 0, "the loser's cover carries it: {row:?}");
    assert_eq!(
        c.st.members[&1].pos,
        control.st.members[&1].pos + State::to_minor(AWARD) - row.uncovered,
        "and is paid at once"
    );
}

/// **A default of the loser's on the same boundary**: the loser's other
/// covered debt falls due unpaid at the epoch the window closes, so the sweep
/// marks it and lends its legs in the same pass that mints the award, the
/// award between them (`sweep_cranks`: `mark_expired`, then `arb_award`,
/// then the levy).
#[test]
fn an_award_on_the_boundary_a_default_of_the_losers_falls_on_holds() {
    let mut c = Chain::founded(1, 4);
    c.back(0, 1, SEED);
    c.back(0, 2, SEED);
    c.back(0, 3, SEED);
    let arbiters = [3, 4];
    let opened = c.st.epoch;
    let cid = paid_under_panel(&mut c, 2, 1, MATURITY, arbiters);
    let due = c.lend(3, 2, 300.0);
    assert_eq!(c.st.contracts[&due].maturity_epoch, opened + MATURITY, "fixture: due as the window closes");
    let close = opened + MATURITY + 1;
    let minted = c.st.next_contract;
    attest_and_close(&mut c, cid, arbiters, close);
    assert_eq!(c.st.contracts[&due].status, ContractStatus::Expired, "the loser's debt defaulted at the boundary");
    let row = award_row(&c, minted, 2, 1);
    assert_eq!(row.original, State::to_minor(AWARD), "and the award was minted beside it");
}

/// **A loser paying part from its negative debt**: it holds 40.00 from a
/// sale of its own, so the award spends that first and draws cover for the
/// rest (`spend_newest`, then the reservation).
#[test]
fn an_award_paid_part_from_the_losers_balance_and_part_covered_holds() {
    let mut c = Chain::founded(1, 5);
    c.back(0, 1, SEED);
    c.back(0, 2, SEED);
    c.back(0, 3, SEED);
    let arbiters = [4, 5];
    let cid = paid_under_panel(&mut c, 2, 1, MATURITY - 10, arbiters);
    c.lend(2, 3, 40.0);
    assert_eq!(c.st.members[&2].pos, State::to_minor(40.0), "fixture: the loser holds 40.00");
    let close = c.st.epoch + MATURITY - 9;
    let mut control = c.clone_for_control();
    control.goto(close);
    let minted = c.st.next_contract;
    attest_and_close(&mut c, cid, arbiters, close);
    let row = award_row(&c, minted, 2, 1);
    assert_eq!(row.original, State::to_minor(AWARD - 40.0), "the rest past the balance is the row");
    assert!(row.covered_part() > 0, "and the loser's cover carries it: {row:?}");
    assert_eq!(c.st.members[&2].pos, 0, "the balance went first");
    assert_eq!(
        c.st.members[&1].pos,
        control.st.members[&1].pos + State::to_minor(AWARD) - row.uncovered,
        "the buyer is paid the balance and the cover at once"
    );
}
