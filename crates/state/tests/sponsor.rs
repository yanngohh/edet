//! **A member stands behind the first purchase of a newcomer it buys from.**
//!
//! A key with no account selling to a member is seated by that trade, and the
//! member that bought stands behind the newcomer's first purchase, from
//! anybody, for one term, up to what it paid for the seating (`Seat.stood`):
//! where the newcomer has no cover of its own, what the member may confer is
//! staked on it (`sale::guarantee`), the row is covered as far as the stake
//! carries and names the member as its guarantor, and a default on it lands
//! on the member as an invitation's lands on the inviter. The window is the
//! buying member's, whoever's reach paid for the seat; it is spent by the
//! newcomer's first purchase that books a debt, and closes with its term.
//!
//! Every probe drives `Chain`, so the whole audit and both caches run after
//! each transition, and each names the mutation that bites.

mod common;
use common::*;
use edet_kernel::constants as k;
use edet_state::errors::*;
use edet_state::invariants::{audit, audit_with_cache, AuditCache};
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

/// A term past the cover horizon: what a purchase is booked under to leave
/// the whole of it the seller's IOU, so the seating stakes the newcomer
/// nothing (`k::COVER_HORIZON_EPOCHS`).
const PAST_COVER: u64 = 2000;

/// `buyer` buys `amount` from a key with no row, on `term`, signed by the two
/// of them: the sale that seats its seller. Returns the row seated.
fn seat_seller(c: &mut Chain, buyer: MemberId, k: Key, amount: f64, term: u64) -> MemberId {
    c.ok(
        Tx::Sale {
            seller: Party::Key(k),
            buyer: Party::Member(buyer),
            amount,
            maturity_epochs: term,
            arb: None,
            offline: None,
        },
        &[k, key(buyer as usize)],
    );
    c.st.key_index[&k]
}

/// `buyer` buys `amount` from the member `seller` on the chain's term, each
/// signing with the key beside it. Returns the contract the purchase books.
fn buy(c: &mut Chain, buyer: (MemberId, Key), seller: (MemberId, Key), amount: f64) -> ContractId {
    let id = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(seller.0),
            buyer: Party::Member(buyer.0),
            amount,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[seller.1, buyer.1],
    );
    id
}

/// A founding member and its key, as `buy` takes a party.
fn who(id: MemberId) -> (MemberId, Key) {
    (id, key(id as usize))
}

/// The window on `row`, to write as a corruption would.
fn stood_of(s: &mut State, row: MemberId) -> &mut Option<Stood> {
    &mut s.members.get_mut(&row).and_then(|m| m.seat.as_mut()).expect("a seat").stood
}

/// `buyer` spends `amount` of its negative debt at `seller`: a purchase paid
/// whole from a balance, no term, which books nothing.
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

/// The window on `row`, if one stands.
fn window(c: &Chain, row: MemberId) -> Option<Stood> {
    c.st.members[&row].seat.as_ref().and_then(|s| s.stood)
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

/// What `id` owes back to the levy, major units.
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

/// **A newcomer's first purchase is covered on the standing of the member
/// that bought from it.** A seed member buys from a key with no row, on an
/// IOU (its own capacity is zero by design, so it pays the newcomer nothing
/// and stakes it nothing): the row records the buyer standing behind it, for
/// a term, up to the seating. The newcomer then buys from another member
/// inside the term: the seed member stakes it the purchase, the row is
/// covered and names the seed member, and the window is spent. A row seated
/// as a buyer opens none: its purchase was its seller's to stand behind.
///
/// Mutation that bites: skip the `record_stake` in `sale::purchase`'s
/// seller-door branch; the newcomer has no path from the seed and the row is
/// an IOU.
#[test]
fn a_newcomers_first_purchase_is_covered_by_the_member_it_sold_to() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, 500.0);
    let nk = stranger_key(1);
    let n = seat_seller(&mut c, 0, nk, 100.0, MATURITY);
    let seating =
        c.st.contracts
            .values()
            .find(|x| x.creditor == n)
            .expect("the seating's IOU")
            .clone();
    assert!(!seating.covered && seating.debtor == 0, "a seed member buys on an IOU: {seating:?}");
    assert!(c.st.edges.get(&(0, n as usize)).is_none(), "and stakes the newcomer nothing");
    assert_eq!(
        window(&c, n),
        Some(Stood { by: 0, until: c.st.epoch + k::MIN_MATURITY_EPOCHS, up_to: State::to_minor(100.0) }),
        "the buyer stands behind the row's first purchase, for a term, up to the seating"
    );

    let row = buy(&mut c, (n, nk), who(1), 80.0);
    let ct = c.st.contracts[&row].clone();
    assert!(ct.covered && ct.uncovered == 0, "covered whole: {ct:?}");
    assert_eq!(ct.guarantor, Some(0), "and the row names the member that bought from the newcomer");
    assert_eq!(c.st.edges.get(&(0, n as usize)).copied(), Some(State::to_minor(80.0)), "staked the purchase");
    assert_eq!(c.st.members[&1].pos, State::to_minor(80.0), "the seller paid at once, in new negative debt");
    assert_eq!(window(&c, n), None, "and the window is spent");

    // A row seated as a buyer opens no window.
    let ik = stranger_key(2);
    c.ok(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Key(ik),
            amount: 50.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[ik, key(1)],
    );
    assert_eq!(window(&c, c.st.key_index[&ik]), None, "an invitation's row has no window: its seller stood behind it");
}

/// **Only the first purchase, inside the term.** The newcomer's second
/// purchase is its own standing's, guaranteed by nobody, however much of the
/// window the first left; and a first purchase after the term is an IOU: the
/// boundary closes a window nobody spent, and the purchase reads its end
/// whatever the boundary did.
///
/// Mutations that bite: drop the `spend_stood` of a purchase that books (the
/// second purchase is guaranteed, and the audit refuses a row that has bought
/// and holds a window); drop `close_lapsed_windows` from the sweep (the
/// window stands past its term); drop the epoch check from `stood_behind`
/// (the window put back past its end covers the purchase).
#[test]
fn only_the_first_purchase_inside_the_term_is_stood_behind() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, 500.0);
    let nk = stranger_key(1);
    let n = seat_seller(&mut c, 0, nk, 100.0, MATURITY);
    let first = buy(&mut c, (n, nk), who(1), 50.0);
    assert_eq!(c.st.contracts[&first].guarantor, Some(0));
    let second = buy(&mut c, (n, nk), who(1), 100.0);
    let ct = c.st.contracts[&second].clone();
    assert!(!ct.covered && ct.guarantor.is_none(), "the second purchase stands on the row's own: {ct:?}");

    let mut c = Chain::founded(1, 1);
    c.back(0, 1, 500.0);
    let nk = stranger_key(2);
    let n = seat_seller(&mut c, 0, nk, 100.0, MATURITY);
    let stood = window(&c, n).expect("a window");
    c.goto(stood.until);
    assert_eq!(window(&c, n), Some(stood), "open through its last epoch");
    c.goto(stood.until + 1);
    assert_eq!(window(&c, n), None, "and closed by the boundary after it");
    // Put back as if no boundary had closed it: the purchase reads its end.
    *stood_of(&mut c.st, n) = Some(stood);
    let late = buy(&mut c, (n, nk), who(1), 50.0);
    let ct = c.st.contracts[&late].clone();
    assert!(!ct.covered && ct.guarantor.is_none(), "past the term, an IOU: {ct:?}");
    assert!(c.st.edges.get(&(0, n as usize)).is_none(), "and no stake");
}

/// **The member that signed stands behind the newcomer, never the reach the
/// seat was drawn on.** A member whose work headroom is spent buys from a key
/// with no row: nobody who signed can pay the seat, so it is drawn on a
/// member that owes the buyer (`Due::Drawn`), who signed nothing of it. The
/// window names the buyer, and the newcomer's first purchase is guaranteed by
/// the buyer, on the buyer's standing.
///
/// Mutation that bites: record `seat.sponsor` as the member standing behind
/// the row; the drawn-on member guarantees a purchase it never consented to.
#[test]
fn a_drawn_seat_is_stood_behind_by_the_buyer_that_signed() {
    let mut c = Chain::founded(1, 3);
    let (m, d, x) = (1u64, 2u64, 3u64);
    c.back(0, m, 500.0);
    c.back(0, d, 500.0);
    c.back(0, x, 500.0);
    // D owes M: the reach a seller's seat is drawn on.
    c.lend(m, d, 10.0);
    // M's headroom spent on an IOU past the cover horizon, its capacity untouched.
    c.ok(
        Tx::Sale {
            seller: Party::Member(x),
            buyer: Party::Member(m),
            amount: 1000.0,
            maturity_epochs: PAST_COVER,
            arb: None,
            offline: None,
        },
        &[key(x as usize), key(m as usize)],
    );
    assert_eq!(c.st.bond_headroom(m), 0.0, "M cannot pay a bond");
    assert!(c.cap(m) > 0.0, "and still stands for its capacity");

    let nk = stranger_key(1);
    let n = seat_seller(&mut c, m, nk, 100.0, PAST_COVER);
    let seat = c.st.members[&n].seat.clone().expect("a seat");
    assert_eq!((seat.sponsor, seat.drawn_for), (d, Some(m)), "the seat drawn on D, for M");
    assert_eq!(seat.stood.map(|s| s.by), Some(m), "the window is the buyer's");

    let row = buy(&mut c, (n, nk), who(x), 60.0);
    let ct = c.st.contracts[&row].clone();
    assert!(ct.covered, "covered: {ct:?}");
    assert_eq!(ct.guarantor, Some(m), "guaranteed by the member that signed, not the one drawn on");
    assert_eq!(c.st.edges.get(&(m as usize, n as usize)).copied(), Some(State::to_minor(60.0)));
    assert!(c.st.edges.get(&(d as usize, n as usize)).is_none(), "D stakes nothing");
}

/// **What the newcomer leaves unpaid lands on the member that stood behind
/// it**: it holds the piece and owes the leg, and the seed member whose arc
/// carried the draw owes nothing.
///
/// Mutation that bites: skip `contracts.guarantee` on the seller-door branch;
/// the leg lands on the seed member.
#[test]
fn what_the_newcomer_leaves_unpaid_is_the_members_loss_and_not_the_seed_members() {
    let mut c = Chain::founded(1, 2);
    let (m, x) = (1u64, 2u64);
    c.back(0, m, 500.0);
    c.back(0, x, 500.0);
    let nk = stranger_key(1);
    let n = seat_seller(&mut c, m, nk, 300.0, PAST_COVER);
    let row = buy(&mut c, (n, nk), who(x), 300.0);
    assert_eq!(c.st.contracts[&row].guarantor, Some(m));
    c.default_on(row);

    let piece = c.st.contracts[&row].clone();
    assert_eq!((piece.creditor, piece.owed, piece.status), (m, Owed::Creditor, ContractStatus::Expired), "{piece:?}");
    assert_eq!(legs(&c, m), 300.0, "the member owes the community what it covered");
    assert_eq!(c.st.members[&m].legs.len(), 1, "as the pair every substitution keeps");
    assert_eq!(legs(&c, 0), 0.0, "the seed member whose arc carried the draw owes nothing");
    assert!(c.st.members[&0].legs.is_empty());
}

/// **A member holding a balance when the newcomer defaults pays its share at
/// once, and the seed arc the piece stands on is lifted at once.** M is paid
/// 600 by a member seed 1's arc covers and pays the newcomer 300 of it for its
/// goods, which seats it; the newcomer spends that and buys 300 more from X,
/// covered on M's standing through seed 0's arc, and never pays. M still holds
/// 300 at the default and pays its whole share from it: its leg is written
/// closed beside the piece, seed 0 is floored at nothing for it and covers its
/// whole seed beside the hold, which stays, with the newcomer's standing and
/// M's consumed by it, two hundred epochs on as at the default.
///
/// Mutation that bites: write no leg where the balance pays the share whole
/// (`loss::substitution_leg` returning `None`); seed 0's floor stays at 300
/// until the newcomer pays.
#[test]
fn a_member_holding_a_balance_at_the_newcomers_default_clears_the_seeds_room_at_once() {
    let mut c = Chain::founded(2, 3);
    let (m, x, z) = (2u64, 3u64, 4u64);
    c.back(0, m, 500.0);
    c.back(1, z, 1000.0);
    let paid = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(m),
            buyer: Party::Member(z),
            amount: 600.0,
            maturity_epochs: 300,
            arb: None,
            offline: None,
        },
        &[key(m as usize), key(z as usize)],
    );
    assert!(c.st.contracts[&paid].covered, "covered on seed 1's arc");
    let nk = stranger_key(1);
    let n = seat_seller(&mut c, m, nk, 300.0, MATURITY);
    assert_eq!((c.st.members[&m].pos, c.st.members[&n].pos), (State::to_minor(300.0), State::to_minor(300.0)));
    let row = buy(&mut c, (n, nk), who(x), 600.0);
    let ct = c.st.contracts[&row].clone();
    assert_eq!((ct.guarantor, ct.covered_part(), ct.uncovered), (Some(m), State::to_minor(300.0), 0), "{ct:?}");
    assert_eq!(c.st.seed_floor(0), State::to_minor(300.0), "seed 0 stands behind the newcomer's purchase");
    c.default_on(row);

    assert_eq!(c.st.members[&m].pos, 0, "M's balance paid its share at once");
    assert_eq!(legs(&c, m), 0.0, "so it owes no leg");
    let held = State::to_minor(300.0);
    for wait in [0, 200] {
        c.goto(c.st.epoch + wait);
        assert_eq!(c.st.committed[&0], held, "{wait} epochs on: the hold stays on seed 0's arc");
        assert_eq!(c.st.seed_floor(0), 0, "{wait} epochs on: and stands against its seed no more");
        let avail = c.st.seed_available().into_iter().find(|&(u, _)| u == 0).map(|(_, a)| a);
        assert_eq!(avail, Some(State::to_minor(SEED) + held), "{wait} epochs on: the whole seed covers beside it");
        assert_eq!(c.cap(n), 0.0, "{wait} epochs on: the newcomer's standing stays consumed");
        assert!(
            (c.cap(m) - (c.st.gross_capacity_of_set(&[m]) - 300.0)).abs() < 1e-6,
            "{wait} epochs on: and M's, by the hold"
        );
    }
    let pair = c.st.members[&m].legs.clone();
    assert_eq!(pair.len(), 1, "the pair every substitution keeps");
    assert_eq!((pair[0].1, c.st.contracts[&pair[0].0].outstanding), (row, 0), "its leg closed as it was written");
}

/// **A member seating its own socks draws its own capacity once.** It buys
/// from three keys of its own on IOUs it never pays, each seating 200, until
/// its headroom seats no more; each sock buys 500 from an honest member and
/// defaults. Each sock is covered up to its seating and the last up to what
/// is left of the member's capacity; the levy lends the member's legs from
/// the honest seller's negative debt, once, and the member owes it back.
///
/// Mutations that bite: drop `.min(up_to)` in `stood_behind` (the first sock
/// draws the whole capacity); skip `contracts.guarantee` on the seller-door
/// branch (the seed member pays, and the member owes nothing back).
#[test]
fn a_member_seating_its_own_socks_draws_its_own_capacity_once() {
    let mut c = Chain::founded(1, 2);
    c.st.params.lapse = true;
    let (m, h) = (1u64, 2u64);
    c.back(0, m, 500.0);
    c.back(0, h, 500.0);
    let mut socks = Vec::new();
    for round in 1..=4u8 {
        let sk = stranger_key(round);
        let tx = Tx::Sale {
            seller: Party::Key(sk),
            buyer: Party::Member(m),
            amount: 200.0,
            maturity_epochs: PAST_COVER,
            arb: None,
            offline: None,
        };
        match c.apply(tx, &[sk, key(m as usize)]) {
            Ok(()) => socks.push((c.st.key_index[&sk], sk)),
            Err(Error(ET_BOND_EXHAUSTED)) => assert!(round > 3, "round {round}: seated while the headroom lasts"),
            Err(e) => panic!("round {round}: {e:?}"),
        }
    }
    assert_eq!(socks.len(), 3, "the member's headroom seats three");
    let mut drawn = Vec::new();
    let mut rows = Vec::new();
    for &sock in &socks {
        let row = buy(&mut c, sock, who(h), 500.0);
        drawn.push(State::from_minor(c.st.contracts[&row].covered_part()));
        rows.push(row);
    }
    assert_eq!(drawn, vec![200.0, 200.0, 100.0], "each up to its seating, the last up to what is left");
    for row in rows {
        if c.st.contracts[&row].status == ContractStatus::Active {
            c.default_on(row);
        }
    }
    c.goto(c.st.epoch + (k::LEG_TERMS + 1) * k::MIN_MATURITY_EPOCHS);
    assert_eq!(legs(&c, m), 0.0, "nothing the member left is owed to the community");
    assert_eq!(State::from_minor(c.st.members[&h].levied), 500.0, "the honest seller lends its capacity, once");
    assert_eq!(owed_back(&c, m), 500.0, "and the member owes it back");
    assert_eq!(legs(&c, 0) + owed_back(&c, 0), 0.0, "the seed member owes nothing");
}

/// **A member that has left or been suspended stands behind nobody.** Exit
/// keeps a member's stakes, so it still confers; inside the window its
/// newcomer's first purchase is an IOU, staked by nobody. And a repayment in
/// kind spends no window.
///
/// Mutation that bites: drop the Active check from `stood_behind`; the
/// exited, or the suspended, member guarantees the purchase.
#[test]
fn a_member_that_left_or_was_suspended_stands_behind_nobody() {
    // Exited: the seating's IOU repaid in kind, the bond released, and out.
    let mut c = Chain::founded(1, 2);
    let (m, x) = (1u64, 2u64);
    c.back(0, m, 500.0);
    c.back(0, x, 500.0);
    let nk = stranger_key(1);
    let n = seat_seller(&mut c, m, nk, 100.0, PAST_COVER);
    c.ok(Tx::repayment(m, n, 100.0), &[key(m as usize), nk]);
    assert_eq!(c.st.members[&m].debt_out, 0, "repaid in kind");
    assert!(window(&c, n).is_some(), "and a repayment in kind spends no window");
    c.goto(c.st.epoch + 2);
    c.ask_to_leave(m, &[key(m as usize)]);
    c.ok(Tx::Exit { member: m }, &[key(m as usize)]);
    assert_eq!(c.status(m), MemberStatus::Exited);
    assert!(c.st.conferrable_minor_up_to(m, 1) > 0, "an exited row keeps the stakes it confers");
    let row = buy(&mut c, (n, nk), who(x), 60.0);
    let ct = c.st.contracts[&row].clone();
    assert!(!ct.covered && ct.guarantor.is_none(), "an IOU: {ct:?}");
    assert!(c.st.edges.get(&(m as usize, n as usize)).is_none(), "staked by nobody");

    // Suspended inside the window.
    let mut c = Chain::founded(1, 2);
    c.back(0, m, 500.0);
    c.back(0, x, 500.0);
    let nk = stranger_key(2);
    let n = seat_seller(&mut c, m, nk, 100.0, PAST_COVER);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Suspend { member: m } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert_eq!(c.status(m), MemberStatus::Suspended);
    let row = buy(&mut c, (n, nk), who(x), 60.0);
    let ct = c.st.contracts[&row].clone();
    assert!(!ct.covered && ct.guarantor.is_none(), "an IOU: {ct:?}");
    assert!(c.st.edges.get(&(m as usize, n as usize)).is_none(), "staked by nobody");
}

/// **A newcomer with cover of its own is covered on it, and guaranteed by
/// nobody**, so no loss of a stake somebody else placed lands on the member
/// that seated it; the window is spent all the same. A row that owes nothing
/// is staked by no payment (a receipt stakes only what it pays down), so
/// before its first purchase a newcomer stands on nothing but the window:
/// the stake is placed as a fixture places one (`State::place_stake`, what a
/// repayment would write), which is the state the condition guards.
///
/// Mutation that bites: drop the `covered == 0` condition; the seating's
/// member guarantees the purchase and answers for the whole cover.
#[test]
fn a_newcomer_with_cover_of_its_own_is_guaranteed_by_nobody() {
    let mut c = Chain::founded(1, 3);
    let (x, y) = (1u64, 2u64);
    c.back(0, x, 500.0);
    c.back(0, y, 500.0);
    let nk = stranger_key(1);
    let n = seat_seller(&mut c, 0, nk, 100.0, MATURITY);
    c.st.place_stake(y, n, 50.0);
    assert_eq!(c.cap(n), 50.0, "the newcomer has cover of its own");
    let row = buy(&mut c, (n, nk), who(x), 120.0);
    let ct = c.st.contracts[&row].clone();
    assert_eq!(State::from_minor(ct.covered_part()), 50.0, "covered on its own standing: {ct:?}");
    assert_eq!(ct.guarantor, None, "and guaranteed by nobody");
    assert!(c.st.edges.get(&(0, n as usize)).is_none(), "the seating's member staked nothing");
    assert_eq!(window(&c, n), None, "the window spent all the same");
}

/// **A purchase that books nothing spends no window**: paid whole from the
/// newcomer's negative debt, or a repayment in kind of what its buyer owes
/// it. The purchase that then books is the first, and is stood behind.
///
/// Mutation that bites: spend the window on every purchase, booked or not;
/// the purchase that books is an IOU.
#[test]
fn a_purchase_that_books_nothing_spends_no_window() {
    let mut c = Chain::founded(1, 3);
    let (x, shop, b) = (1u64, 2u64, 3u64);
    c.back(0, x, 500.0);
    c.back(0, b, 500.0);
    let nk = stranger_key(1);
    let n = seat_seller(&mut c, 0, nk, 100.0, MATURITY);
    // In kind: the newcomer buys from the seed member what it owes it.
    c.ok(Tx::repayment(0, n, 40.0), &[key(0), nk]);
    assert!(window(&c, n).is_some(), "a repayment in kind spends no window");
    // A shop that may confer nothing pays the newcomer from its balance:
    // negative debt, and no stake.
    buy(&mut c, who(b), who(shop), 100.0);
    spend(&mut c, (shop, key(shop as usize)), (n, nk), 50.0);
    assert_eq!(c.st.members[&n].pos, State::to_minor(50.0));
    assert!(c.st.edges.get(&(shop as usize, n as usize)).is_none(), "and staked by nobody");
    spend(&mut c, (n, nk), (x, key(x as usize)), 30.0);
    assert!(window(&c, n).is_some(), "a purchase paid whole from negative debt spends no window");
    let row = buy(&mut c, (n, nk), who(x), 100.0);
    let ct = c.st.contracts[&row].clone();
    assert_eq!(State::from_minor(ct.covered_part()), 80.0, "the rest of its balance, then covered: {ct:?}");
    assert_eq!(ct.guarantor, Some(0), "guaranteed by the member that bought from it");
    assert_eq!(window(&c, n), None);
}

/// **The guarantee reaches no further than the seating**: a newcomer seated
/// on a purchase of 100 buys 300, and is covered 100, its exposure on the
/// member exactly what the member bought.
///
/// Mutation that bites: drop `.min(up_to)` in `stood_behind`; the seed
/// member covers 300.
#[test]
fn the_guarantee_reaches_no_further_than_the_seating() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, 500.0);
    let nk = stranger_key(1);
    let n = seat_seller(&mut c, 0, nk, 100.0, MATURITY);
    let row = buy(&mut c, (n, nk), who(1), 300.0);
    let ct = c.st.contracts[&row].clone();
    assert_eq!((State::from_minor(ct.covered_part()), State::from_minor(ct.uncovered)), (100.0, 200.0), "{ct:?}");
    assert_eq!(ct.guarantor, Some(0));
    assert_eq!(c.st.edges.get(&(0, n as usize)).copied(), Some(State::to_minor(100.0)));
}

/// **The audit holds a window to a member and to a row that has not bought**,
/// in the definition and in the delta, each corruption written as a
/// transition writes it, behind a warm cache: a window naming its own row,
/// one naming nobody, one on a row that has bought since (its member row
/// written), and a purchase booked on a row whose window stands (its
/// contract row written, the member row not).
///
/// Mutations that bite: drop `stood_row` from the audit's member pass (the
/// definition passes the first three); drop the contract-side check from the
/// delta (the last is hidden by the cached audit).
#[test]
fn the_audit_holds_a_window_to_a_member_and_a_row_that_has_not_bought() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, 500.0);
    let (ok, bk) = (stranger_key(1), stranger_key(2));
    let open = seat_seller(&mut c, 0, ok, 100.0, MATURITY);
    let bought = seat_seller(&mut c, 0, bk, 100.0, MATURITY);
    let spent = window(&c, bought).expect("a window");
    buy(&mut c, (bought, bk), who(1), 50.0);
    assert!(window(&c, open).is_some() && window(&c, bought).is_none());

    let mut warm_st = c.st.clone();
    let mut warm = AuditCache::default();
    audit_with_cache(&mut warm_st, &mut warm).expect("the scene is legal");
    audit_with_cache(&mut warm_st, &mut warm).expect("and stays legal");

    type Corruption = (&'static str, &'static str, Box<dyn Fn(&mut State)>);
    let cases: Vec<Corruption> = vec![
        (
            "a window naming its own row",
            "stood behind by",
            Box::new(move |s| stood_of(s, open).as_mut().expect("open").by = open),
        ),
        (
            "a window naming nobody",
            "who is not a member",
            Box::new(move |s| stood_of(s, open).as_mut().expect("open").by = 999),
        ),
        ("a window on a row that has bought", "has bought", Box::new(move |s| *stood_of(s, bought) = Some(spent))),
        (
            "a purchase booked under a window",
            "has bought",
            Box::new(move |s| {
                let mut row = (**s.contracts.values().find(|x| x.debtor == bought).expect("a purchase")).clone();
                row.id = s.next_contract;
                row.debtor = open;
                row.outstanding = 0;
                row.status = ContractStatus::Settled;
                row.held = Default::default();
                row.guarantor = None;
                row.covered = false;
                row.uncovered = 0;
                row.pooled = 0;
                row.sources = Vec::new();
                s.next_contract += 1;
                s.contracts.insert(row.id, row);
            }),
        ),
    ];
    for (what, says, corrupt) in cases {
        let mut st = warm_st.clone();
        let mut cache = warm.clone();
        corrupt(&mut st);
        let cold = audit(&st).expect_err(what);
        assert!(cold.0.contains(says), "{what}: {}", cold.0);
        let full = cache.full_audits();
        let hot = audit_with_cache(&mut st, &mut cache).expect_err(&format!("{what}: the cached audit HID it"));
        assert!(hot.0.contains(says), "{what}: {}", hot.0);
        assert_eq!(cache.full_audits(), full, "{what}: caught by the delta");
    }
}
