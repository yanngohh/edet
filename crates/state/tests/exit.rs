//! **An exit is two acts** (`apply::exit`): the first `Exit` asks to leave
//! and records when the exit falls due (`Member.exit_at`), the second leaves
//! no earlier than that, on every check a member leaving answers, and a
//! `Stay` calls a pending exit off. The wait is the longest window an
//! offline purchase carries past the epoch of its pass, and one epoch
//! (`count::EXIT_DELAY_EPOCHS`): every purchase a seller took offline on a
//! pass read before the request reaches the ledger while its buyer is still
//! there to owe it.

mod common;
use common::*;
use edet_kernel::constants as k;
use edet_state::count::{EXIT_DELAY_EPOCHS, OFFLINE_WINDOW_EPOCHS};
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

fn minor(x: f64) -> u64 {
    State::to_minor(x)
}

fn signed(seller: MemberId, buyer: MemberId) -> [Key; 2] {
    [key(buyer as usize), key(seller as usize)]
}

/// **An offline purchase as its buyer signs it**, for a buyer with no
/// standing: an IOU from the start (an empty stretch at the bottom of its
/// count), under a pass read at `pass_epoch`.
fn offline(seller: MemberId, buyer: MemberId, amount: f64, pass_epoch: u64) -> Tx {
    Tx::Sale {
        seller: Party::Member(seller),
        buyer: Party::Member(buyer),
        amount,
        maturity_epochs: MATURITY,
        arb: None,
        offline: Some(OfflineTerms { pass_epoch, stretch: Stretch { lo: 0, hi: 0 } }),
    }
}

/// **An exit requested after a pass lets no offline purchase be refused.**
/// A buyer with no standing is read a pass and buys 80.00 from a seller with
/// no node answering, the purchase held for twenty epochs; it asks to leave
/// before the purchase reaches the ledger. The purchase is booked inside its
/// window, the seller holds its IOU, and the buyer, owing it, has not left.
///
/// Mutation that bites: let the first `Exit` leave at once (skip the request
/// in `apply::exit`); the purchase reaches a buyer that has left and is
/// refused.
#[test]
fn an_exit_requested_after_a_pass_lets_no_offline_purchase_be_refused() {
    let mut c = Chain::founded(1, 2);
    let (buyer, seller) = (1u64, 2u64);
    c.back(0, seller, 50.0);
    assert_eq!(c.st.capacity_of_minor(buyer), 0, "fixture: a buyer with no standing");
    let pass_epoch = c.st.epoch;
    let held = (c.tx_id(), c.st.epoch + 20);
    c.ok(Tx::Exit { member: buyer }, &[key(buyer as usize)]);
    let row = c.st.next_contract;
    assert_eq!(
        c.apply_raw(offline(seller, buyer, 80.0, pass_epoch), held.0, held.1, &signed(seller, buyer)),
        Ok(()),
        "the purchase reaches the ledger inside its window and the exit is still pending"
    );
    assert_eq!(c.st.contracts[&row].uncovered, minor(80.0), "the seller holds its IOU");
    assert_ne!(c.status(buyer), MemberStatus::Exited, "and the buyer, owing it, has not left");
}

/// **The wait outlasts the longest window a pass read before the request
/// can carry a purchase in.** The pass is read in the epoch the request is
/// ordered in, and the purchase signed under it names the last epoch the
/// ledger takes it in (`count::OFFLINE_WINDOW_EPOCHS` past the pass). In that
/// epoch the second `Exit` is still early and changes nothing, and the
/// purchase is booked after it; once the exit falls due, the buyer owes the
/// purchase and may not leave until it is paid.
///
/// Mutation that bites: `EXIT_DELAY_EPOCHS` one shorter
/// (`OFFLINE_WINDOW_EPOCHS` alone); the second `Exit` leaves in the
/// purchase's last epoch and the purchase is refused.
#[test]
fn the_wait_outlasts_the_last_epoch_a_pass_read_at_the_request_carries_a_purchase() {
    let mut c = Chain::founded(1, 2);
    let (buyer, seller) = (1u64, 2u64);
    c.back(0, seller, 50.0);
    let asked = c.st.epoch;
    c.ok(Tx::Exit { member: buyer }, &[key(buyer as usize)]);
    assert_eq!(c.st.members[&buyer].exit_at, Some(asked + EXIT_DELAY_EPOCHS), "the exit falls due after the wait");
    let last = asked + OFFLINE_WINDOW_EPOCHS;
    let held = c.tx_id();

    c.goto(last);
    c.err(Tx::Exit { member: buyer }, &[key(buyer as usize)], ET_LIF_EXIT_NOT_DUE);
    assert_eq!(c.st.members[&buyer].exit_at, Some(asked + EXIT_DELAY_EPOCHS), "a refused second act moves nothing");
    let row = c.st.next_contract;
    assert_eq!(
        c.apply_raw(offline(seller, buyer, 80.0, asked), held, last, &signed(seller, buyer)),
        Ok(()),
        "booked in the last epoch of its window"
    );
    assert_eq!(c.st.contracts[&row].debtor, buyer);

    c.goto(asked + EXIT_DELAY_EPOCHS);
    c.err(Tx::Exit { member: buyer }, &[key(buyer as usize)], ET_LIF_OUTSTANDING_DEBT);
    assert_eq!(c.status(buyer), MemberStatus::Active, "owing the purchase, it stays until it pays");
}

/// **A member with an exit pending trades as before, and leaves once the
/// wait has run**: it buys and sells, a second `Exit` before the exit falls
/// due is refused and changes nothing, and at the epoch it falls due, owing
/// nothing, it leaves.
///
/// Mutation that bites: compare the epoch with `>` in `apply::exit` (the exit
/// is refused at the epoch it falls due), or refuse a member with an exit
/// pending in `sale::sale` (its purchase is refused).
#[test]
fn a_member_with_an_exit_pending_trades_and_leaves_once_the_wait_has_run() {
    let mut c = Chain::founded(1, 2);
    let (me, other) = (1u64, 2u64);
    c.back(0, me, 200.0);
    c.back(0, other, 200.0);
    let asked = c.st.epoch;
    c.ok(Tx::Exit { member: me }, &[key(me as usize)]);

    // It buys, and pays the purchase down by selling.
    let row = c.lend(other, me, 50.0);
    c.repay(row, 50.0);
    assert_eq!(c.st.members[&me].debt_out, 0, "it bought and paid");
    c.err(Tx::Exit { member: me }, &[key(me as usize)], ET_LIF_EXIT_NOT_DUE);

    c.goto(asked + EXIT_DELAY_EPOCHS - 1);
    c.err(Tx::Exit { member: me }, &[key(me as usize)], ET_LIF_EXIT_NOT_DUE);
    c.goto(asked + EXIT_DELAY_EPOCHS);
    c.ok(Tx::Exit { member: me }, &[key(me as usize)]);
    assert_eq!(c.status(me), MemberStatus::Exited);
    assert_eq!(c.st.members[&me].exit_at, None, "an exit leaves nothing pending");
}

/// **A member calls its exit off with `Stay`**, signed by itself and bonded:
/// the exit is no longer pending, a second `Stay` is refused, and a later
/// request starts a new wait from its own epoch.
///
/// Mutation that bites: drop the `ET-LIF-006` refusal in `apply::stay` (the
/// second `Stay` applies), or price `Stay` at zero in `bond::bond_multiple`
/// (a request and a call-off cycle for free).
#[test]
fn a_stay_calls_a_pending_exit_off_once_and_is_bonded() {
    let mut c = Chain::founded(1, 2);
    let me = 1u64;
    c.back(0, me, 200.0);
    c.err(Tx::Stay { member: me }, &[key(me as usize)], ET_LIF_NO_EXIT);
    c.ok(Tx::Exit { member: me }, &[key(me as usize)]);
    c.err(Tx::Stay { member: me }, &[key(0)], ET_MEM_NOT_SIGNER);
    assert!(edet_state::bond::bond_multiple(&c.st, &Tx::Stay { member: me }) > 0.0, "a call-off is bonded");
    c.ok(Tx::Stay { member: me }, &[key(me as usize)]);
    assert_eq!(c.st.members[&me].exit_at, None, "no exit pending");
    c.err(Tx::Stay { member: me }, &[key(me as usize)], ET_LIF_NO_EXIT);

    c.goto(c.st.epoch + 3);
    let asked = c.st.epoch;
    c.ok(Tx::Exit { member: me }, &[key(me as usize)]);
    assert_eq!(c.st.members[&me].exit_at, Some(asked + EXIT_DELAY_EPOCHS), "a new wait, from the new request");
}

/// **A row with a party that has left moves no date** (`apply::extend`).
/// What a debtor pays on an IOU owed to a member that has left goes to the
/// reserve, so that member's signature consents for nobody who loses by the
/// date. While the creditor is here, it and the debtor move the date; once it
/// has left, the same two signatures are refused and the date stands.
///
/// Mutation that bites: drop the check of the parties' status in
/// `apply::extend` (the second extension applies and the date moves).
#[test]
fn a_row_with_a_party_that_has_left_moves_no_date() {
    let mut c = Chain::founded(1, 2);
    let (debtor, creditor) = (1u64, 2u64);
    c.back(0, creditor, 50.0);
    let row = c.lend(creditor, debtor, 40.0);
    // Standing for the debtor's bond, the IOU booked uncovered before it.
    c.back(0, debtor, 50.0);
    assert_eq!(c.st.contracts[&row].community_part(), 0, "fixture: an IOU owing the community nothing");
    let due = c.st.contracts[&row].maturity_epoch;
    let both = [key(debtor as usize), key(creditor as usize)];
    c.ok(Tx::Extend { contract: row, new_maturity_epoch: due + 1 }, &both);

    c.ask_to_leave(creditor, &[key(creditor as usize)]);
    c.ok(Tx::Exit { member: creditor }, &[key(creditor as usize)]);
    assert_eq!(c.status(creditor), MemberStatus::Exited, "fixture: the creditor has left");
    c.err(Tx::Extend { contract: row, new_maturity_epoch: due + 60 }, &both, ET_CTR_BAD_STATE);
    assert_eq!(c.st.contracts[&row].maturity_epoch, due + 1, "the date stands");
}

/// A deterministic draw for the interleavings below.
struct Draw(u64);

impl Draw {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }

    /// A value in `lo..=hi`, at either end one time in three.
    fn between(&mut self, lo: u64, hi: u64) -> u64 {
        match self.next() % 6 {
            0 => lo,
            1 => hi,
            _ => lo + self.next() % (hi - lo + 1),
        }
    }
}

/// What happens in one epoch of an interleaving.
#[derive(Clone, Copy, Debug)]
enum Event {
    /// An offline purchase reaches the ledger: its pass's epoch, its window's
    /// last epoch, its amount in whole units.
    Purchase { pass_epoch: u64, not_after: u64, amount: u64 },
    /// The buyer's wallet sends a second `Exit`.
    Exit,
}

/// **No offline purchase a pass read before the request carries is refused,
/// however it interleaves with the exit**: over 96 draws, a buyer with no
/// standing is read passes in the epochs up to its request, signs up to four
/// purchases under them, each with a window anywhere up to the longest the
/// ledger takes, delivered in any epoch of its window, and its wallet sends
/// the second `Exit` in any epoch from the request to past the wait, in any
/// order with the purchases inside an epoch. One draw in four is the latest
/// purchase alone: read at the request, signed in the pass's last epoch with
/// the longest window, and delivered in that window's last epoch just after
/// the second `Exit`. Every purchase is booked; the second `Exit` is refused
/// as early before the exit falls due, refused for what the buyer owes after
/// it where a purchase was booked, and leaves where none was.
///
/// Mutation that bites: `EXIT_DELAY_EPOCHS` one shorter; in the draws of
/// the latest purchase alone the second `Exit` falls due ahead of it, the
/// buyer leaves owing nothing, and the purchase is refused.
#[test]
fn no_offline_purchase_signed_before_the_request_is_refused_in_any_interleaving() {
    let mut exits = 0;
    let mut booked = 0;
    for seed in 0..96u64 {
        let mut d = Draw(seed ^ 0x9E37_79B9_7F4A_7C15);
        let mut c = Chain::founded(1, 2).cold_audit_only();
        let (buyer, seller) = (1u64, 2u64);
        c.back(0, seller, 50.0);
        // The bond is no part of this: the seller pays every purchase's.
        c.st.params.bond_free_allowance = 1_000;
        let start = c.st.epoch;
        let asked = start + d.between(0, 4);
        let mut events: Vec<(u64, u64, Event)> = Vec::new();
        if seed % 4 == 0 {
            let last = asked + OFFLINE_WINDOW_EPOCHS;
            events.push((last, 0, Event::Exit));
            events.push((last, 1, Event::Purchase { pass_epoch: asked, not_after: last, amount: 1 }));
        }
        for _ in 0..if seed % 4 == 0 { 0 } else { d.between(0, 4) } {
            // Read at or before the request, signed while the pass lives, sent
            // with as long a window as an offline purchase may carry, and
            // delivered in any epoch of it from the request on.
            let pass_epoch = d.between(start, asked);
            let signed_at = d.between(pass_epoch, pass_epoch + k::MAX_PASS_LIFE_EPOCHS);
            let not_after = d.between(signed_at.max(asked), pass_epoch + OFFLINE_WINDOW_EPOCHS);
            let at = d.between(signed_at.max(asked), not_after);
            events.push((at, d.next(), Event::Purchase { pass_epoch, not_after, amount: 1 + d.next() % 50 }));
        }
        for _ in 0..if seed % 4 == 0 { 0 } else { d.between(1, 6) } {
            let at = d.between(asked, asked + EXIT_DELAY_EPOCHS + 2);
            events.push((at, d.next(), Event::Exit));
        }
        events.sort_by_key(|&(at, order, _)| (at, order));

        c.goto(asked);
        c.ok(Tx::Exit { member: buyer }, &[key(buyer as usize)]);
        let due = asked + EXIT_DELAY_EPOCHS;
        for (at, _, event) in events {
            c.goto(at);
            match event {
                Event::Purchase { pass_epoch, not_after, amount } => {
                    let id = c.tx_id();
                    let tx = offline(seller, buyer, amount as f64, pass_epoch);
                    assert_eq!(
                        c.apply_raw(tx, id, not_after, &signed(seller, buyer)),
                        Ok(()),
                        "seed {seed}: a purchase under a pass read at {pass_epoch}, its window to {not_after}, \
                         delivered at {at}, the exit asked at {asked}"
                    );
                    booked += 1;
                }
                Event::Exit => {
                    let owes = c.st.members[&buyer].debt_out > 0;
                    let left = c.status(buyer) == MemberStatus::Exited;
                    let want = if left {
                        Err(Error(ET_MEM_NOT_ACTIVE))
                    } else if at < due {
                        Err(Error(ET_LIF_EXIT_NOT_DUE))
                    } else if owes {
                        Err(Error(ET_LIF_OUTSTANDING_DEBT))
                    } else {
                        Ok(())
                    };
                    let got = c.apply(Tx::Exit { member: buyer }, &[key(buyer as usize)]);
                    assert_eq!(got, want, "seed {seed}: the second Exit at {at}, due at {due}");
                    exits += usize::from(got.is_ok());
                }
            }
        }
    }
    assert!(booked > 100 && exits > 0, "the draws booked purchases ({booked}) and saw buyers leave ({exits})");
}

/// **The audit holds a pending exit to what a request can write**: on a
/// member that has not left, and due no later than the wait from today.
///
/// Mutation that bites: drop `exit_row` from `invariants::audit_inner`, or
/// leave `exit_at` set on the second act in `apply::exit` (a member that left
/// keeps an exit pending, and the audit of the next block refuses it).
#[test]
fn the_audit_holds_a_pending_exit_to_what_a_request_writes() {
    let mut c = Chain::founded(1, 2);
    let me = 1u64;
    c.ok(Tx::Exit { member: me }, &[key(me as usize)]);
    assert!(edet_state::invariants::audit(&c.st).is_ok(), "a request is a state that can exist");

    let mut later = c.st.clone();
    later.members.get_mut(&me).expect("the member").exit_at = Some(c.st.epoch + EXIT_DELAY_EPOCHS + 1);
    assert!(edet_state::invariants::audit(&later).is_err(), "due later than any request today writes");

    c.exit_falls_due(me);
    c.ok(Tx::Exit { member: me }, &[key(me as usize)]);
    assert_eq!(c.status(me), MemberStatus::Exited);
    let mut left = c.st.clone();
    left.members.get_mut(&me).expect("the member").exit_at = Some(c.st.epoch);
    assert!(edet_state::invariants::audit(&left).is_err(), "an exit pending on a member that has left");
}
