//! **A newcomer's first purchase is covered by the member that invites it.**
//!
//! A key with no account buying from a member is seated by that trade, and
//! the member that seats it stands behind the purchase: what it may confer, up
//! to the amount, is staked on the newcomer (`sale::guarantee`), the row is
//! covered as far as the stake carries, and it names the inviter as its
//! guarantor. A default on it lands on the inviter (`loss::substitute`): the
//! inviter holds the piece and owes the leg, paid from its own negative debt
//! first, and the seed members whose arcs carried the draw pay nothing. So the
//! responsibility stays between the two who signed, and nothing is lent that
//! the inviter could not have staked by hand: a member minting invitees draws
//! its own capacity once.
//!
//! Every probe drives `Chain`, so the whole audit and both caches run after
//! each transition, and each names the mutation that bites. Figures read
//! after an epoch has passed are read against the gross cut of the same
//! state, since every stake decays with the epoch and no hold does.

mod common;
use common::*;
use edet_kernel::constants as k;
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

/// `inviter` sells `amount` on the chain's term to a key with no row, signed
/// by the two of them. Returns the row seated for the key and the purchase.
fn invite(c: &mut Chain, inviter: MemberId, k: Key, amount: f64) -> (MemberId, ContractId) {
    let row = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(inviter),
            buyer: Party::Key(k),
            amount,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[k, key(inviter as usize)],
    );
    (c.st.key_index[&k], row)
}

/// What `id` owes the community as legs, major units.
fn legs(c: &Chain, id: MemberId) -> f64 {
    State::from_minor(
        c.st.contracts
            .values()
            .filter(|x| x.debtor == id && x.owed == Owed::Community && x.outstanding > 0)
            .filter(|x| matches!(x.status, ContractStatus::Active | ContractStatus::Expired))
            .map(|x| x.community_part())
            .sum(),
    )
}

/// `buyer` spends `amount` of its negative debt at `seller`: a purchase paid
/// whole from a balance, no term, which is how a receipt is passed on.
fn spend(c: &mut Chain, buyer: (MemberId, Key), seller: (MemberId, Key), amount: f64) {
    c.ok(
        Tx::Sale {
            seller: Party::Member(seller.0),
            buyer: Party::Member(buyer.0),
            amount,
            maturity_epochs: 0,
            arb: None,
            offline: None,
        },
        &[seller.1, buyer.1],
    );
}

/// **The invitation stakes the newcomer and covers the purchase**, as far as
/// the inviter's capacity reaches, paid to the inviter at once.
///
/// Mutation that bites: drop the stake in `sale::sale`'s guarantee branch;
/// the newcomer has no path from the seed and the row is an IOU.
#[test]
fn a_newcomers_first_purchase_is_covered_by_the_member_that_invites_it() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, 500.0);
    let (n, row) = invite(&mut c, 1, stranger_key(1), 300.0);

    let ct = c.st.contracts[&row].clone();
    assert!(ct.covered && ct.uncovered == 0, "covered whole: {ct:?}");
    assert_eq!(ct.guarantor, Some(1), "and the row names the inviter");
    assert_eq!(
        c.st.edges.get(&(1, n as usize)).copied(),
        Some(State::to_minor(300.0)),
        "the inviter staked the newcomer the purchase"
    );
    assert_eq!(c.st.members[&1].pos, State::to_minor(300.0), "paid at once, in new negative debt");
    assert_eq!(c.st.gross_capacity_of_set(&[n]), 300.0, "the newcomer's standing is the stake");
    assert_eq!(c.cap(n), 0.0, "drawn whole by the purchase");
    assert_eq!(c.cap(1), 200.0, "out of the inviter's own");
}

/// **The guarantee reaches as far as the inviter may confer**: its capacity,
/// or its declaration for a seed member. The rest is the IOU any sale past
/// capacity leaves.
///
/// Mutation that bites: stake the purchase uncapped; a member backed for 200
/// covers 1,000.
#[test]
fn the_guarantee_reaches_as_far_as_the_inviter_may_confer() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, 200.0);
    let (_, row) = invite(&mut c, 1, stranger_key(1), 1000.0);
    let ct = &c.st.contracts[&row];
    assert_eq!((State::from_minor(ct.covered_part()), State::from_minor(ct.uncovered)), (200.0, 800.0));
    assert_eq!(ct.guarantor, Some(1), "guaranteed as far as it is covered");

    let mut c = Chain::founded(1, 1);
    let (_, row) = invite(&mut c, 0, stranger_key(2), SEED + 500.0);
    let ct = &c.st.contracts[&row];
    assert_eq!(
        (State::from_minor(ct.covered_part()), State::from_minor(ct.uncovered)),
        (SEED, 500.0),
        "a seed member confers its declaration"
    );
}

/// **Only the invitation carries it.** The newcomer's next purchase, from the
/// inviter or anybody, is covered by its own standing, which the inviter's
/// stake and whoever pays it after give it, and guaranteed by nobody; and a
/// member buying from a key it seats is covered by its own standing alone.
///
/// Mutation that bites: name the seller guarantor on every covered sale; the
/// row the newcomer buys on its own standing names the seller.
#[test]
fn the_invitation_is_the_one_purchase_an_inviter_stands_behind() {
    let mut c = Chain::founded(1, 3);
    c.back(0, 1, 500.0);
    c.back(0, 3, 300.0);
    let (n, first) = invite(&mut c, 1, stranger_key(1), 100.0);
    // Nothing is left of the stake while the first stands: an IOU.
    let second = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(n),
            amount: 50.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(1), stranger_key(1)],
    );
    let ct = &c.st.contracts[&second];
    assert!(!ct.covered && ct.guarantor.is_none(), "{ct:?}");
    // Paid, by selling to a member holding negative debt, the newcomer's
    // standing is the stake again, and its next purchase draws on that.
    c.lend(2, 3, 150.0);
    spend(&mut c, (2, key(2)), (n, stranger_key(1)), 150.0);
    assert_eq!(c.st.contracts[&first].status, ContractStatus::Settled);
    assert_eq!(c.st.contracts[&second].status, ContractStatus::Settled);
    assert_eq!(c.cap(n), 100.0, "the inviter's stake stands");
    let third = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(3),
            buyer: Party::Member(n),
            amount: 80.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(3), stranger_key(1)],
    );
    let ct = &c.st.contracts[&third];
    assert!(ct.covered && ct.guarantor.is_none(), "covered by its own standing, guaranteed by nobody: {ct:?}");

    // A member buying from a key it seats: its own standing, nobody's guarantee.
    let fourth = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Key(stranger_key(2)),
            buyer: Party::Member(3),
            amount: 100.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[stranger_key(2), key(3)],
    );
    let ct = &c.st.contracts[&fourth];
    assert!(ct.covered && ct.guarantor.is_none(), "{ct:?}");
}

/// **What an invitee leaves unpaid is the inviter's loss**: it holds the piece
/// and owes the leg, the seed member whose arc carried the draw owes nothing,
/// and the hold stays until the newcomer pays. In kind the piece nets nothing
/// while the leg stands; a payment of the newcomer's reaches the inviter and
/// pays its leg.
///
/// Mutation that bites: drop the guarantor branch in `loss::substitute`; the
/// leg lands on the seed member.
#[test]
fn what_an_invitee_leaves_unpaid_is_the_inviters_loss_and_not_the_seed_members() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, 500.0);
    let (n, row) = invite(&mut c, 1, stranger_key(1), 300.0);
    // The inviter spends what it was paid, at an honest seller.
    spend(&mut c, (1, key(1)), (2, key(2)), 300.0);
    assert_eq!(c.st.members[&2].pos, State::to_minor(300.0));
    c.default_on(row);

    let piece = c.st.contracts[&row].clone();
    assert_eq!((piece.creditor, piece.owed, piece.status), (1, Owed::Creditor, ContractStatus::Expired), "{piece:?}");
    assert_eq!(piece.guarantor, None, "the guarantee is spent");
    assert_eq!(piece.holds(), State::to_minor(300.0), "and the hold stays: the default is traced");
    assert_eq!(legs(&c, 1), 300.0, "the inviter owes the community what it covered");
    assert_eq!(c.st.members[&1].legs.len(), 1, "as the pair every substitution keeps");
    assert_eq!(legs(&c, 0), 0.0, "the seed member whose arc carried the draw owes nothing");
    assert!(c.st.members[&0].legs.is_empty());
    assert_eq!(c.cap(n), 0.0);
    assert!(
        (c.cap(1) - (c.st.gross_capacity_of_set(&[1]) - 300.0)).abs() < 1e-6,
        "the inviter's standing stays drawn until the newcomer pays: {} of {}",
        c.cap(1),
        c.st.gross_capacity_of_set(&[1])
    );
    // In kind, two signatures and no delivery: nothing, while the leg stands.
    c.err(repay_tx(&c.st, row, 300.0), &[stranger_key(1), key(1)], ET_CTR_NO_TERM_BOOKS);
    // By what the newcomer sells: its receipt pays the piece, which reaches
    // the inviter and pays its leg.
    spend(&mut c, (2, key(2)), (n, stranger_key(1)), 300.0);
    assert_eq!(c.st.contracts[&row].status, ContractStatus::Cured);
    assert_eq!(legs(&c, 1), 0.0, "paid by what reached the inviter");
    assert_eq!(c.st.committed_total(), 0.0);
    assert!(c.cap(n) > 0.0, "the newcomer's standing is back: the inviter's stake stands");
    assert_eq!(c.cap(n), c.st.gross_capacity_of_set(&[n]));
    assert_eq!(c.cap(1), c.st.gross_capacity_of_set(&[1]));
}

/// **An inviter still holding what it was paid pays the loss itself**, at the
/// default: its leg is written closed beside the piece, so the seed member's
/// arc the piece stands on is lifted at once, and stays lifted while the
/// newcomer owes, as it is once an inviter's leg is paid by selling; the hold
/// stays, and the inviter's own standing with it. It then holds a claim it
/// paid for: cured in kind, since no leg stands, and the room is back on
/// both sides.
///
/// Mutations that bite: write the guarantor's leg before its balance pays;
/// the inviter keeps 300 and owes 300. Write no leg where the balance pays the
/// share whole (`loss::substitution_leg` returning `None`); the seed member's
/// floor stays at 300 until the newcomer pays.
#[test]
fn an_inviter_holding_what_it_was_paid_pays_the_loss_itself() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, 500.0);
    let (n, row) = invite(&mut c, 1, stranger_key(1), 300.0);
    c.default_on(row);
    assert_eq!(c.st.members[&1].pos, 0, "the inviter's negative debt paid the loss at once");
    assert_eq!(legs(&c, 1), 0.0, "so it owes no leg");
    assert_eq!(c.st.contracts[&row].creditor, 1, "and holds the whole claim, which it paid itself");
    let held = State::to_minor(300.0);
    for wait in [0, 400] {
        c.goto(c.st.epoch + wait);
        assert_eq!(c.st.committed[&0], held, "{wait} epochs on: the hold stays on the seed member's arc");
        assert_eq!(c.st.seed_floor(0), 0, "{wait} epochs on: and stands against its seed no more");
        assert_eq!(
            c.st.seed_available(),
            vec![(0, State::to_minor(SEED) + held)],
            "{wait} epochs on: so the whole seed covers new credit beside it"
        );
        assert_eq!(c.cap(n), 0.0, "{wait} epochs on: the newcomer's standing stays consumed");
        assert!(
            (c.cap(1) - (c.st.gross_capacity_of_set(&[1]) - 300.0)).abs() < 1e-6,
            "{wait} epochs on: and so does the inviter's, by the hold"
        );
    }
    let pair = c.st.members[&1].legs.clone();
    assert_eq!(pair.len(), 1, "the pair every substitution keeps");
    assert_eq!(pair[0].1, row);
    assert_eq!(c.st.contracts[&pair[0].0].outstanding, 0, "its leg closed as it was written");
    assert!(c.st.members[&0].legs.is_empty());

    c.ok(repay_tx(&c.st, row, 300.0), &[stranger_key(1), key(1)]);
    assert_eq!(c.st.contracts[&row].status, ContractStatus::Cured);
    assert_eq!(c.st.committed_total(), 0.0);
    assert!(c.cap(n) > 0.0);
    assert_eq!(c.cap(n), c.st.gross_capacity_of_set(&[n]), "the newcomer's standing is back");
    assert_eq!(c.cap(1), c.st.gross_capacity_of_set(&[1]), "and so is the inviter's");
}

/// What `id` owes back to the levy, major units: what the levy lent of its
/// live legs.
fn owed_back(c: &Chain, id: MemberId) -> f64 {
    State::from_minor(
        c.st.contracts
            .values()
            .filter(|x| x.debtor == id && x.creditor == id && x.outstanding > 0)
            .filter(|x| matches!(x.status, ContractStatus::Active | ContractStatus::Expired))
            .map(|x| x.lent)
            .sum(),
    )
}

/// **An inviter's leg is lent like a seed member's**: paid by what it sells
/// within `k::LEG_TERMS` terms, else lent by the levy over the term after it
/// falls due, and then owed back by the inviter, in default on its own record
/// — no allowance, no `Exit` — while the piece stays the inviter's and holds
/// its standing. What the inviter sells next pays the holders back, and the
/// room clears as the leg is paid; the piece stays the inviter's claim on the
/// newcomer.
///
/// Mutations that bite: skip legs whose debtor declares no seed in
/// `sale::levy_legs`, and the leg stands owed to the community past its
/// term; close the leg at the levy, and the inviter owes nothing.
#[test]
fn the_levy_lends_an_inviter_the_leg_it_lets_fall_due_and_its_sales_pay_it_back() {
    let mut c = Chain::founded(1, 3);
    c.st.params.lapse = true;
    c.back(0, 1, 500.0);
    c.back(0, 3, 500.0);
    let (n, row) = invite(&mut c, 1, stranger_key(1), 300.0);
    spend(&mut c, (1, key(1)), (2, key(2)), 300.0);
    c.default_on(row);
    assert_eq!(legs(&c, 1), 300.0);

    c.goto(c.st.epoch + (k::LEG_TERMS + 1) * k::MIN_MATURITY_EPOCHS);
    assert_eq!(legs(&c, 1), 0.0, "fallen due unpaid, the leg is lent by the levy");
    assert_eq!(owed_back(&c, 1), 300.0, "and the inviter owes it back");
    assert_eq!(c.st.members[&1].rep.open_default, State::to_minor(300.0), "a defaulter on its own record");
    assert_eq!(edet_state::bond::free_remaining(&c.st, 1), 0, "its allowance withheld as any defaulter's");
    c.ask_to_leave(1, &[key(1)]);
    c.err(Tx::Exit { member: 1 }, &[key(1)], ET_LIF_OUTSTANDING_DEBT);
    assert_eq!(c.st.members[&2].levied, State::to_minor(300.0), "lent from the honest seller's negative debt");
    assert_eq!(c.st.members[&2].pos, 0);
    let piece = c.st.contracts[&row].clone();
    assert_eq!((piece.debtor, piece.creditor, piece.owed), (n, 1, Owed::Creditor), "the piece is the inviter's");
    assert_eq!(piece.holds(), State::to_minor(300.0), "holding the inviter's standing while the leg owes");

    // The inviter sells, and its receipt pays the holder back.
    c.ok(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(3),
            amount: 300.0,
            maturity_epochs: 300,
            arb: None,
            offline: None,
        },
        &[key(1), key(3)],
    );
    assert_eq!(owed_back(&c, 1), 0.0, "the inviter's sale paid the levy back");
    assert_eq!(c.st.members[&1].rep.open_default, 0, "and it is out of default");
    c.goto(c.st.epoch + 1);
    assert_eq!(c.st.members[&2].pos, State::to_minor(300.0), "the honest seller has it back");
    assert_eq!(
        c.st.seed_floor(0) + State::to_minor(300.0),
        c.st.committed[&0],
        "and the seed the piece stands on is lifted, the leg being paid: what stands is the buyer's purchase"
    );
    assert_eq!(c.st.contracts[&row].holds(), State::to_minor(300.0), "while the piece keeps N's standing consumed");
    assert_eq!(c.st.contracts[&row].outstanding, State::to_minor(300.0), "and N still owes the inviter the piece");
}

/// **A member minting invitees draws its own capacity once.** Each invitee
/// buys the inviter's whole capacity, the inviter spends the receipt at an
/// honest seller and the invitee never pays: the first draws it all, the
/// levy lends the leg from the honest seller's negative debt, and the
/// inviter owes it back, in default, while the piece holds its standing.
/// Every invitation after it is refused at the gate, since a defaulter has no
/// allowance and its standing is drawn, or covers nothing. Over any number of
/// rounds the honest seller lends the inviter's capacity once, and the
/// inviter owes that much back.
///
/// Mutations that bite: stake the purchase uncapped (`sale::guarantee`), and
/// a second round covers 500; free a piece's hold when the levy lends its
/// leg, and the inviter's capacity is back each round; close the leg at the
/// levy, and the inviter owes nothing.
#[test]
fn an_inviter_minting_invitees_draws_its_own_capacity_once() {
    let mut c = Chain::founded(1, 2);
    c.st.params.lapse = true;
    c.back(0, 1, 500.0);
    let mut drawn = 0.0;
    for round in 1..=4u8 {
        let nk = stranger_key(round);
        let row = c.st.next_contract;
        let tx = Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Key(nk),
            amount: 500.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        };
        match c.apply(tx, &[nk, key(1)]) {
            Ok(()) => {}
            Err(Error(ET_BOND_EXHAUSTED)) => {
                assert!(round > 1, "the first invitation is admitted");
                continue;
            }
            Err(e) => panic!("round {round}: {e:?}"),
        }
        let got = State::from_minor(c.st.contracts[&row].covered_part());
        drawn += got;
        if got > 0.0 {
            spend(&mut c, (1, key(1)), (2, key(2)), got);
        }
        c.default_on(row);
        c.goto(c.st.epoch + (k::LEG_TERMS + 1) * k::MIN_MATURITY_EPOCHS);
        assert_eq!(legs(&c, 1), 0.0, "round {round}: nothing the inviter left is owed to the community");
    }
    assert_eq!(drawn, 500.0, "the first invitee drew the inviter's whole capacity and the rest drew nothing");
    assert_eq!(
        State::from_minor(c.st.members[&2].levied),
        500.0,
        "what honest sellers lend an inviter over any number of rounds is its capacity, once"
    );
    assert_eq!(owed_back(&c, 1), 500.0, "and the inviter owes it back");
    assert_eq!(c.cap(1), 0.0, "its standing drawn until an invitee pays");
}

/// **A guarantee goes with the cover it stood behind.** An invitation of 400
/// on an inviter that may confer 300: covered 300 on the guarantee, an IOU of
/// 100 to the inviter above it. The newcomer sells 300 to a holder of negative
/// debt, which pays the covered part first: nothing is left for the inviter to
/// stand behind, so the row names it no longer, while the IOU stays owed. The
/// rest paid, the row closes naming nobody. A guarantee is read where a
/// default lands it and where the sweep asks who a row names, so one left on
/// a row its cover has left would land a loss nobody covered, or keep the
/// inviter's row from retirement for a purchase already paid; the audit holds
/// that a row naming a guarantor is a live covered purchase.
///
/// Mutation that bites: keep the guarantor where `apply::rehold` drops a
/// pooled claim's cover — a newcomer declares no seed, so its draw is pooled —
/// and the audit refuses the newcomer's sale.
#[test]
fn a_guarantee_goes_with_the_cover_it_stood_behind() {
    let mut c = Chain::founded(1, 3);
    let (inviter, buyer, holder) = (1u64, 2u64, 3u64);
    c.back(0, inviter, 300.0);
    c.back(0, buyer, 500.0);
    spend_on_term(&mut c, buyer, holder, 500.0);
    let nk = stranger_key(1);
    let (n, row) = invite(&mut c, inviter, nk, 400.0);
    let r = c.st.contracts[&row].clone();
    assert_eq!((r.covered_part(), r.uncovered, r.guarantor), (30_000, 10_000, Some(inviter)), "{r:?}");
    spend(&mut c, (holder, key(holder as usize)), (n, nk), 300.0);
    let r = c.st.contracts[&row].clone();
    assert_eq!((r.status, r.covered, r.uncovered), (ContractStatus::Active, false, 10_000), "the IOU stays: {r:?}");
    assert_eq!(r.guarantor, None, "and the guarantee went with the cover");
    spend(&mut c, (holder, key(holder as usize)), (n, nk), 100.0);
    let r = c.st.contracts[&row].clone();
    assert_eq!((r.status, r.guarantor), (ContractStatus::Settled, None), "closed, naming nobody");
}

/// `buyer` buys `amount` from `seller` covered on a long term, so the seller
/// holds that much negative debt for a scene to spend.
fn spend_on_term(c: &mut Chain, buyer: MemberId, seller: MemberId, amount: f64) {
    c.ok(
        Tx::Sale {
            seller: Party::Member(seller),
            buyer: Party::Member(buyer),
            amount,
            maturity_epochs: 300,
            arb: None,
            offline: None,
        },
        &[key(seller as usize), key(buyer as usize)],
    );
    assert_eq!(c.st.members[&seller].pos, State::to_minor(amount), "the seller holds what it was paid");
}

/// **An inviter standing behind an open invitation cannot exit**: the loss of
/// the row lands on it as a leg it can only pay by selling, and an exited row
/// never sells, so the leg would fall on the levy and every holder. Once the
/// guarantee is spent or cleared, the exit goes through.
///
/// Mutation that bites: drop the guarantor check in `apply::exit`; the inviter
/// that spent what it was paid walks out and the invitee's default lands on an
/// exited row. Leave `Book::guarantee` without its index entry; the refusal off
/// the index lets the inviter out.
#[test]
fn an_inviter_standing_behind_an_open_invitation_cannot_exit() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, 500.0);
    let (n, row) = invite(&mut c, 1, stranger_key(1), 300.0);
    // The inviter spends what it was paid, so nothing else holds it here.
    spend(&mut c, (1, key(1)), (2, key(2)), 300.0);
    // The bond the sale charged lapses with its term; the guarantee does not.
    c.goto(c.st.epoch + 2);
    assert_eq!(c.st.contracts[&row].guarantor, Some(1));
    // Refused with the book's index rebuilt and with the pass that left it
    // stale just before (`apply` rebuilds it ahead of the transition; the walk
    // of the rows is probed in `apply::min_validators_tests`).
    c.ask_to_leave(1, &[key(1)]);
    for indexed in [false, true] {
        if indexed {
            c.st.contracts.reindex();
            assert!(c.st.contracts.guarantor_rows().is_some_and(|mut ids| ids.any(|id| id == row)));
        } else {
            c.st.contracts.values_mut().for_each(|_| ());
            assert!(c.st.contracts.guarantor_rows().is_none());
        }
        c.err(Tx::Exit { member: 1 }, &[key(1)], ET_SED_GUARANTOR);
    }
    assert_eq!(c.st.members[&1].status, MemberStatus::Active, "a refused exit leaves the row as it was");

    // The invitee sells and pays the row: the guarantee goes with it.
    spend(&mut c, (2, key(2)), (n, stranger_key(1)), 300.0);
    assert_eq!(c.st.contracts[&row].guarantor, None);
    c.ok(Tx::Exit { member: 1 }, &[key(1)]);
    assert_eq!(c.st.members[&1].status, MemberStatus::Exited);
}
