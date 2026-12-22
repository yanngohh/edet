//! **A seller seats on its buyers' reach.**
//!
//! A seat is a reservation of flow from the seed to its sponsor, and a member
//! who only sells has no path from the seed: a stake is capped by what the
//! creditor may confer, so a pure seller's every sale stakes nothing. Where a
//! trade seats one newcomer beside such a seller and nobody who signed it has
//! reach, the ledger holds the seat on a member who OWES the seller — whose
//! signature on that obligation is what names the shop — and the seller gains
//! no standing by it.
//!
//! Bounded per party on both sides: one live seat per (seller, buyer), and the
//! buyer keeps as many seats as sellers hold on it. Every probe drives
//! `Chain`, so the whole audit and both caches run after each transition, and
//! each names the mutation that bites.

mod common;
use common::*;
use edet_kernel::constants as k;
use edet_state::errors::*;
use edet_state::tx::Tx;
use edet_state::types::*;

/// One bond unit at the genesis parameters: 0.01 x 1,000.
const UNIT: f64 = 10.0;

fn stranger(tag: u8, n: u32) -> Key {
    let mut k = [tag; 32];
    k[0..4].copy_from_slice(&n.to_be_bytes());
    k
}

/// `seller` sells to a key with no row, signed by the two of them only.
fn sell_to_newcomer(c: &mut Chain, seller: MemberId, k: Key) -> Res<()> {
    c.apply(
        Tx::Sale {
            seller: Party::Member(seller),
            buyer: Party::Key(k),
            amount: 1.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[k, key(seller as usize)],
    )
}

/// A founder (0), a buyer the founder backs (1), and a shop that only sells
/// (2), which the buyer owes 10.00.
fn shop_with_one_buyer(backing: f64) -> Chain {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, backing);
    c.lend(2, 1, 10.0);
    assert_eq!(c.st.seat_reach(2), 0.0, "a member who only sells has no reach");
    c
}

/// **A shop with no reach seats a newcomer on the reach of a member who owes
/// it, and gains nothing by it.** Without a buyer, the same trade is refused.
///
/// Mutation that bites: drop the `Due::Drawn` branch in `bond::due_with_cache`;
/// the shop's trade is refused `ET-BND-001` exactly as with no buyer.
#[test]
fn a_shop_with_no_reach_seats_a_newcomer_on_a_buyers_reach() {
    let mut lone = Chain::founded(1, 2);
    lone.back(0, 1, 500.0);
    assert!(sell_to_newcomer(&mut lone, 2, stranger(0x51, 0)).is_err(), "a shop nobody owes seats nobody");

    let mut c = shop_with_one_buyer(500.0);
    let (reach, cap, enc) = (c.st.seat_reach(1), c.cap(1), c.st.members[&1].bond_enc());
    sell_to_newcomer(&mut c, 2, stranger(0x51, 1)).expect("the shop brings its customer in");
    let row = c.st.next_member - 1;

    let seat = c.st.members[&row].seat.clone().expect("the row records what bought it");
    assert_eq!((seat.sponsor, seat.drawn_for), (1, Some(2)), "held on the buyer, drawn for the shop");
    assert_eq!(c.st.members[&1].drawn.get(&2), Some(&row), "and the buyer records it");
    assert_eq!(c.st.seat_reach(1), reach - UNIT, "one bond unit of the buyer's reach");
    assert_eq!(c.cap(1), cap, "and none of what the buyer may borrow");
    assert_eq!(c.st.members[&1].bond_enc(), enc, "no work bond on a party who signed nothing");
    assert_eq!(c.st.members[&2].bond_enc(), 0);
    assert_eq!((c.st.seat_reach(2), c.cap(2)), (0.0, 0.0), "the shop gains no reach and no capacity");
    assert!(c.st.members[&row].seat_slot, "the seat paid for the newcomer's one self-act");
}

/// **One live seat per (seller, buyer).** A second newcomer at the same shop
/// is refused until another member owes it, and is then held on that one.
///
/// Mutation that bites: drop `m.drawn.contains_key(&party)` from
/// `State::draw_candidates`; the second newcomer is seated on the first buyer,
/// overwriting its record, and invariant 7 halts on the seat nobody records.
#[test]
fn a_seller_holds_one_live_seat_per_buyer() {
    let mut c = Chain::founded(1, 3);
    c.back(0, 1, 500.0);
    c.back(0, 3, 500.0);
    c.lend(2, 1, 10.0);
    sell_to_newcomer(&mut c, 2, stranger(0x52, 0)).expect("the first is held on the buyer");
    assert!(sell_to_newcomer(&mut c, 2, stranger(0x52, 1)).is_err(), "a second draw on the same buyer is refused");
    assert_eq!(c.st.members[&1].drawn.len(), 1);

    c.lend(2, 3, 10.0);
    sell_to_newcomer(&mut c, 2, stranger(0x52, 2)).expect("a second buyer carries a second seat");
    let row = c.st.next_member - 1;
    assert_eq!(c.st.members[&row].seat.as_ref().map(|s| s.sponsor), Some(3));
}

/// **A buyer keeps as many seats as sellers hold on it.** Seven shops a
/// buyer with five units of reach owes: two draws are taken, the third is
/// refused, and the buyer can still seat three rows itself.
///
/// Mutation that bites: make the reserve `drawn + 1` in
/// `State::can_draw_minor`; three draws go through and the buyer is left
/// holding two seats against three held on it.
#[test]
fn a_buyer_keeps_as_many_seats_as_sellers_hold_on_it() {
    let shops: Vec<MemberId> = (2..9).collect();
    let mut c = Chain::founded(1, 1 + shops.len());
    c.back(0, 1, 5.0 * UNIT);
    for &s in &shops {
        c.lend(s, 1, 1.0);
    }
    let seated = shops
        .iter()
        .enumerate()
        .filter(|&(i, &s)| sell_to_newcomer(&mut c, s, stranger(0x53, i as u32)).is_ok())
        .count();
    let held = c.st.members[&1].drawn.len();
    assert_eq!((seated, held), (2, 2), "two of five units drawn, and no more");
    assert!(
        c.st.seat_reach(1) >= UNIT * held as f64,
        "the buyer keeps at least what sellers hold on it: {} against {held}",
        c.st.seat_reach(1)
    );
}

/// **A signer with reach pays before any buyer is drawn**, so a draw never
/// spends a seat a co-signer offered.
///
/// Mutation that bites: ask the draw before the signers in
/// `bond::due_with_cache`; the seat lands on the buyer.
#[test]
fn a_signer_with_reach_pays_before_a_buyer_is_drawn() {
    let mut c = Chain::founded(1, 3);
    c.back(0, 1, 500.0);
    c.back(0, 3, 500.0);
    c.lend(2, 1, 10.0);
    let k = stranger(0x54, 0);
    c.ok(
        Tx::Sale {
            seller: Party::Member(2),
            buyer: Party::Key(k),
            amount: 1.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[k, key(2), key(3)],
    );
    let row = c.st.next_member - 1;
    let seat = c.st.members[&row].seat.clone().unwrap();
    assert_eq!((seat.sponsor, seat.drawn_for), (3, None), "the co-signer sponsors it");
    assert!(c.st.members[&1].drawn.is_empty(), "and the buyer is not drawn");
}

/// **A drawn row seats nobody.** It gains no reach by being seated, so a farm
/// behind one accomplice buyer is one row per shop the buyer owes, and the
/// rows it seated draw nothing further.
///
/// Mutation that bites: none in the draw — this is the seat bound's own
/// property, asserted where a draw could have broken it.
#[test]
fn a_drawn_row_seats_nobody() {
    let mut c = shop_with_one_buyer(500.0);
    sell_to_newcomer(&mut c, 2, stranger(0x55, 0)).unwrap();
    let row = c.st.next_member - 1;
    assert_eq!(c.st.seat_reach(row), 0.0);
    assert!(sell_to_newcomer(&mut c, row, stranger(0x55, 1)).is_err(), "nobody owes the new row");
}

/// **Retiring a drawn row gives the buyer its seat and its room back.** The
/// newcomer repays the shop, the row stands empty for the retention window
/// and is found empty, and the sweep a whole exit delay later takes the
/// record with the seat.
///
/// Mutation that bites: drop the `drawn.remove` in `apply::retire_row`;
/// invariant 7 halts the sweep, because the buyer's record names a row that
/// is gone.
#[test]
fn retiring_a_drawn_row_gives_the_buyer_its_room_back() {
    let mut c = shop_with_one_buyer(500.0);
    let k = stranger(0x56, 0);
    let contract = c.st.next_contract;
    sell_to_newcomer(&mut c, 2, k).unwrap();
    let row = c.st.next_member - 1;
    c.ok(Tx::repayment(row, 2, 1.0), &[k, key(2)]);
    assert_eq!(c.st.contracts[&contract].status, ContractStatus::Settled);

    c.goto(c.st.epoch + k::ROW_RETENTION_EPOCHS + 1);
    let found = c.st.members[&row].empty_since.expect("the row is found empty");
    c.goto(found + edet_state::count::EXIT_DELAY_EPOCHS);
    assert!(!c.st.members.contains_key(&row), "the empty row is retired");
    assert!(c.st.members[&1].drawn.is_empty(), "and the buyer's record with it");
}
