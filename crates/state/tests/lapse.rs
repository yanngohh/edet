//! **Negative debt keeps its value, and pays only what a holder directs or a
//! seed member's legs.** Every part of a balance carries an epoch, stamped when
//! it is created `Params::fade_epochs` ahead (`ParamKey::FadeTerms` terms,
//! governed), and the date travels with it from holder to holder.
//! A holder that lists beneficiaries sees each part run down a straight line to
//! nothing at its stamp, paying their debts to the community and staking them
//! when it next signs. Nothing else fades: while no leg is owed, negative debt
//! nobody spends keeps its value, and no debtor is relieved by it. When a
//! default lands a leg on a seed member and the seed member lets it fall due,
//! the community's negative debt lends it, a slice at each boundary of the
//! term after its date — the reserve first, then the seed members' balances,
//! then every balance's parts past their stamp, then every holder in
//! proportion to what it still holds, staking nobody — and the leg stays the
//! seed member's own debt, owed back to the levy and still in default: what
//! the seed member then sells, and what its defaulter pays on the piece, goes
//! back to the holders it took from, in proportion to what each is owed.
//!
//! Every other suite founds with the rule off (`common::Chain::founded_with`),
//! so a seed member's leg stands where a test wrote it; this one founds with it
//! on, at the genesis term and the widest window, four terms. **A leg is lent
//! by the levy only once it has fallen due**, `k::LEG_TERMS` terms after the
//! default wrote it, the time the seed member has to pay it by selling, and
//! then over the next term, a slice a boundary; the widest window keeps the
//! parts these scenes stamp ahead of their stamps until then, save where a
//! scene ages a part past its stamp to show the order the levy reads it in.

mod common;

use common::*;
use edet_kernel::constants as k;
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

/// The chain's term, which a leg is written `k::LEG_TERMS` of ahead.
const TERM: u64 = k::MIN_MATURITY_EPOCHS;
/// How far ahead a leg falls due.
const LEG: u64 = k::LEG_TERMS * TERM;
/// Four terms from creation, the widest window.
const END: u64 = 4 * TERM;
/// A covered term long enough that nothing bought on it falls due in a scene.
const LONG: u64 = 300;

fn chain(seeds: usize, members: usize) -> Chain {
    let mut c = Chain::founded(seeds, members);
    c.st.params.lapse = true;
    c.st.params.fade_terms = 4.0;
    c
}

/// The boundary that lends the last slice of the legs written at the last
/// default: each falls due `k::LEG_TERMS` terms after the default, and the
/// levy lends it a slice a boundary over the term after that.
fn levy(c: &mut Chain) {
    c.goto(c.st.epoch + LEG + TERM);
}

/// Within the minor units a line floors away, one per part per epoch.
fn near(minor: u64, amount: f64) -> bool {
    (minor as i64 - State::to_minor(amount) as i64).abs() <= 50
}

/// **A holder's part of a leg lent over a running term**, within a minor
/// unit a boundary of its proportion: the chain opens a block a day, so each
/// of the term's boundaries lends its own slice and divides it by what each
/// holder holds that day, the remainder a unit at a time (`loss::allocate`).
/// What the holders lend together is the leg, exactly.
fn share(minor: u64, amount: f64) -> bool {
    minor.abs_diff(State::to_minor(amount)) <= TERM
}

fn buy(c: &mut Chain, buyer: MemberId, seller: MemberId, amount: f64) -> ContractId {
    c.lend(seller, buyer, amount)
}

fn edge(c: &Chain, from: MemberId, to: MemberId) -> u64 {
    c.st.edges.get(&(from as usize, to as usize)).copied().unwrap_or(0)
}

/// Sale on a chosen term, `buyer` from `seller`.
fn buy_for(c: &mut Chain, buyer: MemberId, seller: MemberId, amount: f64, term: u64) -> ContractId {
    let id = c.st.next_contract;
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
    id
}

/// The seed member's leg rows still owed, `(id, outstanding)`.
fn legs(c: &Chain, seed_member: MemberId) -> Vec<(ContractId, u64)> {
    c.st.contracts
        .values()
        .filter(|x| x.debtor == seed_member && x.owed == Owed::Community && x.outstanding > 0)
        .map(|x| (x.id, x.outstanding))
        .collect()
}

/// **Negative debt nobody directs keeps its value**, and no debtor is relieved
/// by it: a seller who sits on what it was paid still holds all of it past
/// its stamp, and its buyer still owes all of it. The float pays only a seed
/// member's legs, and none is owed.
///
/// Mutation that bites: pay the ledger's earliest-due debts from what nobody
/// directs in `sale::lapse`; the seller's negative debt runs down, and the
/// buyer's debt with it.
#[test]
fn negative_debt_nobody_directs_keeps_its_value() {
    let mut c = chain(1, 2);
    let (a, b) = (1u64, 2u64);
    c.back(0, b, 500.0);
    let made = c.st.epoch;
    buy_for(&mut c, b, a, 100.0, LONG);
    assert_eq!(c.st.members[&a].pos_parts, vec![(made + END, State::to_minor(100.0))], "stamped a window on");
    c.goto(made + END + 5);
    assert_eq!(c.st.members[&a].pos, State::to_minor(100.0), "all of it, past its stamp");
    assert_eq!(c.st.members[&b].debt_out, State::to_minor(100.0), "and the buyer is relieved of nothing");
}

/// What `m` owes back to the levy: what the levy lent of its live legs.
fn owed_back(c: &Chain, m: MemberId) -> u64 {
    c.st.contracts
        .values()
        .filter(|x| x.debtor == m && x.debtor == x.creditor)
        .filter(|x| matches!(x.status, ContractStatus::Active | ContractStatus::Expired))
        .map(|x| x.lent)
        .sum()
}

/// What the levy has taken from every holder and not given back.
fn taken(c: &Chain) -> u64 {
    c.st.members.values().map(|m| m.levied).sum()
}

/// **The two sides are one quantity**: every negative debt, with the reserve,
/// against what live rows owe the community. The
/// driver's audit asks it after every call; asserted here at each step a
/// scene reads.
fn conserved(c: &Chain) {
    let held: u64 = c.st.members.values().map(|m| m.pos).sum::<u64>() + c.st.recovered;
    let owed: u64 =
        c.st.contracts
            .values()
            .filter(|x| matches!(x.status, ContractStatus::Active | ContractStatus::Expired))
            .map(|x| x.community_part())
            .sum();
    assert_eq!(held, owed, "negative debt and what is owed to the community are one quantity");
}

/// **A default is lent by every holder, the parts parked longest first, and
/// only a default.** X was paid first, Y five days later, and S, D's seller,
/// last; D defaults, and the seed member standing behind it owes the
/// community its share as a leg. The term after the leg's date lends it, a
/// slice a boundary, and by then the holders' parts reach their stamps one
/// after another, X's first: each slice is lent from the parts past their
/// stamp before any other, so X lends more than Y and Y more than S, where
/// by amount alone X and Y would lend two fifths each and S a fifth. The leg
/// stays the seed member's own debt, owed back to the levy and still in
/// default. D owes what it owed, still to the seed member that holds the
/// piece; P and Q, who owe the community for what X and Y sold them, owe all
/// of it: the float relieves no debtor.
///
/// Mutations that bite: drop `sale::levy_legs` from `apply::sweep_cranks`,
/// and the leg stands owed to the community while X keeps all it holds;
/// close the leg at the levy (`pay_down` and `close_if_paid` in place of
/// raising `Contract.lent`), and the seed member owes nothing; read no stamp
/// in `sale::levy_order`, and X and Y lend alike.
#[test]
fn a_default_is_lent_by_every_holder_the_parts_parked_longest_first() {
    let mut c = chain(1, 7);
    let (d, s, x, y, p, q) = (1u64, 2u64, 3u64, 4u64, 5u64, 6u64);
    for m in [d, p, q] {
        c.back(0, m, 500.0);
    }
    let made = c.st.epoch;
    buy_for(&mut c, p, x, 200.0, LONG);
    c.goto(made + 5);
    buy_for(&mut c, q, y, 200.0, LONG);
    c.goto(made + 10);
    let row = c.lend(s, d, 100.0);
    let owed = c.st.members[&d].debt_out;
    c.default_on(row);
    assert_eq!(legs(&c, 0).len(), 1, "the leg stands for the term the seed member has to pay it");
    assert_eq!(c.st.members[&x].pos, State::to_minor(200.0), "and nobody's negative debt is touched yet");
    levy(&mut c);

    assert!(legs(&c, 0).is_empty(), "nothing is owed to the community: the levy lent the leg");
    assert_eq!(owed_back(&c, 0), State::to_minor(100.0), "and the seed member owes it back to the levy");
    assert_eq!(c.st.members[&0].rep.open_default, State::to_minor(100.0), "in default on its own record");
    let lent = |m: MemberId| c.st.members[&m].levied;
    assert!(
        lent(x) > lent(y) && lent(y) > lent(s) && lent(s) > 0,
        "X's part reached its stamp first, then Y's, then S's: {} {} {}",
        lent(x),
        lent(y),
        lent(s)
    );
    assert!(lent(x) > State::to_minor(40.0), "and X lent more than its two fifths by amount: {}", lent(x));
    for m in [x, y, s] {
        assert_eq!(
            c.st.members[&m].pos + c.st.members[&m].levied,
            if m == s { State::to_minor(100.0) } else { State::to_minor(200.0) },
            "each is owed back what the levy took"
        );
    }
    assert_eq!(taken(&c), State::to_minor(100.0), "the whole leg, between them");
    assert_eq!(c.st.members[&d].debt_out, owed, "D owes what it owed");
    assert_eq!(
        (c.st.contracts[&row].owed, c.st.contracts[&row].creditor),
        (Owed::Creditor, 0),
        "still to the seed member, which holds the piece"
    );
    for buyer in [p, q] {
        assert_eq!(c.st.members[&buyer].debt_out, State::to_minor(200.0), "and no purchase's debt is relieved");
    }
    conserved(&c);
}

/// **The parts past their stamp lend first, and spending moves it by what was
/// spent.** A holds an old part, past its stamp; B a new one; Z, D's seller,
/// what D's purchase paid it. D defaults before A's part reaches its stamp, so
/// nothing parked carries it (`sale::carry`). D's leg is lent from A's old
/// part, which has stood parked the longest, and B's and Z's parts join it
/// only in the last slices, once they too have reached their stamps. Spent at Z
/// the day before the first slice, A's part moves with its date, and Z lends
/// from it exactly what A would have lent and no more: B lends the same
/// either way, and A nothing.
///
/// Mutation that bites: read no stamp in `sale::levy_order` (drop its tier of
/// parts past their stamp); A lends a half of the 200, B a sixth, Z a third.
#[test]
fn the_parts_past_their_stamp_lend_first_and_spending_moves_it_by_what_was_spent() {
    let scene = |spends: bool| -> [u64; 3] {
        let mut c = chain(1, 7);
        let (d, a, b, z, p, q) = (1u64, 2u64, 3u64, 4u64, 5u64, 6u64);
        // A has standing of its own to pay for its purchase with.
        for m in [d, p, q, a] {
            c.back(0, m, 500.0);
        }
        let made = c.st.epoch;
        buy_for(&mut c, p, a, 300.0, LONG);
        c.goto(made + 70);
        buy_for(&mut c, q, b, 100.0, LONG);
        let row = c.lend(z, d, 200.0);
        c.default_on(row);
        let due = c.st.contracts[&legs(&c, 0)[0].0].maturity_epoch;
        c.goto(due);
        assert!(c.st.members[&a].pos_parts[0].0 <= c.st.epoch, "A's part is past its stamp");
        if spends {
            buy_for(&mut c, a, z, 300.0, 0);
            assert_eq!(c.st.members[&a].pos, 0, "A spent all it held at Z");
        }
        c.goto(due + TERM);
        assert_eq!(owed_back(&c, 0), State::to_minor(200.0), "the leg was lent, slice by slice");
        conserved(&c);
        [c.st.members[&a].levied, c.st.members[&b].levied, c.st.members[&z].levied]
    };
    let kept = scene(false);
    let spent = scene(true);
    assert!(
        kept[0] > State::to_minor(180.0) && kept[1] + kept[2] < State::to_minor(20.0),
        "A's old part lends the leg, the new ones only in the slices after they too reach their stamps: {kept:?}"
    );
    assert_eq!(spent[0], 0, "A, holding nothing, lends nothing");
    assert_eq!(spent[1], kept[1], "B lends what it lent where A kept its part");
    assert_eq!(spent[2] - kept[2], kept[0], "Z lends more by exactly what A would have lent");
}

/// **What a seed member pays back goes back to whom the levy took from.** X
/// and Y lent D's leg, three quarters and a quarter, and the seed member owes
/// it back. Its own sales pay it first: what a buyer pays it waits for the
/// boundary and goes back to X and Y in proportion to what each is owed, as
/// negative debt, and the seed member holds nothing of it. D's payment on its
/// piece reaches the seed member and pays the rest, which goes back the same
/// way, and the seed member is out of default.
///
/// Mutations that bite: drop `sale::hand_back` from `apply::sweep_cranks`,
/// and the payment waits for ever; send what a leg owed back to the levy is
/// paid to its creditor in `sale::receive` rather than to the reserve, and
/// the seed member pays itself.
#[test]
fn what_a_seed_member_pays_back_goes_back_to_whom_the_levy_took_from() {
    let mut c = chain(1, 9);
    let (d, s, x, y, p, q, b, h) = (1u64, 2u64, 3u64, 4u64, 5u64, 6u64, 7u64, 8u64);
    for m in [d, p, q, b, s, h] {
        c.back(0, m, 400.0);
    }
    buy_for(&mut c, p, x, 300.0, LONG);
    buy_for(&mut c, q, y, 100.0, LONG);
    // S spends what D's purchase pays it, so X and Y are the holders.
    let row = c.lend(s, d, 200.0);
    buy_for(&mut c, s, h, 200.0, 0);
    buy_for(&mut c, h, x, 200.0, 0);
    c.default_on(row);
    levy(&mut c);
    let lent = (c.st.members[&x].levied, c.st.members[&y].levied);
    assert!(share(lent.0, 166.67) && share(lent.1, 33.33), "five sixths and a sixth: {lent:?}");
    assert_eq!(owed_back(&c, 0), State::to_minor(200.0));

    // The seed member sells, and its receipt pays what it owes back first.
    buy_for(&mut c, b, 0, 150.0, LONG);
    assert_eq!(c.st.members[&0].pos, 0, "nothing of it is the seed member's to hold");
    assert_eq!(owed_back(&c, 0), State::to_minor(50.0));
    assert_eq!(c.st.recovered, State::to_minor(150.0), "it waits in the reserve for the boundary");
    conserved(&c);
    c.goto(c.st.epoch + 1);
    assert_eq!(c.st.recovered, 0, "and is handed back");
    let left = (c.st.members[&x].levied, c.st.members[&y].levied);
    assert_eq!(left.0 + left.1, State::to_minor(50.0), "what is not paid back yet");
    assert!(
        left.0.abs_diff(lent.0 / 4) <= 1 && left.1.abs_diff(lent.1 / 4) <= 1,
        "X and Y have back three quarters of what each lent: {left:?} of {lent:?}"
    );

    // D pays its piece by selling, and the payment reaches the seed member's
    // leg first.
    buy_for(&mut c, y, d, 50.0, 0);
    assert_eq!(c.st.contracts[&row].outstanding, State::to_minor(150.0), "the piece fell by what D paid");
    assert_eq!(owed_back(&c, 0), 0, "and the leg it answers by as much");
    assert_eq!(c.st.members[&0].rep.open_default, 0, "the seed member is out of default");
    c.goto(c.st.epoch + 1);
    assert_eq!((c.st.members[&x].levied, c.st.members[&y].levied), (0, 0), "owed nothing more");
    assert_eq!(c.st.members[&0].pos, 0, "and the seed member holds nothing it was paid");
    conserved(&c);
}

/// **A seed member cures in kind only the part it paid itself.** S holds 50
/// when its debtor defaults, so it pays a quarter of its share itself and owes
/// the rest as a leg, which the levy lends it once it falls due. D owes S the
/// whole piece, nothing split off; S and D may net in kind the quarter S paid,
/// two signatures and no delivery, and not a unit more while S owes the levy.
///
/// Mutation that bites: count only a leg owed to the community in
/// `sale::in_kind_part`; once the levy has lent the leg, the pair nets the
/// whole piece in kind and S's seed comes back with the leg unpaid.
#[test]
fn a_seed_member_cures_in_kind_only_the_part_it_paid_itself() {
    let mut c = chain(1, 6);
    let (d, s, x, p, w) = (1u64, 2u64, 3u64, 4u64, 5u64);
    for m in [d, p, w] {
        c.back(0, m, 400.0);
    }
    buy_for(&mut c, p, x, 300.0, LONG);
    buy_for(&mut c, w, 0, 50.0, LONG); // the seed member holds 50
    let row = c.lend(s, d, 200.0);
    let owed = c.st.members[&d].debt_out;
    c.default_on(row);
    assert_eq!(c.st.members[&0].pos, 0, "S paid what it held toward its share, the day of the default");
    levy(&mut c);

    assert_eq!(owed_back(&c, 0), State::to_minor(150.0), "S owes the levy what it lent");
    let piece = c.st.contracts[&row].clone();
    assert_eq!((piece.creditor, piece.outstanding), (0, State::to_minor(200.0)), "D owes S the whole piece");
    assert_eq!(c.st.members[&d].debt_out, owed, "D owes in all what it owed");
    assert_eq!(edet_state::in_kind_part(&c.st, &piece), State::to_minor(50.0), "what S paid itself");
    c.err(repay_tx(&c.st, row, 51.0), &[key(d as usize), key(0)], ET_CTR_NO_TERM_BOOKS);
    c.ok(repay_tx(&c.st, row, 50.0), &[key(d as usize), key(0)]);
    assert_eq!(c.st.contracts[&row].outstanding, State::to_minor(150.0), "cured in kind to the leg and no further");
    assert_eq!(c.st.contracts[&row].holds(), State::to_minor(150.0), "the rest holds S's seed until D pays");
    conserved(&c);
}

/// **What nobody is owed back is lent first.** The levy took from X alone
/// for D's leg, and X spent the rest and left; D then paid its piece, which
/// paid the seed member's leg, and at the boundary nobody is owed it. E's
/// purchase falls due unpaid and the part X spent at Z, parked past its stamp,
/// carries it a term (`sale::carry`); when it falls due again Z is handed it
/// back and E defaults, and its leg is lent from what D paid back before
/// anybody's negative debt is taken, and nobody's tally rises.
///
/// Mutation that bites: levy the holders before `State::recovered` in
/// `sale::levy_legs`; S2's and Z's parts lend E's leg.
#[test]
fn what_nobody_is_owed_back_is_lent_first() {
    let mut c = chain(1, 9);
    let (d, e, s1, s2, x, p, b, z) = (1u64, 2u64, 3u64, 4u64, 5u64, 6u64, 7u64, 8u64);
    for m in [d, e, p, b, s1, x] {
        c.back(0, m, 400.0);
    }
    buy_for(&mut c, p, x, 100.0, LONG);
    let first = c.lend(s1, d, 100.0);
    buy_for(&mut c, s1, x, 100.0, 0); // S1 spends at X, which holds all there is
    c.default_on(first);
    levy(&mut c);
    assert_eq!(c.st.members[&x].levied, State::to_minor(100.0), "the levy took from X alone");
    buy_for(&mut c, x, z, 100.0, 0);
    c.ask_to_leave(x, &[key(x as usize)]);
    c.ok(Tx::Exit { member: x }, &[key(x as usize)]);

    buy_for(&mut c, b, d, 100.0, LONG);
    assert_eq!(owed_back(&c, 0), 0, "D's payment paid the seed member's leg");
    c.goto(c.st.epoch + 1);
    assert_eq!(c.st.recovered, State::to_minor(100.0), "an exited member is owed nothing back");

    let second = c.lend(s2, e, 100.0);
    c.goto(c.st.contracts[&second].maturity_epoch + 1);
    assert_eq!(
        (c.st.contracts[&second].creditor, c.st.members[&z].pos),
        (z, 0),
        "Z's parked part carries E's purchase"
    );
    c.default_on(second);
    levy(&mut c);
    assert_eq!(c.st.recovered, 0, "what nobody was owed lent E's leg");
    assert_eq!(owed_back(&c, 0), State::to_minor(100.0), "which the seed member owes back");
    assert_eq!(c.st.members[&s2].pos, State::to_minor(100.0), "and nobody's negative debt was taken");
    assert_eq!(c.st.members[&z].pos, State::to_minor(100.0));
    assert_eq!((c.st.members[&s2].levied, c.st.members[&z].levied), (0, 0), "nor anybody's tally raised");
    conserved(&c);
}

/// A seed member S of 2,500 backing D for 1,000; a second, W, backing a
/// producer's customer P and a buyer B. Y holds 500 of old negative debt from
/// selling to P; then the honest X sells D 1,000 covered on S's seed, D
/// defaults, and S, holding nothing, owes the whole leg. Returns the chain,
/// the piece and the members `(s, d, x, y, b)`.
fn a_seed_member_owing_its_leg() -> (Chain, ContractId, [MemberId; 5]) {
    let (s, w, d, x, y, p, b) = (0u64, 1u64, 2u64, 3u64, 4u64, 5u64, 6u64);
    let mut c = Chain::founded(2, 5);
    c.st.params.lapse = true;
    c.st.params.fade_terms = 4.0;
    c.back(w, p, 500.0);
    c.back(w, b, 2000.0);
    buy_for(&mut c, p, y, 500.0, LONG);
    c.goto(5);
    c.back(s, d, 1000.0);
    let row = c.lend(x, d, 1000.0);
    assert!(c.st.contracts[&row].covered && c.st.contracts[&row].uncovered == 0, "covered on S's seed");
    c.default_on(row);
    assert_eq!(c.st.contracts[&row].creditor, s, "the piece is S's");
    assert_eq!(
        legs(&c, s).iter().map(|&(_, o)| o).collect::<Vec<_>>(),
        vec![State::to_minor(1000.0)],
        "and the whole leg"
    );
    (c, row, [s, d, x, y, b])
}

/// **The levy lends a seed member its leg, and the seed member's sales pay
/// the holders back.** The scene of `a_seed_member_owing_its_leg`. The term
/// after the leg's date lends it, a slice a boundary, from X and Y in
/// proportion to what each holds until Y's older part reaches its stamp, and
/// from it first after; the leg stays S's own, owed back to the levy, in
/// default on S's record, and netted once against the piece, whose hold
/// stands on S's seed while the leg owes. S's own key nets nothing in kind.
/// S sells 400 to a buyer: the receipt pays the levy, the holders have it
/// back at the next boundary, the room clears by the 400 the leg was paid,
/// and S may now net in kind the 400 it paid itself and not the piece. D pays
/// 300 by selling: the piece falls 300, S's debt to the levy by as much, which
/// goes back too, and the hold stands at what the leg still owes. Conservation
/// at every step.
///
/// Mutation that bites: close the leg at the levy, as it was paid to the
/// community (`pay_down` and `close_if_paid` in place of raising
/// `Contract.lent` in `sale::levy_legs`); S owes nothing once the levy pays.
#[test]
fn the_levy_lends_a_seed_member_its_leg_and_its_sales_pay_the_holders_back() {
    let (mut c, row, [s, d, x, y, b]) = a_seed_member_owing_its_leg();
    assert_eq!(c.st.epoch, 36, "the purchase fell due on day 35");
    levy(&mut c);
    assert_eq!(c.st.epoch, 126, "the leg fell due on day 96 and its last slice is lent on day 126");

    let lent = (c.st.members[&x].levied, c.st.members[&y].levied);
    assert!(
        lent.1 > State::to_minor(333.34) && lent.1 < State::to_minor(500.0),
        "X and Y lent the leg by what each held, Y's older part first once past its stamp: {lent:?}"
    );
    assert_eq!(lent.0 + lent.1, State::to_minor(1000.0), "the whole leg");
    assert_eq!(
        (c.st.members[&x].pos, c.st.members[&y].pos),
        (State::to_minor(1000.0) - lent.0, State::to_minor(500.0) - lent.1)
    );
    let leg = c.st.members[&s].legs[0].0;
    let l = c.st.contracts[&leg].clone();
    assert_eq!(
        (l.owed, l.debtor, l.creditor, l.status, l.outstanding),
        (Owed::Levy, s, s, ContractStatus::Expired, State::to_minor(1000.0)),
        "the leg is S's own, owed back to the levy and in default"
    );
    assert_eq!(c.st.members[&s].legs, vec![(leg, row)], "still paired with its piece");
    assert_eq!(c.st.members[&s].rep.open_default, State::to_minor(1000.0), "S is a defaulter on its own record");
    let seed =
        c.st.seed_available()
            .into_iter()
            .find(|&(u, _)| u == s as usize)
            .map(|(_, a)| a);
    assert_eq!(seed, Some(State::to_minor(SEED)), "the loss is netted once, against the piece");
    assert_eq!(c.st.committed[&(s as usize)], State::to_minor(1000.0), "whose hold stands while the leg owes");
    assert_eq!(edet_state::in_kind_part(&c.st, &c.st.contracts[&row]), 0);
    c.err(repay_tx(&c.st, row, 1.0), &[key(d as usize), key(s as usize)], ET_CTR_NO_TERM_BOOKS);
    conserved(&c);

    buy_for(&mut c, b, s, 400.0, LONG);
    assert_eq!(owed_back(&c, s), State::to_minor(600.0), "S's sale paid the levy first");
    assert_eq!((c.st.members[&s].pos, c.st.recovered), (0, State::to_minor(400.0)));
    conserved(&c);
    c.goto(c.st.epoch + 1);
    let (px, py) = (c.st.members[&x].pos, c.st.members[&y].pos);
    let back = (State::to_minor(400.0) as u128 * lent.0 as u128 / State::to_minor(1000.0) as u128) as u64;
    assert_eq!(px + py, State::to_minor(900.0), "the holders have the 400 back");
    assert!((px + lent.0).abs_diff(State::to_minor(1000.0) + back) <= 1, "by tally: {px} and {py}");
    assert_eq!(edet_state::in_kind_part(&c.st, &c.st.contracts[&row]), State::to_minor(400.0), "what S paid itself");
    assert_eq!(c.st.seed_floor(s), State::to_minor(600.0), "the room clears as the leg is paid");
    assert_eq!(c.st.committed[&(s as usize)], State::to_minor(1000.0), "while the piece keeps D's standing held");
    c.err(repay_tx(&c.st, row, 1000.0), &[key(d as usize), key(s as usize)], ET_CTR_NO_TERM_BOOKS);
    conserved(&c);

    buy_for(&mut c, x, d, 300.0, 0);
    assert_eq!(c.st.contracts[&row].outstanding, State::to_minor(700.0), "D's payment paid the piece");
    assert_eq!(owed_back(&c, s), State::to_minor(300.0), "and S's debt to the levy by as much");
    assert_eq!(c.st.committed[&(s as usize)], State::to_minor(700.0), "the hold followed the piece down");
    assert_eq!(c.st.seed_floor(s), State::to_minor(300.0), "and the seed stands behind what the leg owes");
    assert_eq!(c.st.recovered, State::to_minor(300.0));
    conserved(&c);
    c.goto(c.st.epoch + 1);
    let left = (c.st.members[&x].levied, c.st.members[&y].levied);
    assert_eq!(left.0 + left.1, State::to_minor(300.0), "and the holders have it back");
    let x_share = (State::to_minor(300.0) as u128 * (lent.0 - back) as u128 / State::to_minor(600.0) as u128) as u64;
    assert!(left.0.abs_diff(x_share) <= 2, "by tally: {left:?} against {x_share}");
    assert_eq!(c.st.members[&s].pos, 0, "S held nothing it was paid");
    conserved(&c);
}

/// **Waiting out the term gains a seed member nothing.** The scene of
/// `a_seed_member_owing_its_leg`, lent by the levy. S sells nothing for a
/// whole term: its debt to the levy stands, still in default, and nothing
/// lends or forgives it again. Then it sells: its receipts go to the holders
/// until the debt is paid, and only what it sells beyond is its own.
///
/// Mutation that bites: send what a leg owed back to the levy is paid to its
/// creditor in `sale::receive`, the seed member itself, rather than to the
/// reserve; S keeps what it sells and the holders have nothing back.
#[test]
fn waiting_out_the_term_gains_a_seed_member_nothing() {
    let (mut c, _, [s, _, _, _, b]) = a_seed_member_owing_its_leg();
    levy(&mut c);
    let lent = taken(&c);
    assert_eq!(lent, State::to_minor(1000.0));
    c.goto(c.st.epoch + TERM + 5);
    assert_eq!(owed_back(&c, s), State::to_minor(1000.0), "a term later S owes the levy all of it");
    assert_eq!(c.st.members[&s].rep.open_default, State::to_minor(1000.0), "still a defaulter");
    assert_eq!(taken(&c), lent, "and nobody was levied again");

    buy_for(&mut c, b, s, 600.0, LONG);
    assert_eq!(c.st.members[&s].pos, 0, "what S sells goes to the holders");
    assert_eq!(owed_back(&c, s), State::to_minor(400.0));
    buy_for(&mut c, b, s, 600.0, LONG);
    assert_eq!(owed_back(&c, s), 0, "until the debt is paid");
    assert_eq!(c.st.members[&s].pos, State::to_minor(200.0), "and only what it sells beyond is S's");
    assert_eq!(c.st.members[&s].rep.open_default, 0, "out of default");
    c.goto(c.st.epoch + 1);
    assert_eq!(taken(&c), 0, "the holders have every unit back");
    conserved(&c);
}

/// **The date travels with the negative debt.** A holder who spends a part
/// hands its stamp on with it, so passing negative debt between two keys
/// renews nothing: the part keeps its place on any listing's line in the
/// second hands.
///
/// Mutation that bites: stamp a receipt with the epoch it arrives in
/// (`sale::credit`), and the part is stamped anew in the second hands.
#[test]
fn passing_negative_debt_on_keeps_its_stamp() {
    let mut c = chain(1, 3);
    let (a, b, x) = (1u64, 2u64, 3u64);
    c.back(0, b, 500.0);
    c.back(0, a, 100.0);
    let made = c.st.epoch;
    buy_for(&mut c, b, a, 100.0, LONG);
    c.goto(made + 7);
    buy_for(&mut c, a, x, 100.0, LONG);
    assert_eq!(c.st.members[&x].pos_parts, vec![(made + END, State::to_minor(100.0))], "the part keeps its stamp");
}

/// **A balance nobody directs stays one part per epoch ahead.** A seller paid
/// every day for two windows keeps every unit, and the parts past their
/// stamp are one part, stamped at the earliest, so the list holds one part per
/// epoch of the window ahead and one more, however long it is held.
///
/// Mutation that bites: drop the merge in `sale::credit`; the list grows by a
/// part a day until the audit's bound halts the chain.
#[test]
fn a_balance_nobody_directs_stays_one_part_per_epoch_ahead() {
    let mut c = chain(1, 2);
    let (a, b) = (1u64, 2u64);
    c.back(0, b, 2000.0);
    let made = c.st.epoch;
    for _ in 0..2 * END {
        buy_for(&mut c, b, a, 1.0, LONG);
        c.goto(c.st.epoch + 1);
    }
    let parts = &c.st.members[&a].pos_parts;
    assert_eq!(parts.len() as u64, END + 1, "one part per epoch of the window ahead, and one more: {parts:?}");
    assert_eq!(parts[0].0, made + END, "the parts past their stamp are one, stamped at the earliest");
    assert_eq!(c.st.members[&a].pos, State::to_minor(2.0 * END as f64), "and every unit is still held");
}

/// **A vote on the window reaches no negative debt already held.** The window
/// is stamped on a part when it is created, and a listing's line reads only
/// the stamp: a vote halving the window leaves the part a seller already holds
/// on its old line, half run down a term in, and stamps the next part a term
/// out. Out of its range, the vote is refused.
///
/// Mutation that bites: cap each part's end at `from + Params::fade_epochs()`
/// in `sale::lapse`, so the live dial reaches parts already held; the part
/// held before the vote is gone a term in.
#[test]
fn a_vote_on_the_fade_reaches_only_negative_debt_created_after_it() {
    let mut c = chain(2, 3);
    let (a, b, x) = (2u64, 3u64, 4u64);
    let term = k::MIN_MATURITY_EPOCHS;
    c.back(0, b, 500.0);
    c.back(0, x, 500.0);
    c.back(0, a, 100.0);
    let made = c.st.epoch;
    buy_for(&mut c, b, a, 100.0, LONG);
    let propose =
        |value: f64| Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::FadeTerms, value } };
    for bad in [0.99, 4.01] {
        c.err(propose(bad), &[key(0)], ET_GOV_OUT_OF_RANGE);
    }
    // From four terms to one, a term an enactment, the cooldown waived so the
    // walk lands on this epoch.
    c.st.params.gov_cooldown_epochs = 0;
    for value in [3.0, 2.0, 1.0] {
        c.ok(propose(value), &[key(0)]);
        let pid = *c.st.proposals.keys().max().unwrap();
        c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
        c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
        assert!(c.st.proposals[&pid].enacted, "both founders enact");
    }
    assert_eq!(c.st.params.fade_epochs(), term, "new negative debt is now stamped one term out");

    buy_for(&mut c, x, a, 50.0, LONG);
    assert_eq!(
        c.st.members[&a].pos_parts,
        vec![(made + term, State::to_minor(50.0)), (made + END, State::to_minor(100.0))],
        "the new part is stamped a term out, the old one keeps its stamp"
    );
    // A directs what it holds to its two buyers, whose debts to the community
    // run it down on each part's own line.
    c.ok(Tx::ListBeneficiaries { supporter: a, entries: vec![(b, 0.5), (x, 0.5)] }, &[key(a as usize)]);
    c.goto(made + term);
    let parts = &c.st.members[&a].pos_parts;
    assert_eq!(parts.len(), 1, "the new part has run down: {parts:?}");
    assert_eq!(parts[0].0, made + END);
    let kept = 100.0 * (END - term) as f64 / END as f64;
    assert!(near(parts[0].1, kept), "the old part is a term run down on its own line: {}", parts[0].1);
}

/// **Nobody leaves holding negative debt.** A balance is the community's debt
/// to the holder in kind, and an exited row can neither spend it nor be paid
/// it, so `Exit` asks an active member for none; and since negative debt
/// nobody directs keeps its value, waiting does not help. Spent, it goes. A
/// suspended member, which may not spend it, gives it up to the reserve
/// instead (`watched.rs`).
#[test]
fn a_member_holding_a_balance_cannot_exit() {
    let mut c = chain(1, 3);
    let (a, b, z) = (1u64, 2u64, 3u64);
    c.back(0, b, 500.0);
    c.back(0, a, 100.0);
    let made = c.st.epoch;
    buy_for(&mut c, b, a, 100.0, LONG);
    c.ask_to_leave(a, &[key(a as usize)]);
    c.err(Tx::Exit { member: a }, &[key(a as usize)], ET_LIF_HOLDS_BALANCE);
    c.goto(made + END + 5);
    c.err(Tx::Exit { member: a }, &[key(a as usize)], ET_LIF_HOLDS_BALANCE);
    buy(&mut c, a, z, 100.0);
    assert_eq!(c.st.members[&a].pos, 0, "spent on a purchase");
    c.ok(Tx::Exit { member: a }, &[key(a as usize)]);
}

/// **A seller's negative debt and a buyer's debt are one quantity**, so the two
/// sides stay equal through every boundary: the audit runs after every one the
/// driver crosses, and this crosses a season of them with trade, defaults and
/// levies interleaved. A leg is still owed at the end only once the float is
/// spent.
#[test]
fn a_season_of_trade_keeps_the_two_sides_equal() {
    let mut c = chain(1, 4);
    for m in 1..=4u64 {
        c.back(0, m, 400.0);
    }
    for round in 0..12u64 {
        let buyer = 1 + round % 4;
        let seller = 1 + (round + 1) % 4;
        buy(&mut c, buyer, seller, 20.0 + round as f64);
        c.goto(c.st.epoch + 7);
    }
    c.goto(c.st.epoch + 2 * END);
    // One pass sees what a pass per epoch would have: the defaults the jump
    // crossed write their legs at its end, a term out, so one more term.
    levy(&mut c);
    let positive: u64 = c.st.members.values().map(|m| m.pos).sum();
    let community: u64 = c.st.contracts.values().map(|x| x.community_part()).sum();
    assert_eq!(positive, community);
    let owed: u64 = legs(&c, 0).iter().map(|&(_, o)| o).sum();
    assert!(owed == 0 || positive == 0, "a leg of {owed} is owed beside a float of {positive}");
}

/// **What a listing directs still runs down into its beneficiaries' debts.**
/// S holds negative debt and lists B; C owes the community sooner than B. What
/// runs down from S pays B, and C is paid nothing: its seller's part, which
/// nobody directs, keeps its value. S stakes B as a live share would, the
/// value being S's own and the choice S's, by the next transaction S signs,
/// not at the boundary, where nobody signs.
///
/// Mutation that bites: drop `lapse_to_beneficiaries` from `sale::lapse`; B's
/// debt stands. Drop the `stake_relieved` call in `apply`, and S's stake on B
/// does not move.
#[test]
fn a_fade_pays_the_holders_beneficiaries_first() {
    let mut c = chain(1, 4);
    let (s, b, cc, z) = (1u64, 2u64, 3u64, 4u64);
    c.back(0, b, 500.0);
    c.back(0, cc, 500.0);
    c.back(0, s, 100.0);
    c.ok(Tx::ListBeneficiaries { supporter: s, entries: vec![(b, 1.0)] }, &[key(s as usize)]);
    let made = c.st.epoch;
    buy_for(&mut c, b, s, 100.0, END + 30); // S holds 100; B owes it late
    c.goto(made + 5);
    buy_for(&mut c, cc, z, 100.0, END + 15); // C owes sooner than B
    let staked = edge(&c, s, b);

    c.goto(made + END);
    assert_eq!(c.st.members[&s].pos, 0, "S's part ran down");
    assert_eq!(c.st.members[&b].debt_out, 0, "into its beneficiary's debt");
    assert_eq!(c.st.members[&cc].debt_out, State::to_minor(100.0), "the stranger due sooner was paid nothing");
    assert_eq!(c.st.members[&z].pos, State::to_minor(100.0), "its seller's part, directed nowhere, is whole");
    assert_eq!(edge(&c, s, b), staked, "nobody signs at the boundary, so nothing is staked there");
    assert!(c.st.members[&s].relieved.get(&b).copied().unwrap_or(0) > 0, "what S relieved is kept for it");

    // S signs anything — here its own listing again — and stakes B for it.
    c.ok(Tx::ListBeneficiaries { supporter: s, entries: vec![(b, 1.0)] }, &[key(s as usize)]);
    assert!(edge(&c, s, b) > staked, "and S, the payer, stakes B once it signs");
    assert!(c.st.members[&s].relieved.is_empty(), "and keeps nothing more for it");
}

/// **A beneficiary's exit takes it out of the listing and not out of the relief
/// it earned.** S's run-down paid B's debt and S keeps the stake that earned
/// for the next transaction it signs; B, owing nothing now, leaves, and
/// `exit` unwinds the listing both ways without reaching what S kept. The
/// state is legal and the audit lets it stand: a relief is asked to name a
/// member the holder lists or one that has left, never the listing alone.
///
/// Mutation that bites: ask `invariants::tallies_row` for the listing alone;
/// the audit halts on the exit.
#[test]
fn a_beneficiary_that_exits_leaves_the_relief_it_earned_kept_and_the_audit_clean() {
    let mut c = chain(1, 4);
    let (s, b, z) = (1u64, 2u64, 4u64);
    c.back(0, b, 500.0);
    c.back(0, s, 100.0);
    c.ok(Tx::ListBeneficiaries { supporter: s, entries: vec![(b, 1.0)] }, &[key(s as usize)]);
    let made = c.st.epoch;
    buy_for(&mut c, b, s, 100.0, END + 30);
    c.goto(made + END);
    assert_eq!(c.st.members[&b].debt_out, 0, "S's part ran down into B's debt");
    assert!(c.st.members[&s].relieved.get(&b).copied().unwrap_or(0) > 0, "what S relieved is kept for it");

    c.ask_to_leave(b, &[key(b as usize)]);
    c.ok(Tx::Exit { member: b }, &[key(b as usize)]);
    assert_eq!(c.st.members[&b].status, MemberStatus::Exited);
    assert!(c.st.members[&s].beneficiaries.is_empty(), "the exit unwound S's listing");
    assert!(c.st.members[&s].relieved.contains_key(&b), "and not the relief S had earned on it");

    // S signs again and the entry goes with the stake, or with nothing.
    c.ok(Tx::ListBeneficiaries { supporter: s, entries: vec![(z, 1.0)] }, &[key(s as usize)]);
    assert!(c.st.members[&s].relieved.is_empty());
}

/// **A listing gives a beneficiary nothing it does not owe the community.** A
/// beneficiary owing nothing receives no negative debt — the value would live
/// again in its hands — and a beneficiary's IOU is not paid, which would hand
/// the IOU's holder live negative debt made of directed parts. What they do not
/// owe stays with the holder, and no other debtor is paid with it.
///
/// Mutation that bites: pay a beneficiary's creditor part, or credit it the
/// remainder, in `lapse_to_beneficiaries`.
#[test]
fn a_fade_gives_a_beneficiary_nothing_it_does_not_owe_the_community() {
    let mut c = chain(1, 5);
    let (s, idle, iou_debtor, cc, x) = (1u64, 2u64, 3u64, 4u64, 5u64);
    c.back(0, s, 100.0);
    c.back(0, cc, 500.0);
    c.back(0, x, 100.0);
    // `iou_debtor` owes X an IOU and nothing to the community.
    let iou = buy_for(&mut c, iou_debtor, x, 50.0, 90);
    assert_eq!(c.st.contracts[&iou].community_part(), 0);
    let made = c.st.epoch;
    buy_for(&mut c, cc, s, 100.0, END + 15); // S holds 100; C owes the community
                                             // Listed after the sale, so no live share took any of it.
    c.ok(Tx::ListBeneficiaries { supporter: s, entries: vec![(idle, 0.5), (iou_debtor, 0.5)] }, &[key(s as usize)]);
    c.goto(made + END);
    assert_eq!(c.st.members[&idle].pos, 0, "a beneficiary owing nothing receives no negative debt");
    assert_eq!(c.st.contracts[&iou].outstanding, State::to_minor(50.0), "and an IOU is not paid");
    assert_eq!(c.st.members[&x].pos, 0, "so its holder is handed nothing");
    assert_eq!(c.st.members[&s].pos, State::to_minor(100.0), "what they do not owe stays with S");
    assert_eq!(c.st.members[&cc].debt_out, State::to_minor(100.0), "and pays no other debt");
}

/// **The window is the chain's term, whatever the ceremony chose.** A community
/// founded on a two-week term dates its purchases at two weeks at least, and
/// stamps its negative debt two of its terms out: nothing in the medium is a
/// constant of its own. A shorter maturity is refused.
///
/// Mutation that bites: read `k::MIN_MATURITY_EPOCHS` for the term in
/// `Params::lapse_epochs`; the part is stamped two thirty-day terms out.
#[test]
fn a_community_founded_on_a_shorter_term_stamps_on_it() {
    let mut c = chain(1, 2);
    let t = k::MIN_TERM_EPOCHS;
    c.st.params.min_maturity_epochs = t;
    c.st.params.fade_terms = k::FADE_TERMS;
    let (a, b) = (1u64, 2u64);
    c.back(0, b, 500.0);
    let sale = |term: u64| Tx::Sale {
        seller: Party::Member(a),
        buyer: Party::Member(b),
        amount: 100.0,
        maturity_epochs: term,
        arb: None,
        offline: None,
    };
    c.err(sale(t - 1), &[key(a as usize), key(b as usize)], ET_CTR_MATURITY_TOO_SHORT);
    let made = c.st.epoch;
    c.ok(sale(2 * t), &[key(a as usize), key(b as usize)]);
    let window = k::FADE_TERMS as u64 * t;
    assert_eq!(c.st.members[&a].pos_parts, vec![(made + window, State::to_minor(100.0))], "its own terms out");
}

/// **A holder the levy wiped to zero keeps its row until it is paid back.**
/// A shop sells D 1,500 covered on S's seed and holds nothing else; D
/// defaults and S, holding nothing, lets its leg fall due, so the levy lends
/// it from the one holder there is and the shop is left with nothing but its
/// tally. Selling earned it no edge, its claim went to S with the default and
/// it bought nothing, so nothing names it; a year after its seating it is
/// still on the ledger, and when S sells and pays the levy back, the next
/// boundary hands the shop all of it.
///
/// Mutation that bites: drop the `levied` clause from
/// `apply::retire_empty_rows`; the sweep retires the shop with its tally a
/// year in, and what S pays back stays in the reserve.
#[test]
fn a_holder_the_levy_wiped_keeps_its_row_until_it_is_paid_back() {
    let (s, w, d, shop, b) = (0u64, 1u64, 2u64, 3u64, 4u64);
    let mut c = Chain::founded(2, 3);
    c.st.params.lapse = true;
    c.st.params.fade_terms = 4.0;
    c.back(s, d, 1500.0);
    let row = c.lend(shop, d, 1500.0);
    assert!(c.st.contracts[&row].covered && c.st.contracts[&row].uncovered == 0, "covered on S's seed");
    c.default_on(row);
    assert_eq!(c.st.contracts[&row].creditor, s, "the claim went to S with the default");
    let due = c.st.contracts[&legs(&c, s)[0].0].maturity_epoch;
    c.goto(due + 2 * TERM);
    assert_eq!(c.st.members[&shop].pos, 0, "the levy took all the shop held");
    assert_eq!(c.st.members[&shop].levied, State::to_minor(1500.0), "and owes it back");
    assert!(c.st.edges.keys().all(|&(a, z)| a != shop as usize && z != shop as usize), "selling earned no edge");

    c.goto(k::ROW_RETENTION_EPOCHS + 10);
    assert!(c.st.members.contains_key(&shop), "a year after its seating the shop is still a member");

    // S sells to a buyer W stands behind, and the receipt pays the levy back.
    let bb = c.st.next_member;
    c.st.new_account(vec![key(bb as usize)]);
    assert_eq!(bb, b + 1);
    c.back(w, bb, 1600.0);
    buy_for(&mut c, bb, s, 1500.0, LONG);
    assert_eq!(owed_back(&c, s), 0, "S paid the levy back");
    c.goto(c.st.epoch + 1);
    assert_eq!(c.st.members[&shop].pos, State::to_minor(1500.0), "and the shop has all of it");
    assert_eq!(c.st.members[&shop].levied, 0);
    conserved(&c);
}

/// **A hand-back is stamped a window ahead.** The levy wiped the shop to
/// zero for D's default; S repays it all, and the boundary hands the shop
/// 1,500 back as one part stamped a window on, as a purchase's cover is. The
/// shop then lists B, who owes the community 500: at the next boundary its
/// listing runs a 120th of the part into B, as it would run any part it held,
/// and the shop keeps the rest.
///
/// Mutation that bites: stamp the hand-back `state.epoch` in
/// `sale::hand_back`; the part is past its stamp the day it arrives, and the
/// next boundary runs 500 of it into B at once.
#[test]
fn a_listed_holder_keeps_its_hand_back_through_the_window() {
    let (s, w, d, shop, b, bb, z) = (0u64, 1u64, 2u64, 3u64, 4u64, 5u64, 6u64);
    let mut c = Chain::founded(2, 5);
    c.st.params.lapse = true;
    c.st.params.fade_terms = 4.0;
    c.back(s, d, 1500.0);
    let row = c.lend(shop, d, 1500.0);
    c.default_on(row);
    let due = c.st.contracts[&legs(&c, s)[0].0].maturity_epoch;
    c.goto(due + TERM);
    assert_eq!((c.st.members[&shop].pos, c.st.members[&shop].levied), (0, State::to_minor(1500.0)));

    c.back(w, b, 600.0);
    buy_for(&mut c, b, z, 500.0, LONG);
    c.back(w, bb, 1600.0);
    buy_for(&mut c, bb, s, 1500.0, LONG);
    c.goto(c.st.epoch + 1);
    let back = c.st.epoch;
    assert_eq!(
        c.st.members[&shop].pos_parts,
        vec![(back + END, State::to_minor(1500.0))],
        "handed back as one part, a window ahead"
    );
    c.ok(Tx::ListBeneficiaries { supporter: shop, entries: vec![(b, 1.0)] }, &[key(shop as usize)]);
    c.goto(back + 1);
    let kept = 1500.0 * (END - 1) as f64 / END as f64;
    assert!(near(c.st.members[&shop].pos, kept), "a day's run-down and no more: {}", c.st.members[&shop].pos);
    conserved(&c);
}

/// What one run of the dodge scene measured: what the producer and the
/// hoarder lent the leg, what each held at the leg's date, and the leg itself.
#[derive(Debug, Clone, Copy)]
struct Dodge {
    producer: u64,
    hoarder: u64,
    held: (u64, u64),
    leg: u64,
}

/// **The dodge scene.** X sold D 1,500 on S's seed and holds what it was
/// paid; H sold Q 3,000 on W's seed, on a long term, and holds that. D
/// defaults and S lets its leg fall due. On the eve of each boundary named in
/// `eves` (counted from the leg's date, `1..=TERM`), H spends its whole
/// balance by a free payment down to Q, paying Q's debt to the community
/// early, and the next day Q buys the same amount back from H on its cover.
/// Run to the end of the leg's window.
fn dodge(eves: &[u64]) -> Dodge {
    let (s, w, d, x, h, q) = (0u64, 1u64, 2u64, 3u64, 4u64, 5u64);
    let mut c = Chain::founded_with(&[2500.0, 6000.0], 4);
    c.st.params.lapse = true;
    c.back(s, d, 1600.0);
    c.back(w, q, 5000.0);
    buy_for(&mut c, q, h, 3000.0, LONG);
    let row = c.lend(x, d, 1500.0);
    c.default_on(row);
    let leg = legs(&c, s)[0];
    let due = c.st.contracts[&leg.0].maturity_epoch;
    let held = (c.st.members[&x].pos, c.st.members[&h].pos);
    for k in 1..=TERM {
        c.goto(due + k - 1);
        let dodges = eves.contains(&k);
        let held = c.st.members[&h].pos;
        if dodges && held > 0 {
            let amount = State::from_minor(held);
            c.ok(
                Tx::Sale {
                    seller: Party::Member(q),
                    buyer: Party::Member(h),
                    amount,
                    maturity_epochs: 0,
                    arb: None,
                    offline: None,
                },
                &[key(q as usize), key(h as usize)],
            );
            assert_eq!(c.st.members[&h].pos, 0, "H holds nothing on the eve");
        }
        c.goto(due + k);
        if dodges && held > 0 {
            let back = buy_for(&mut c, q, h, State::from_minor(held), MATURITY);
            assert_eq!(c.st.contracts[&back].covered_part(), held, "Q buys it back on cover, whole");
        }
    }
    Dodge { producer: c.st.members[&x].levied, hoarder: c.st.members[&h].levied, held, leg: leg.1 }
}

/// **A balance refreshed on the eve of a slice is young again, and the levy
/// reads the parked parts first.** Leg maturities are public, so a holder can
/// spend its balance by a free payment down to a debtor the day before a
/// slice and have the debtor buy it back on cover the day after: what comes
/// back is stamped a window ahead. In the scene every part has stood past its
/// stamp by the leg's date, so fairly both lend by what each holds parked,
/// the hoarder about twice the producer. One round trip on the eve of the
/// first slice makes the hoarder's balance young for the whole term, and the
/// producer's parked part lends the whole leg; one on the eve of the tenth
/// saves the hoarder the slices after it. The order is decided
/// (`sale::levy_order`): a balance bears in proportion and for as long as it
/// is held, so the parts parked longest lend first, and a refresh pays only
/// what young balances pay, which is nothing while parked ones carry the leg.
/// A named cost: one round trip a window, through a debtor whose own standing
/// carries the balance on cover, keeps a balance out of the parked tier, and a
/// producer holding what it was paid bears the leg.
///
/// Mutation that bites: read no stamp in `sale::levy_order` (drop its tier of
/// parts past their stamp); the first eve's round trip saves the hoarder one
/// slice and no more.
#[test]
fn a_balance_refreshed_on_the_eve_of_a_slice_is_young_again_and_the_parked_parts_lend_first() {
    let fair = dodge(&[]);
    let first = dodge(&[1]);
    let tenth = dodge(&[10]);
    let every: Vec<u64> = (1..=TERM).collect();
    let all = dodge(&every);
    println!("dodge, leg {}: fair {fair:?}\n first eve {first:?}\n tenth eve {tenth:?}\n every eve {all:?}", fair.leg);
    let slice = fair.leg.div_ceil(TERM);
    // Each of the term's slices is shared to the minor unit, so a share is
    // within a unit a slice of its exact figure.
    let (px, ph) = (fair.held.0 as u128, fair.held.1 as u128);
    assert!(
        (fair.hoarder as u128 * px).abs_diff(fair.producer as u128 * ph) <= TERM as u128 * (px + ph),
        "fairly, each lends by what it held parked, the hoarder about twice the producer: {fair:?}"
    );
    assert_eq!((first.hoarder, first.producer), (0, first.leg), "one refresh before the first slice: {first:?}");
    assert!(
        tenth.hoarder <= 9 * slice && tenth.hoarder + tenth.producer == tenth.leg && tenth.hoarder > 0,
        "one before the tenth saves the slices after it: {tenth:?}"
    );
    assert_eq!((all.hoarder, all.producer), (0, all.leg), "and the producer lends the whole leg: {all:?}");
}

/// What the rule lends of a leg of `whole` over blocks ending at the given
/// boundaries of its term, computed apart from the ledger: each block lends
/// what is not lent yet times the boundaries it crossed over the boundaries
/// left, rounded up.
fn lent_by(whole: u64, blocks: &[u64]) -> u64 {
    let (mut left, mut at) = (whole, 0u64);
    for &k in blocks {
        let k = k.min(TERM);
        left -= (left * (k - at)).div_ceil(TERM - at);
        at = k;
    }
    whole - left
}

/// **A leg is lent a slice a boundary, by that day's holders.** The scene of
/// `a_seed_member_owing_its_leg`: S's leg of 1,000 falls due unpaid. The first
/// boundary after its date lends a thirtieth of it, rounded up, from X and Y
/// by what each holds; the rest is still owed to the community. Ten
/// boundaries on, ten slices; then Y sells B 600 and holds more, and the next
/// five boundaries lend five slices, Y lending a larger share of them (a block
/// crossing several boundaries at once lends as many slices: `slice_due`'s
/// own probe). S sells 200 and the receipt pays what the levy lent first,
/// into the reserve for the holders, leaving what is owed to the community
/// where it was. The leg is owed partly to the community until the term's
/// last boundary, which lends the rest and leaves it owed back to the levy.
///
/// Mutations that bite: lend a leg whole at the first boundary (`slice_due`
/// answering `unlent`); the first boundary lends all 1,000. Pay a leg's
/// community part before its lent part in `sale::receive`; S's 200 pays the
/// community and nothing waits for the holders.
#[test]
fn a_leg_is_lent_a_slice_a_boundary_by_that_days_holders() {
    let (mut c, _, [s, _, x, y, b]) = a_seed_member_owing_its_leg();
    let leg = c.st.members[&s].legs[0].0;
    let due = c.st.contracts[&leg].maturity_epoch;
    let whole = c.st.contracts[&leg].outstanding;
    let tallies = |c: &Chain| (c.st.members[&x].levied, c.st.members[&y].levied);

    c.goto(due + 1);
    let l = c.st.contracts[&leg].clone();
    assert_eq!((l.owed, l.lent), (Owed::Community, whole.div_ceil(TERM)), "a thirtieth, rounded up");
    assert_eq!((l.community_part(), l.creditor_part()), (whole - l.lent, l.lent), "the rest owed to the community");
    let (tx, ty) = tallies(&c);
    assert_eq!(tx + ty, l.lent, "lent by the holders, the reserve being empty");
    assert!(tx.abs_diff(2 * ty) <= 2, "X twice Y, by what each holds: {tx} and {ty}");
    conserved(&c);

    c.goto(due + 10);
    let days = |n: u64| (1..=n).collect::<Vec<u64>>();
    assert_eq!(c.st.contracts[&leg].lent, lent_by(whole, &days(10)), "ten slices in ten boundaries");
    let before = tallies(&c);
    buy_for(&mut c, b, y, 600.0, LONG);
    c.goto(due + 15);
    assert_eq!(c.st.contracts[&leg].lent, lent_by(whole, &days(15)), "five boundaries more, five slices more");
    let (tx, ty) = tallies(&c);
    assert!(ty - before.1 > tx - before.0, "Y, holding more since, lends more of them");
    conserved(&c);

    // S sells 200: the receipt pays the lent part first, for the holders,
    // and leaves what is owed to the community where it was.
    let l = c.st.contracts[&leg].clone();
    buy_for(&mut c, b, s, 200.0, LONG);
    let paid = c.st.contracts[&leg].clone();
    assert_eq!(c.st.recovered, State::to_minor(200.0), "what S paid waits in the reserve for the hand-back");
    assert_eq!(paid.lent, l.lent - State::to_minor(200.0), "off what the levy lent");
    assert_eq!(paid.community_part(), l.community_part(), "and nothing off what the community is owed");
    conserved(&c);

    c.goto(due + TERM - 1);
    let l = c.st.contracts[&leg].clone();
    assert!(
        (l.owed, l.lent < l.outstanding) == (Owed::Community, true),
        "owed partly to the community until the last slice"
    );
    c.goto(due + TERM);
    let rest = whole - State::to_minor(200.0);
    let l = c.st.contracts[&leg].clone();
    assert_eq!((l.owed, l.lent, l.outstanding), (Owed::Levy, rest, rest), "lent whole, owed back to the levy");
    assert_eq!(c.st.members[&x].levied + c.st.members[&y].levied, rest, "what S paid back is handed back");
    conserved(&c);
}
