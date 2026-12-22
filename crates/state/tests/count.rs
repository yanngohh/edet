//! **The count** (`edet_state::count`): a purchase made with no node
//! answering signs a stretch of its buyer's running total of cover promised
//! offline, and the ledger records each such stretch it books inside its
//! cover window. Inside that window an offline purchase draws cover in the
//! order of its buyer's count: at most its stretch, and nothing of the
//! capacity the buyer's earlier offline promises, not yet ordered, may still
//! need. Past it, or from below the settled floor, it is booked as an IOU
//! with no cover. A purchase made with a node answering signs nothing of the
//! count and draws cover first come, as any purchase does. Nobody is
//! sanctioned for anything the count settles.
//!
//! A purchase written here with `sale` is made with a node answering; one
//! written with `Offline` carries the offline terms it names.

mod common;
use common::*;
use edet_state::count::{round_down, Figures, CHECKPOINT_EPOCHS, MAX_COUNT, OFFLINE_WINDOW_EPOCHS};
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

fn minor(x: f64) -> u64 {
    State::to_minor(x)
}

/// A purchase made with a node answering: no offline terms.
fn sale(seller: MemberId, buyer: MemberId, amount: f64) -> Tx {
    Tx::Sale {
        seller: Party::Member(seller),
        buyer: Party::Member(buyer),
        amount,
        maturity_epochs: MATURITY,
        arb: None,
        offline: None,
    }
}

fn signed(seller: MemberId, buyer: MemberId) -> [Key; 2] {
    [key(buyer as usize), key(seller as usize)]
}

/// The highest point of `id`'s count the ledger records.
fn top(c: &Chain, id: MemberId) -> u64 {
    c.st.members[&id].count.top()
}

/// The cover window in force, in epochs.
fn window(c: &Chain) -> u64 {
    c.st.params.cover_window_epochs()
}

/// What a purchase may move, read off every member and the pool: each
/// member's balance and capacity, the stakes, the flow the seed stands behind,
/// the reserve.
#[derive(Debug, PartialEq)]
struct Economy {
    balances: Vec<(MemberId, u64)>,
    capacities: Vec<(MemberId, u64)>,
    stakes: Vec<((usize, usize), u64)>,
    committed: u64,
    recovered: u64,
}

fn economy(c: &Chain) -> Economy {
    Economy {
        balances: c.st.members.values().map(|m| (m.id, m.pos)).collect(),
        capacities: c.st.members.keys().map(|&id| (id, c.st.capacity_of_minor(id))).collect(),
        stakes: c.st.edges.iter().map(|(&k, &v)| (k, v)).collect(),
        committed: minor(c.st.committed_total()),
        recovered: c.st.recovered,
    }
}

/// Both founders carry a proposal.
fn enact(c: &mut Chain, kind: ProposalKind) {
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
    assert!(c.st.proposals[&pid].enacted, "both founders carry it");
}

/// **What a pass states**, read the way a node would read it: the ledger
/// epoch, the floor a stretch starts from (the highest point of the buyer's
/// count the ledger recorded) and the ceiling (the floor plus the buyer's
/// capacity then, less what its own promises hold).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pass {
    epoch: u64,
    floor: u64,
    ceiling: u64,
}

fn pass(c: &Chain, buyer: MemberId) -> Pass {
    let f = Figures::of(&c.st, &c.st.members[&buyer].count);
    Pass { epoch: c.st.epoch, floor: f.top, ceiling: f.top + c.st.capacity_of_minor(buyer).saturating_sub(f.held) }
}

/// **An offline purchase as the buyer signs it**: the sale, the pass it was
/// signed under, and the stretch of the buyer's count it claims.
#[derive(Clone, Copy, Debug)]
struct Offline {
    seller: MemberId,
    buyer: MemberId,
    amount: f64,
    pass: Pass,
    lo: u64,
    hi: u64,
}

impl Offline {
    fn tx(&self) -> Tx {
        Tx::Sale {
            seller: Party::Member(self.seller),
            buyer: Party::Member(self.buyer),
            amount: self.amount,
            maturity_epochs: MATURITY,
            arb: None,
            offline: Some(OfflineTerms { pass_epoch: self.pass.epoch, stretch: Stretch { lo: self.lo, hi: self.hi } }),
        }
    }

    fn signers(&self) -> [Key; 2] {
        signed(self.seller, self.buyer)
    }

    /// What the seller's wallet checks of the stretch offline: at or above
    /// the pass's floor, at or below its ceiling, and no more than the
    /// purchase. It cannot see what the buyer signed with anybody else.
    fn seller_accepts(&self) -> bool {
        self.pass.floor <= self.lo
            && self.lo <= self.hi
            && self.hi <= self.pass.ceiling
            && self.hi - self.lo <= minor(self.amount)
    }
}

/// The stretch an honest wallet claims under `p` for `amount`, its count
/// standing at `running`: from where it stands, as far as the ceiling.
fn honest_stretch(running: u64, p: Pass, amount: f64) -> (u64, u64) {
    let lo = running.max(p.floor);
    (lo, (lo + minor(amount)).min(p.ceiling.max(lo)))
}

// ------------------------------------------------- an envelope's journey --

/// **A purchase ordered while the buyer's capacity is zero leaves a whole IOU
/// and nothing else changes.** Seed member 0 backs seller 2 so it can pay the
/// bond; buyer 1 has no standing. The purchase of 80.00, made with a node
/// answering, books one row on the buyer, owed to the seller, covering
/// nothing: the buyer owes 80.00 more, and no balance, capacity, stake, seed
/// draw or reserve moves, nor the buyer's count.
///
/// Mutation that bites: none found that reaches these assertions. Covering
/// a remainder whatever `covered_after_release` reads (`covered = r`) and
/// opening every row with no uncovered part both fail earlier, at the
/// founders' own purchases in the fixture.
#[test]
fn a_purchase_ordered_at_zero_capacity_leaves_a_whole_iou_and_nothing_else_changes() {
    let mut c = Chain::founded(1, 2);
    let (buyer, seller) = (1u64, 2u64);
    c.back(0, seller, 50.0);
    assert_eq!(c.cap(buyer), 0.0, "fixture: the buyer has no standing");
    let before = economy(&c);
    let debt = c.st.members[&buyer].debt_out;
    let rows = c.st.contracts.len();
    let count = c.st.members[&buyer].count.clone();

    let row = c.st.next_contract;
    c.ok(sale(seller, buyer, 80.0), &signed(seller, buyer));

    assert_eq!(c.st.contracts.len(), rows + 1, "one row");
    let r = &c.st.contracts[&row];
    assert_eq!((r.debtor, r.creditor, r.owed), (buyer, seller, Owed::Purchase));
    assert_eq!(r.outstanding, minor(80.0));
    assert_eq!(r.uncovered, minor(80.0), "the whole purchase is the seller's own IOU");
    assert!(!r.covered && r.holds() == 0, "and holds nothing");
    assert_eq!(c.st.members[&buyer].debt_out, debt + minor(80.0), "the buyer owes it");
    assert_eq!(economy(&c), before, "no balance, capacity, stake, seed draw or reserve moved");
    assert_eq!(c.st.members[&buyer].count, count, "and a purchase made online records nothing of the count");
}

/// **A co-signed purchase sent twice is applied once.** Either party may
/// send it; the second arrival carries the same id and is refused
/// `ET-TX-001` before dispatch, so its stretch is never read a second time.
///
/// Mutation that bites: drop the replay check in `apply::apply_with_cache`;
/// the second arrival books a second row.
#[test]
fn a_co_signed_purchase_sent_twice_is_applied_once() {
    let mut c = Chain::founded(1, 2);
    let (buyer, seller) = (1u64, 2u64);
    c.back(0, seller, 50.0);
    c.back(0, buyer, 100.0);
    let p = pass(&c, buyer);
    let (lo, hi) = honest_stretch(p.floor, p, 80.0);
    let x = Offline { seller, buyer, amount: 80.0, pass: p, lo, hi };
    let (id, not_after) = (c.tx_id(), c.st.epoch + 20);

    c.apply_raw(x.tx(), id, not_after, &x.signers())
        .expect("the first arrival is ordered");
    let after_first = economy(&c);
    let (rows, debt, ids) = (c.st.contracts.len(), c.st.members[&buyer].debt_out, c.st.applied_count());
    let count = c.st.members[&buyer].count.clone();

    assert_eq!(
        c.apply_raw(x.tx(), id, not_after, &x.signers()),
        Err(Error(ET_TX_REPLAY)),
        "the second arrival is the same signed intent"
    );
    assert_eq!(c.st.contracts.len(), rows, "no second row");
    assert_eq!(c.st.members[&buyer].debt_out, debt, "the buyer owes it once");
    assert_eq!(c.st.applied_count(), ids, "and the id is recorded once");
    assert_eq!(c.st.members[&buyer].count, count, "and the count once");
    assert_eq!(economy(&c), after_first);
}

/// **A purchase sent after its window is refused, and changes nothing.** The
/// window is the envelope's `not_after_epoch`, inside the digest both parties
/// signed and counted in ledger epochs. Sent on its last day, the purchase is
/// ordered; a day later it is refused `ET-TX-002` and leaves no row, no id
/// and no stretch.
///
/// Mutation that bites: drop the expiry check in `apply::apply_with_cache`;
/// the late purchase books a row.
#[test]
fn a_purchase_sent_after_its_window_is_refused_and_changes_nothing() {
    let mut c = Chain::founded(1, 2);
    let (buyer, seller) = (1u64, 2u64);
    c.back(0, seller, 50.0);
    let p = pass(&c, buyer);
    let x = Offline { seller, buyer, amount: 80.0, pass: p, lo: p.floor, hi: p.floor };
    let (id, not_after) = (c.tx_id(), p.epoch + 3);

    let mut on_time = c.clone_for_control();
    on_time.goto(not_after);
    on_time
        .apply_raw(x.tx(), id, not_after, &x.signers())
        .expect("control: sent on the last day of its window, it is ordered");

    c.goto(not_after + 1);
    let before = economy(&c);
    let (rows, ids) = (c.st.contracts.len(), c.st.applied_count());
    let count = c.st.members[&buyer].count.clone();
    assert_eq!(c.apply_raw(x.tx(), id, not_after, &x.signers()), Err(Error(ET_TX_EXPIRED)));
    assert_eq!(c.st.contracts.len(), rows, "no row");
    assert_eq!(c.st.applied_count(), ids, "no id");
    assert_eq!(c.st.members[&buyer].count, count, "no stretch");
    assert_eq!(economy(&c), before);
}

/// **A purchase whose seller was suspended after both signed is refused for
/// good when any part of it is uncovered and the buyer pays its bond.** Buyer
/// 3 has 20.00 of standing, so 60.00 of the 80.00 would be the seller's IOU,
/// which a suspended seller may not originate: `ET-MEM-004` at dispatch, its
/// id spent. The buyer received the goods and owes nothing on the ledger.
///
/// Mutation that bites: drop the suspended seller's refusal in
/// `sale::purchase`; the purchase is booked.
#[test]
fn a_purchase_whose_seller_was_suspended_after_both_signed_is_refused_for_good_when_any_part_is_uncovered() {
    let mut c = Chain::founded(2, 2);
    let (seller, buyer) = (2u64, 3u64);
    c.back(0, seller, 50.0);
    c.back(0, buyer, 20.0);
    let (id, not_after) = (c.tx_id(), c.st.epoch + 20);

    enact(&mut c, ProposalKind::Suspend { member: seller });
    let rows = c.st.contracts.len();
    assert_eq!(
        c.apply_raw(sale(seller, buyer, 80.0), id, not_after, &signed(seller, buyer)),
        Err(Error(ET_MEM_SUSPENDED_NO_ORIGINATION))
    );
    assert_eq!(c.st.contracts.len(), rows, "nothing is booked");
    enact(&mut c, ProposalKind::Unsuspend { member: seller });
    assert_eq!(
        c.apply_raw(sale(seller, buyer, 80.0), id, not_after, &signed(seller, buyer)),
        Err(Error(ET_TX_REPLAY)),
        "the envelope is spent"
    );
}

/// **A purchase only its suspended seller could pay the bond for waits at
/// the gate, and is ordered once the suspension is lifted.** Buyer 3 has no
/// standing and no headroom, so the seller is the one payer, and a suspended
/// member's write budget is zero: `ET-BND-005` at the gate, which records no
/// id. The same envelope, sent again inside its window after the suspension
/// is lifted, is ordered as a whole IOU.
///
/// Mutation that bites: record the id before the gate in
/// `apply::apply_with_cache`; the refusal spends it.
#[test]
fn a_purchase_only_its_suspended_seller_could_pay_for_waits_at_the_gate() {
    let mut c = Chain::founded(2, 2);
    let (seller, buyer) = (2u64, 3u64);
    c.back(0, seller, 50.0);
    let (id, not_after) = (c.tx_id(), c.st.epoch + 20);

    enact(&mut c, ProposalKind::Suspend { member: seller });
    let ids = c.st.applied_count();
    assert_eq!(
        c.apply_raw(sale(seller, buyer, 80.0), id, not_after, &signed(seller, buyer)),
        Err(Error(ET_BOND_STATUS))
    );
    assert_eq!(c.st.applied_count(), ids, "the gate records no id");

    enact(&mut c, ProposalKind::Unsuspend { member: seller });
    let row = c.st.next_contract;
    c.apply_raw(sale(seller, buyer, 80.0), id, not_after, &signed(seller, buyer))
        .expect("the same envelope is ordered once the seller may pay again");
    assert_eq!(c.st.contracts[&row].uncovered, minor(80.0), "a whole IOU");
}

/// **A purchase signed before a re-denomination and sent after it is booked
/// at the figure both signed, in the new unit.** Nothing in the envelope
/// names the unit it was signed in, and no refusal reads one: the buyer
/// signed 80.00 when the unit was worth 1, the ledger re-denominates by 2/3,
/// and the held envelope books 80.00 of the new unit. The count is never
/// rescaled: it has no unit, only positions.
///
/// Mutation that bites: none today; this pins what the ledger does. A rule
/// that refused an envelope signed under another unit would turn it red.
#[test]
fn a_purchase_signed_before_a_redenomination_is_booked_at_its_figure_in_the_new_unit() {
    let mut c = Chain::founded(2, 2);
    let (seller, buyer) = (2u64, 3u64);
    c.back(0, seller, 50.0);
    c.back(0, buyer, 100.0);
    let p = pass(&c, buyer);
    let first = Offline { seller, buyer, amount: 10.0, pass: p, lo: p.floor, hi: p.floor + minor(10.0) };
    c.ok(first.tx(), &first.signers());
    let held = Offline { amount: 80.0, lo: first.hi, hi: first.hi, ..first };
    let (id, not_after) = (c.tx_id(), c.st.epoch + 20);
    let count = c.st.members[&buyer].count.clone();

    enact(&mut c, ProposalKind::Redenominate { num: 2, den: 3 });
    assert_eq!(c.st.members[&buyer].count, count, "no count is rescaled");
    let row = c.st.next_contract;
    c.apply_raw(held.tx(), id, not_after, &held.signers())
        .expect("the envelope signed in the old unit is ordered in the new one");
    assert_eq!(c.st.contracts[&row].outstanding, minor(80.0), "the figure both signed, not 80.00 x 2/3");
}

// ------------------------------------------------- online and offline --

/// **A purchase made online draws cover first come, as any purchase does,
/// while the buyer's offline promises are in flight; the promise it outran is
/// booked as an IOU, and nobody is sanctioned.** Buyer 1, backed 100.00,
/// signs two offline purchases from its count: 60.00 with seller 2, the first
/// 60.00 of it, and 40.00 with seller 3, the next. Seller 3 reaches a node
/// first and is covered 40.00, the 60.00 below it held for the promise not
/// yet ordered. The buyer then buys 60.00 online from seller 4: the count
/// holds nothing back from it, and it is covered whole. Seller 2 reaches a
/// node inside its window and finds the capacity gone: a whole IOU, its
/// stretch recorded. Every member is still active.
///
/// Mutation that bites: hold back for a purchase made online what the
/// buyer's offline promises hold (read the buyer's claim in `sale::purchase`
/// whatever the offline terms); the online purchase is an IOU.
#[test]
fn a_purchase_made_online_draws_cover_first_come_while_an_offline_promise_is_in_flight() {
    let mut c = Chain::founded(1, 4);
    let (buyer, first, second, online) = (1u64, 2u64, 3u64, 4u64);
    for s in [first, second, online] {
        c.back(0, s, 50.0);
    }
    c.back(0, buyer, 100.0);
    let p = pass(&c, buyer);
    let x = Offline { seller: first, buyer, amount: 60.0, pass: p, lo: p.floor, hi: p.floor + minor(60.0) };
    let y = Offline { seller: second, amount: 40.0, lo: x.hi, hi: x.hi + minor(40.0), ..x };
    assert!(x.seller_accepts() && y.seller_accepts(), "fixture: two honest claims inside the pass");
    let held = (c.tx_id(), c.st.epoch + 20);

    let ry = c.st.next_contract;
    c.ok(y.tx(), &y.signers());
    assert_eq!(c.st.contracts[&ry].covered_part(), minor(40.0), "fixture: the later promise draws its 40.00");
    let count = c.st.members[&buyer].count.clone();

    let on = c.st.next_contract;
    c.ok(sale(online, buyer, 60.0), &signed(online, buyer));
    assert_eq!(c.st.contracts[&on].covered_part(), minor(60.0), "online, the cover is drawn first come");
    assert_eq!(c.st.members[&buyer].count, count, "and nothing of the count moves");

    let rx = c.st.next_contract;
    c.apply_raw(x.tx(), held.0, held.1, &x.signers()).expect("inside its window");
    let r = &c.st.contracts[&rx];
    assert_eq!((r.covered_part(), r.uncovered), (0, minor(60.0)), "the promise outrun is a whole IOU");
    assert_eq!(top(&c, buyer), y.hi, "its stretch is recorded");
    for m in 1..=4 {
        assert_eq!(c.status(m), MemberStatus::Active, "nobody is sanctioned");
    }
}

/// **No IOU is ever covered after it is ordered.** Buyer 1, with no standing,
/// buys 80.00 from seller 2 offline: a whole IOU. Seed member 0 then backs it
/// for 100.00, and its purchase of 60.00 from seller 3 is covered whole from
/// that standing. The first row stays a whole IOU and its seller is paid
/// nothing more.
///
/// Mutation that bites: none in today's code; a rule that spends new cover on
/// an IOU already booked turns it red.
#[test]
fn an_iou_is_never_covered_after_it_is_ordered() {
    let mut c = Chain::founded(1, 3);
    let (buyer, offline_seller, online_seller) = (1u64, 2u64, 3u64);
    c.back(0, offline_seller, 50.0);
    c.back(0, online_seller, 50.0);
    let p = pass(&c, buyer);
    let x = Offline { seller: offline_seller, buyer, amount: 80.0, pass: p, lo: p.floor, hi: p.floor };
    let off = c.st.next_contract;
    c.ok(x.tx(), &x.signers());
    assert_eq!(c.st.contracts[&off].uncovered, minor(80.0), "fixture: ordered at zero capacity, a whole IOU");

    c.back(0, buyer, 100.0);
    let paid_before = c.st.members[&offline_seller].pos;
    let on = c.st.next_contract;
    c.ok(sale(online_seller, buyer, 60.0), &signed(online_seller, buyer));

    let off_row = &c.st.contracts[&off];
    assert_eq!((off_row.covered_part(), off_row.uncovered), (0, minor(80.0)), "the IOU stays an IOU");
    assert_eq!(c.st.members[&offline_seller].pos, paid_before, "and its seller is paid nothing more");
    assert_eq!(c.st.contracts[&on].covered_part(), minor(60.0), "the new cover went to the purchase that drew it");
}

/// **An honest shortfall sanctions nobody: a neighbour drew the shared cover
/// first, and the purchase is an ordinary partial IOU.** Seed member 0
/// declares 150.00 and backs buyer 1 and neighbour 2 for 100.00 each: each
/// alone could draw 100.00, the two together 150.00. Buyer 1's pass states
/// 100.00 and its wallet claims its whole pass with seller 3. The neighbour
/// then buys 100.00 online, covered, which leaves the buyer 50.00. Seller 3
/// synchronises: 50.00 covered, 50.00 IOU, and both stay active.
///
/// Mutation that bites: refuse an offline purchase whose stretch claims more
/// than the cover it finds; the purchase is refused.
#[test]
fn an_honest_shortfall_sanctions_nobody_and_leaves_an_ordinary_iou() {
    let mut c = Chain::founded_with(&[150.0], 4);
    let (buyer, neighbour, seller, shop) = (1u64, 2u64, 3u64, 4u64);
    c.back(0, seller, 20.0);
    c.back(0, shop, 20.0);
    c.back(0, buyer, 100.0);
    c.back(0, neighbour, 100.0);
    assert_eq!((c.cap(buyer), c.cap(neighbour)), (100.0, 100.0), "fixture: each alone draws 100.00");
    assert_eq!(c.st.capacity_of_set(&[buyer, neighbour]), 150.0, "fixture: the two together 150.00");

    let p = pass(&c, buyer);
    let (lo, hi) = honest_stretch(p.floor, p, 100.0);
    let x = Offline { seller, buyer, amount: 100.0, pass: p, lo, hi };
    assert!(x.seller_accepts() && hi - lo == minor(100.0), "fixture: an honest claim of the whole pass");
    let held = (c.tx_id(), c.st.epoch + 20);

    let drawn = c.st.next_contract;
    c.ok(sale(shop, neighbour, 100.0), &signed(shop, neighbour));
    assert_eq!(c.st.contracts[&drawn].covered_part(), minor(100.0), "fixture: the neighbour drew 100.00");
    assert_eq!(c.cap(buyer), 50.0, "fixture: which leaves the buyer 50.00");

    let row = c.st.next_contract;
    c.apply_raw(x.tx(), held.0, held.1, &x.signers()).expect("inside its window");
    let r = &c.st.contracts[&row];
    assert_eq!((r.covered_part(), r.uncovered), (minor(50.0), minor(50.0)), "covered as far as capacity reaches");
    assert_eq!(c.status(buyer), MemberStatus::Active, "bad luck is no sanction");
    assert_eq!(c.status(neighbour), MemberStatus::Active);
}

// ------------------------------------------------------ the count's order --

/// **The seller promised first keeps the cover whichever purchase reaches the
/// ledger first.** Buyer 1, backed 100.00, signs 60.00 to seller 2 offline,
/// claiming the first 60.00 of its count, then 60.00 to seller 3, claiming
/// the next 60.00, which its wallet shows as 40.00 covered and 20.00 IOU.
/// Run twice from the same state: seller 2 first, then seller 3 first.
/// Either way seller 2 is covered 60.00 and seller 3 40.00, the rest an IOU;
/// nobody is sanctioned.
///
/// Mutation that bites: hold nothing back below a stretch (`held` zero in
/// `count::claim`); seller 3, first, draws 60.00 and seller 2 is covered
/// 40.00.
#[test]
fn the_seller_promised_first_keeps_the_cover_whichever_reaches_the_ledger_first() {
    let mut c = Chain::founded(1, 3);
    let (buyer, s2, s3) = (1u64, 2u64, 3u64);
    c.back(0, s2, 50.0);
    c.back(0, s3, 50.0);
    c.back(0, buyer, 100.0);
    let p = pass(&c, buyer);
    let earlier = Offline { seller: s2, buyer, amount: 60.0, pass: p, lo: p.floor, hi: p.floor + minor(60.0) };
    let later = Offline { seller: s3, lo: earlier.hi, hi: earlier.hi + minor(60.0), ..earlier };

    let mut flipped = c.clone_for_control();
    let covered = |c: &mut Chain, order: [Offline; 2]| {
        let mut by_seller = [0u64; 2];
        for o in order {
            let row = c.st.next_contract;
            c.ok(o.tx(), &o.signers());
            by_seller[(o.seller - s2) as usize] = c.st.contracts[&row].covered_part();
        }
        by_seller
    };
    let a = covered(&mut c, [earlier, later]);
    let b = covered(&mut flipped, [later, earlier]);
    assert_eq!(a, [minor(60.0), minor(40.0)], "in the count's order");
    assert_eq!(b, a, "whichever reaches the ledger first");
    assert_eq!((c.status(buyer), flipped.status(buyer)), (MemberStatus::Active, MemberStatus::Active));
}

/// **Two offline stretches that overlap: the later booked draws only what no
/// recorded stretch claims, and nobody is sanctioned.** Buyer 1, backed
/// 100.00, signs 100.00 to seller 2 offline, claiming the first 100.00 of
/// its count; a second device, or a wallet restored from the phrase, signs
/// 100.00 to seller 3 from the middle of it, claiming the 50.00 above and 50.00
/// past it. Run twice from the same state. Seller 2 first: covered 100.00,
/// and seller 3 a whole IOU. Seller 3 first: the 50.00 below its stretch is
/// held for the promise not yet ordered, so it is covered 50.00; seller 2
/// then draws the 50.00 of its stretch nothing recorded claims. Either way
/// seller 2 is covered the part of its stretch only it claims, the cover
/// drawn is the same, and the buyer stays active. The part both claim goes
/// to the one that reached the ledger first: the ledger cannot see a promise
/// before it arrives.
///
/// Mutation that bites: hold nothing back below a stretch (`held` zero in
/// `count::claim`); seller 3, first, draws the whole 100.00 and seller 2 is
/// a whole IOU.
#[test]
fn two_overlapping_offline_stretches_are_booked_on_what_no_recorded_stretch_claims() {
    let mut c = Chain::founded(1, 3);
    let (buyer, s2, s3) = (1u64, 2u64, 3u64);
    c.back(0, s2, 50.0);
    c.back(0, s3, 50.0);
    c.back(0, buyer, 100.0);
    let p = pass(&c, buyer);
    let x = Offline { seller: s2, buyer, amount: 100.0, pass: p, lo: p.floor, hi: p.floor + minor(100.0) };
    let y = Offline { seller: s3, lo: p.floor + minor(50.0), hi: p.floor + minor(150.0), ..x };

    let mut flipped = c.clone_for_control();
    let covered = |c: &mut Chain, order: [Offline; 2]| {
        let mut by_seller = [0u64; 2];
        for o in order {
            let row = c.st.next_contract;
            c.ok(o.tx(), &o.signers());
            by_seller[(o.seller - s2) as usize] = c.st.contracts[&row].covered_part();
        }
        by_seller
    };
    let a = covered(&mut c, [x, y]);
    let b = covered(&mut flipped, [y, x]);
    assert_eq!(a, [minor(100.0), 0], "seller 2 first: covered whole, seller 3 an IOU");
    assert_eq!(b, [minor(50.0), minor(50.0)], "seller 3 first: the part only seller 2 claims is held for it");
    assert_eq!(a.iter().sum::<u64>(), b.iter().sum::<u64>(), "the same cover is drawn either way");
    assert_eq!((c.status(buyer), flipped.status(buyer)), (MemberStatus::Active, MemberStatus::Active));
}

/// **A purchase signed as an IOU from the start stays one, whatever capacity
/// it finds.** Buyer 1, with no standing, takes a pass stating nothing above
/// its floor and signs 80.00 with seller 2 offline: its stretch is empty, and
/// both wallets show a whole IOU. Before seller 2 synchronises, seed member 0
/// backs the buyer for 100.00. The purchase claims no cover, so it draws
/// none: a whole IOU.
///
/// Mutation that bites: read the stretch out of the cap in `sale::purchase`
/// (`r` in place of `r.min(free)`, and no `free > 0` in `can_cover`); the
/// purchase is covered 80.00.
#[test]
fn a_purchase_signed_as_an_iou_from_the_start_stays_one_whatever_capacity_it_finds() {
    let mut c = Chain::founded(1, 2);
    let (buyer, seller) = (1u64, 2u64);
    c.back(0, seller, 50.0);
    let p = pass(&c, buyer);
    let (lo, hi) = honest_stretch(p.floor, p, 80.0);
    assert_eq!(hi - lo, 0, "fixture: nothing to claim, an empty stretch");
    let x = Offline { seller, buyer, amount: 80.0, pass: p, lo, hi };
    let held = (c.tx_id(), c.st.epoch + 20);

    c.back(0, buyer, 100.0);
    let row = c.st.next_contract;
    c.apply_raw(x.tx(), held.0, held.1, &x.signers()).expect("inside its window");
    let r = &c.st.contracts[&row];
    assert_eq!((r.covered_part(), r.uncovered), (0, minor(80.0)), "an IOU from the start");
}

/// **An offline purchase draws no more cover than its stretch claims,
/// whatever room the buyer has.** Buyer 1, backed 100.00, buys 80.00 from
/// seller 2 with no node answering, its wallet claiming only the next 30.00
/// of its count. The ledger covers 30.00, books the other 50.00 an IOU, and
/// records the stretch as signed.
///
/// Mutation that bites: drop the stretch's length from the cap (`r` in place
/// of `r.min(free)` in `sale::purchase`); the purchase is covered 80.00.
#[test]
fn an_offline_purchase_draws_no_more_cover_than_its_stretch_claims() {
    let mut c = Chain::founded(1, 2);
    let (buyer, seller) = (1u64, 2u64);
    c.back(0, seller, 50.0);
    c.back(0, buyer, 100.0);
    let p = pass(&c, buyer);
    let short = Offline { seller, buyer, amount: 80.0, pass: p, lo: p.floor, hi: p.floor + minor(30.0) };
    let row = c.st.next_contract;
    c.ok(short.tx(), &short.signers());
    let r = &c.st.contracts[&row];
    assert_eq!((r.covered_part(), r.uncovered), (minor(30.0), minor(50.0)), "covered as far as the stretch");
    assert_eq!(top(&c, buyer), short.hi, "and the stretch recorded as signed");
}

/// **An accomplice carrying a made-up ceiling takes none of the cover
/// promised to an honest seller.** Buyer 1, backed 100.00, claims its whole
/// pass with seller 2. It then signs 100.00 with seller 3, an accomplice,
/// claiming the next 100.00 under a pass whose ceiling it made up: no honest
/// seller would accept the stretch under the real pass, and the accomplice
/// does not check. The ledger reads no pass: the accomplice's stretch is free,
/// but everything below it is held for the stretch not yet ordered, so it is
/// booked an IOU with no cover, and seller 2 is covered whole.
///
/// Mutation that bites: cap the accomplice's cover by its stretch's length
/// alone (`held` zero in `count::claim`); it is covered again.
#[test]
fn an_accomplice_carrying_a_made_up_ceiling_takes_none_of_the_cover_promised_to_an_honest_seller() {
    let mut c = Chain::founded(1, 3);
    let (buyer, honest, accomplice) = (1u64, 2u64, 3u64);
    c.back(0, honest, 50.0);
    c.back(0, accomplice, 50.0);
    c.back(0, buyer, 100.0);
    let real = pass(&c, buyer);
    let (lo, hi) = honest_stretch(real.floor, real, 100.0);
    let x = Offline { seller: honest, buyer, amount: 100.0, pass: real, lo, hi };
    let made_up = Pass { ceiling: real.ceiling + minor(100.0), ..real };
    let y = Offline { seller: accomplice, buyer, amount: 100.0, pass: made_up, lo: hi, hi: hi + minor(100.0) };
    assert!(x.seller_accepts() && y.seller_accepts(), "each check passes against the pass it was shown");
    assert!(!Offline { pass: real, ..y }.seller_accepts(), "an honest seller shown the real pass refuses it");
    let held = (c.tx_id(), c.st.epoch + 20);

    let ry = c.st.next_contract;
    c.ok(y.tx(), &y.signers());
    assert_eq!(c.st.contracts[&ry].covered_part(), 0, "the accomplice holds no cover");

    let rx = c.st.next_contract;
    c.apply_raw(x.tx(), held.0, held.1, &x.signers()).expect("inside its window");
    assert_eq!(c.st.contracts[&rx].covered_part(), minor(100.0), "the honest seller is covered whole");
    assert_eq!(c.status(buyer), MemberStatus::Active);
}

// ------------------------------------------------------ the cover window --

/// **Inside its cover window an offline purchase is covered; past it, it is
/// booked as an IOU and claims nothing.** Buyer 1, backed 100.00, signs 80.00
/// to seller 2 under a pass, its window as long as an offline purchase may
/// carry. Sent in the last epoch of the cover window, it is covered whole and
/// its stretch recorded; the same envelope sent an epoch later, on a control
/// ledger, is booked a whole IOU and the count does not move.
///
/// Mutation that bites: read the cover window past its end
/// (`count::within_cover_window` answering true); the late purchase is
/// covered.
#[test]
fn inside_its_cover_window_an_offline_purchase_is_covered_and_past_it_an_iou() {
    let mut c = Chain::founded(1, 2);
    let (buyer, seller) = (1u64, 2u64);
    c.back(0, seller, 50.0);
    c.back(0, buyer, 100.0);
    let p = pass(&c, buyer);
    let x = Offline { seller, buyer, amount: 80.0, pass: p, lo: p.floor, hi: p.floor + minor(80.0) };
    let (id, not_after) = (c.tx_id(), p.epoch + OFFLINE_WINDOW_EPOCHS);
    let mut late = c.clone_for_control();

    c.goto(p.epoch + window(&c));
    let row = c.st.next_contract;
    c.apply_raw(x.tx(), id, not_after, &x.signers()).expect("inside its window");
    assert_eq!(c.st.contracts[&row].covered_part(), minor(80.0), "covered in the cover window's last epoch");
    assert_eq!(top(&late, buyer), p.floor, "fixture: the control's count is where the pass read it");
    assert_eq!(top(&c, buyer), x.hi, "its stretch recorded");

    late.goto(p.epoch + window(&late) + 1);
    let count = late.st.members[&buyer].count.clone();
    let row = late.st.next_contract;
    late.apply_raw(x.tx(), id, not_after, &x.signers())
        .expect("past the cover window, still inside its own: booked, not refused");
    let r = &late.st.contracts[&row];
    assert_eq!((r.covered_part(), r.uncovered), (0, minor(80.0)), "a whole IOU");
    assert_eq!(late.st.members[&buyer].count, count, "and it claims nothing of the count");
}

/// **What the count holds back for a promise that never arrives is free again
/// once the cover window of the stretch above it has passed, with no act by
/// anyone.** Buyer 1, backed 100.00, signs 60.00 to seller 2 offline,
/// claiming the first 60.00 of its count, and the purchase is never sent in
/// time to be covered. It signs 60.00 more to seller 3 above it, under the
/// same pass: booked at once, covered 40.00, the 60.00 below held. Inside the
/// cover window, a third offline purchase of 60.00 above both, under a fresh
/// pass, finds the capacity left held and is an IOU. Once the window has
/// passed, the same purchase is covered as far as the capacity left reaches. Seller 2's purchase
/// then arrives inside its own window: booked as an IOU, refused for nothing.
///
/// Mutation that bites: settle the floor under no recorded stretch
/// (`floor_now` returning `count.settled`); the 60.00 stays held and the
/// third purchase is an IOU past the window too.
#[test]
fn what_a_lapsed_promise_held_is_free_again_once_the_window_above_it_has_passed() {
    let mut c = Chain::founded(1, 4);
    let (buyer, s2, s3, s4) = (1u64, 2u64, 3u64, 4u64);
    for s in [s2, s3, s4] {
        c.back(0, s, 50.0);
    }
    c.back(0, buyer, 100.0);
    let p = pass(&c, buyer);
    let lapsed = Offline { seller: s2, buyer, amount: 60.0, pass: p, lo: p.floor, hi: p.floor + minor(60.0) };
    let held = (c.tx_id(), p.epoch + OFFLINE_WINDOW_EPOCHS);
    let above = Offline { seller: s3, lo: lapsed.hi, hi: lapsed.hi + minor(60.0), ..lapsed };
    let row = c.st.next_contract;
    c.ok(above.tx(), &above.signers());
    assert_eq!(c.st.contracts[&row].covered_part(), minor(40.0), "fixture: 60.00 held below it");

    let third = |c: &Chain| {
        let q = pass(c, buyer);
        Offline { seller: s4, buyer, amount: 60.0, pass: q, lo: above.hi, hi: above.hi + minor(60.0) }
    };
    let mut inside = c.clone_for_control();
    inside.goto(p.epoch + window(&inside));
    let z = third(&inside);
    let row = inside.st.next_contract;
    inside.ok(z.tx(), &z.signers());
    assert_eq!(inside.st.contracts[&row].covered_part(), 0, "inside the window, the 60.00 left is held");

    c.goto(p.epoch + window(&c) + 1);
    let z = third(&c);
    let room = c.st.capacity_of_minor(buyer);
    assert!(room > minor(50.0), "fixture: what is left of the buyer's capacity, net of decay ({room})");
    let row = c.st.next_contract;
    c.ok(z.tx(), &z.signers());
    assert_eq!(c.st.contracts[&row].covered_part(), room.min(minor(60.0)), "past it, free again with no act by anyone");

    let late = c.st.next_contract;
    c.apply_raw(lapsed.tx(), held.0, held.1, &lapsed.signers())
        .expect("inside its own window, booked");
    assert_eq!(c.st.contracts[&late].uncovered, minor(60.0), "a whole IOU");
    assert_eq!(c.status(buyer), MemberStatus::Active);
}

/// **A stretch that starts below the floor is booked as an IOU, not refused,
/// and claims nothing.** Buyer 1, backed 100.00, books an offline purchase
/// of 20.00 claiming its count from 50.00 to 70.00, under a pass. Once that
/// stretch's cover window has passed, the floor is its end. A purchase under
/// a later pass, inside its own cover window, claiming the count from
/// nothing to 20.00 (a second device's, or a restored wallet's), starts below
/// the floor: booked a whole IOU, and the count does not move.
///
/// Mutation that bites: refuse a stretch below the floor in `count::claim`
/// (an error where it answers `None`); the purchase is refused.
#[test]
fn a_stretch_below_the_floor_is_booked_as_an_iou_and_claims_nothing() {
    let mut c = Chain::founded(1, 3);
    let (buyer, s2, s3) = (1u64, 2u64, 3u64);
    c.back(0, s2, 50.0);
    c.back(0, s3, 50.0);
    c.back(0, buyer, 100.0);
    let p = pass(&c, buyer);
    let recorded =
        Offline { seller: s2, buyer, amount: 20.0, pass: p, lo: p.floor + minor(50.0), hi: p.floor + minor(70.0) };
    c.ok(recorded.tx(), &recorded.signers());
    let later = Pass { epoch: p.epoch + 1, ..p };
    c.goto(p.epoch + window(&c) + 1);
    assert_eq!(Figures::of(&c.st, &c.st.members[&buyer].count).floor, recorded.hi, "fixture: the floor settled");
    assert!(c.st.epoch <= later.epoch + window(&c), "fixture: the purchase is inside its own cover window");

    let below = Offline { seller: s3, buyer, amount: 20.0, pass: later, lo: p.floor, hi: p.floor + minor(20.0) };
    let count = c.st.members[&buyer].count.clone();
    let row = c.st.next_contract;
    c.ok(below.tx(), &below.signers());
    let r = &c.st.contracts[&row];
    assert_eq!((r.covered_part(), r.uncovered), (0, minor(20.0)), "a whole IOU");
    assert_eq!(c.st.members[&buyer].count, count, "and the count does not move");
}

// ---------------------------------------------------------- suspensions --

/// **A purchase whose buyer a vote suspended after its pass is booked as an
/// IOU, not refused.** Founders 0 and 1; buyer 2, backed 100.00, takes a pass
/// and signs 80.00 with seller 3 offline. Before seller 3 synchronises the
/// founders suspend the buyer. The purchase was signed under a pass read
/// while the buyer was active, so the ledger books it: the suspended buyer
/// draws no cover, and seller 3 holds an IOU of 80.00 on it. Its stretch is
/// recorded.
///
/// Mutation that bites: refuse a suspended buyer whatever the pass's epoch
/// (`suspended_buyer` false in `sale::purchase`); the purchase is refused
/// `ET-MEM-002`.
#[test]
fn a_purchase_whose_buyer_was_suspended_after_its_pass_is_booked_as_an_iou() {
    let mut c = Chain::founded(2, 2);
    let (buyer, seller) = (2u64, 3u64);
    c.back(0, seller, 50.0);
    c.back(0, buyer, 100.0);
    let p = pass(&c, buyer);
    let (lo, hi) = honest_stretch(p.floor, p, 80.0);
    let x = Offline { seller, buyer, amount: 80.0, pass: p, lo, hi };
    let held = (c.tx_id(), c.st.epoch + 20);

    enact(&mut c, ProposalKind::Suspend { member: buyer });
    assert!(p.epoch <= c.st.members[&buyer].suspended_at.expect("a voted suspension keeps its epoch"));
    let row = c.st.next_contract;
    assert_eq!(
        c.apply_raw(x.tx(), held.0, held.1, &x.signers()),
        Ok(()),
        "signed under a pass read while the buyer was active, it is booked"
    );
    let r = &c.st.contracts[&row];
    assert_eq!((r.debtor, r.creditor), (buyer, seller));
    assert_eq!((r.covered_part(), r.uncovered), (0, minor(80.0)), "a suspended buyer draws no cover");
    assert_eq!(c.status(buyer), MemberStatus::Suspended);
    assert_eq!(top(&c, buyer), hi, "the stretch is recorded");
}

/// **The seller of a buyer suspended after its pass pays the write's bond, as
/// for any purchase: with no budget its purchase waits, and is booked once it
/// can pay.** As above, but seller 3 is a shop that only sells: no
/// allowance, no standing, and the suspended buyer's write budget is zero.
/// Sent, the purchase is refused at the bond gate, which records no id. Once
/// seed member 0 backs the shop, the same envelope, sent again inside its
/// window, is booked as an IOU with no cover.
///
/// Mutation that bites: make an offline purchase free at the gate (a
/// `bond_multiple` of zero for a `Sale` carrying offline terms); the first
/// send is booked.
#[test]
fn the_seller_pays_the_bond_of_a_purchase_whose_buyer_was_suspended_after_its_pass() {
    let mut c = Chain::founded(2, 2);
    let (buyer, seller) = (2u64, 3u64);
    c.back(0, buyer, 100.0);
    let p = pass(&c, buyer);
    let (lo, hi) = honest_stretch(p.floor, p, 80.0);
    let x = Offline { seller, buyer, amount: 80.0, pass: p, lo, hi };
    let held = (c.tx_id(), c.st.epoch + 20);
    enact(&mut c, ProposalKind::Suspend { member: buyer });

    let ids = c.st.applied_count();
    let refused = c.apply_raw(x.tx(), held.0, held.1, &x.signers());
    assert!(
        matches!(refused, Err(Error(code)) if code.starts_with("ET-BND")),
        "with nobody on it able to pay, refused at the bond gate: {refused:?}"
    );
    assert_eq!(c.st.applied_count(), ids, "the gate records no id");

    c.back(0, seller, 50.0);
    let row = c.st.next_contract;
    c.apply_raw(x.tx(), held.0, held.1, &x.signers())
        .expect("once the seller can pay, the same envelope is booked");
    let r = &c.st.contracts[&row];
    assert_eq!((r.creditor, r.covered_part(), r.uncovered), (seller, 0, minor(80.0)), "an IOU with no cover");
}

/// **A purchase a suspended buyer signed online, or offline under a pass
/// read after the suspension, is refused.** The suspension's epoch is the
/// line: a pass read at an epoch after it was read while the buyer was
/// suspended already, which no node signs, and an online purchase is the
/// buyer's own act under the sanction. Both are refused `ET-MEM-002`.
///
/// Mutation that bites: read `pass_epoch <= suspended_at` as always true in
/// `count::suspended_after_pass`; the offline purchase under the later pass
/// is booked.
#[test]
fn a_suspended_buyer_signs_nothing_new() {
    let mut c = Chain::founded(2, 2);
    let (buyer, seller) = (2u64, 3u64);
    c.back(0, seller, 50.0);
    c.back(0, buyer, 100.0);
    enact(&mut c, ProposalKind::Suspend { member: buyer });
    c.goto(c.st.epoch + 1);
    c.err(sale(seller, buyer, 10.0), &signed(seller, buyer), ET_MEM_NOT_ACTIVE);
    let p = pass(&c, buyer);
    let x = Offline { seller, buyer, amount: 10.0, pass: p, lo: p.floor, hi: p.floor + minor(10.0) };
    c.err(x.tx(), &x.signers(), ET_MEM_NOT_ACTIVE);
}

/// **A copy of an offline purchase carrying one more signature is applied
/// once.** Anybody who sees the envelope may add a signature of its own: the
/// copy has another hash but the same id, since the digest both parties
/// signed leaves the signers out. Sent after the genuine one it is refused
/// `ET-TX-001` before dispatch, so its stretch is never read a second time:
/// one row, and the count as the first left it.
///
/// Mutation that bites: drop the replay check in `apply::apply_with_cache`;
/// the copy books a second row.
#[test]
fn a_copy_of_an_offline_purchase_carrying_one_more_signature_is_applied_once() {
    let mut c = Chain::founded(1, 2);
    let (buyer, seller) = (1u64, 2u64);
    c.back(0, seller, 50.0);
    c.back(0, buyer, 100.0);
    let p = pass(&c, buyer);
    let (lo, hi) = honest_stretch(p.floor, p, 80.0);
    let x = Offline { seller, buyer, amount: 80.0, pass: p, lo, hi };
    let (id, not_after) = (c.tx_id(), c.st.epoch + 20);
    c.apply_raw(x.tx(), id, not_after, &x.signers())
        .expect("the genuine envelope is booked");
    let (rows, count) = (c.st.contracts.len(), c.st.members[&buyer].count.clone());

    let copy = [key(buyer as usize), key(seller as usize), stranger_key(7)];
    assert_eq!(c.apply_raw(x.tx(), id, not_after, &copy), Err(Error(ET_TX_REPLAY)));
    assert_eq!(c.st.contracts.len(), rows, "one row");
    assert_eq!(c.st.members[&buyer].count, count, "and the count as the first left it");
}

/// **A suspended member still extinguishes what it owes: it is paid for what
/// it sells, and it repays in kind.** Founders 0 and 1; member 2, with no
/// standing, owes seller 3 an IOU of 80.00, and the founders suspend it. It
/// sells 30.00 to member 4, who is covered and pays the bond: the receipt
/// pays its IOU down to 50.00. It then sells 50.00 to seller 3, its creditor,
/// which only nets, is free and settles the row. Owing nothing, it may leave.
///
/// Mutation that bites: refuse a suspended seller outright in
/// `sale::purchase` (the sale to member 4 is refused), or in `sale::repay`
/// (the repayment is refused); either way the IOU stands.
#[test]
fn a_suspended_member_still_extinguishes_what_it_owes() {
    let mut c = Chain::founded(2, 3);
    let (cheat, seller, customer) = (2u64, 3u64, 4u64);
    c.back(0, seller, 50.0);
    c.back(0, customer, 200.0);
    let row = c.st.next_contract;
    c.ok(sale(seller, cheat, 80.0), &signed(seller, cheat));
    assert_eq!(c.st.contracts[&row].uncovered, minor(80.0), "fixture: a whole IOU");
    enact(&mut c, ProposalKind::Suspend { member: cheat });

    c.ok(sale(cheat, customer, 30.0), &signed(cheat, customer));
    assert_eq!(c.st.contracts[&row].outstanding, minor(50.0), "paid for what it sold, the IOU falls");

    c.ok(Tx::repayment(cheat, seller, 50.0), &[key(cheat as usize), key(seller as usize)]);
    assert_eq!(c.st.contracts[&row].outstanding, 0, "repaid in kind");
    assert_eq!(c.st.members[&cheat].debt_out, 0, "it owes nothing");
    c.ask_to_leave(cheat, &[key(cheat as usize)]);
    c.ok(Tx::Exit { member: cheat }, &[key(cheat as usize)]);
    assert_eq!(c.status(cheat), MemberStatus::Exited);
    assert_eq!(c.st.members[&cheat].suspended_at, None, "an exit keeps no epoch of suspension");
}

/// **A repayment records nothing of the count.** Member 2, with no standing,
/// owes seller 3 an IOU of 80.00; with no node answering it sells 30.00 back
/// to its creditor, whose wallet signs the offline terms as any buyer's
/// does. The sale only nets: it draws no cover, so it claims none, and the
/// creditor's count does not move.
///
/// Mutation that bites: record the stretch of an offline repayment in
/// `sale::repay` (`count::record` behind the screen); the creditor's count
/// moves.
#[test]
fn a_repayment_records_nothing_of_the_count() {
    let mut c = Chain::founded(2, 3);
    let (debtor, creditor) = (2u64, 3u64);
    c.back(0, creditor, 50.0);
    let row = c.st.next_contract;
    c.ok(sale(creditor, debtor, 80.0), &signed(creditor, debtor));
    assert_eq!(c.st.contracts[&row].uncovered, minor(80.0), "fixture: a whole IOU");
    let p = pass(&c, creditor);
    let repaid =
        Offline { seller: debtor, buyer: creditor, amount: 30.0, pass: p, lo: p.floor, hi: p.floor + minor(30.0) };
    let count = c.st.members[&creditor].count.clone();
    c.ok(repaid.tx(), &repaid.signers());
    assert_eq!(c.st.contracts[&row].outstanding, minor(50.0), "fixture: the sale only repaid");
    assert_eq!(c.st.members[&creditor].count, count, "and the count did not move");
}

// ------------------------------------------------------------- refusals --

/// **A stretch no purchase can claim is refused, and nothing is booked**
/// (`ET-CNT-001`): one that starts past its end, one longer than the
/// purchase, one that reaches past `MAX_COUNT`.
///
/// Mutation that bites: drop the `s.len() > amount` clause in
/// `count::screen`; the stretch longer than the purchase is booked.
#[test]
fn a_stretch_no_purchase_can_claim_is_refused() {
    let mut c = Chain::founded(1, 2);
    let (buyer, seller) = (1u64, 2u64);
    c.back(0, seller, 50.0);
    c.back(0, buyer, 100.0);
    let p = pass(&c, buyer);
    let rows = c.st.contracts.len();
    let at = p.floor;
    for (lo, hi) in [(at + 10, at), (at, at + minor(10.0) + 1), (MAX_COUNT - 5, MAX_COUNT + 5)] {
        let bad = Offline { seller, buyer, amount: 10.0, pass: p, lo, hi };
        c.err(bad.tx(), &bad.signers(), ET_CNT_BAD_STRETCH);
    }
    assert_eq!(c.st.contracts.len(), rows, "nothing is booked");
    let fits = Offline { seller, buyer, amount: 10.0, pass: p, lo: at, hi: at + minor(10.0) };
    c.ok(fits.tx(), &fits.signers());
}

/// **An offline purchase the ledger cannot take is refused** (`ET-CNT-004`):
/// under a pass read at an epoch the ledger has not reached, with a window
/// that ends past the longest an offline purchase carries
/// (`OFFLINE_WINDOW_EPOCHS` after the pass), or naming a buyer with no
/// account: a first purchase is never made offline.
///
/// Mutation that bites: drop the window clause in `count::screen`; the
/// purchase carried past its window is booked.
#[test]
fn an_offline_purchase_the_ledger_cannot_take_is_refused() {
    let mut c = Chain::founded(1, 2);
    let (buyer, seller) = (1u64, 2u64);
    c.back(0, seller, 50.0);
    c.back(0, buyer, 100.0);
    c.goto(c.st.epoch + 10);
    assert_eq!(OFFLINE_WINDOW_EPOCHS, edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS);
    let p = pass(&c, buyer);
    let x = Offline { seller, buyer, amount: 10.0, pass: p, lo: p.floor, hi: p.floor + minor(10.0) };

    let future = Offline { pass: Pass { epoch: c.st.epoch + 1, ..p }, ..x };
    c.err(future.tx(), &future.signers(), ET_CNT_OFFLINE);

    let old = Offline { pass: Pass { epoch: c.st.epoch - 8, ..p }, ..x };
    let window = c.st.epoch + 30;
    assert!(window > old.pass.epoch + OFFLINE_WINDOW_EPOCHS, "fixture: a window past the purchase's");
    let id = c.tx_id();
    assert_eq!(c.apply_raw(old.tx(), id, window, &old.signers()), Err(Error(ET_CNT_OFFLINE)));
    let id = c.tx_id();
    c.apply_raw(old.tx(), id, old.pass.epoch + OFFLINE_WINDOW_EPOCHS, &old.signers())
        .expect("the same purchase inside its window is booked");

    let newcomer = stranger_key(3);
    let first = Tx::Sale {
        seller: Party::Member(seller),
        buyer: Party::Key(newcomer),
        amount: 10.0,
        maturity_epochs: MATURITY,
        arb: None,
        offline: Some(OfflineTerms { pass_epoch: c.st.epoch, stretch: Stretch { lo: 0, hi: minor(10.0) } }),
    };
    c.err(first, &[newcomer, key(seller as usize)], ET_CNT_OFFLINE);
}

/// **A run of offline purchases under passes read in one checkpoint is kept
/// as one stretch**, and one under a pass of the next checkpoint as another:
/// what the ledger keeps per member is one entry per checkpoint an honest
/// wallet bought in, not one per purchase.
///
/// Mutation that bites: never join (`join` inserting each piece alone); the
/// three purchases of the first checkpoint are three entries.
#[test]
fn a_run_of_offline_purchases_in_one_checkpoint_is_kept_as_one_stretch() {
    let mut c = Chain::founded(1, 2);
    let (buyer, seller) = (1u64, 2u64);
    c.back(0, seller, 50.0);
    c.back(0, buyer, 100.0);
    let last_of_one = c.st.epoch.next_multiple_of(CHECKPOINT_EPOCHS) + CHECKPOINT_EPOCHS - 1;
    c.goto(last_of_one);
    let entries = c.st.members[&buyer].count.stretches.len();
    let p = pass(&c, buyer);
    let mut at = p.floor;
    for _ in 0..3 {
        let x = Offline { seller, buyer, amount: 5.0, pass: p, lo: at, hi: at + minor(5.0) };
        c.ok(x.tx(), &x.signers());
        at = x.hi;
    }
    assert_eq!(c.st.members[&buyer].count.stretches.len(), entries + 1, "one entry for the checkpoint");
    c.goto(last_of_one + 1);
    let q = Pass { epoch: c.st.epoch, ..p };
    let x = Offline { seller, buyer, amount: 5.0, pass: q, lo: at, hi: at + minor(5.0) };
    c.ok(x.tx(), &x.signers());
    assert_eq!(c.st.members[&buyer].count.stretches.len(), entries + 2, "a new checkpoint, a new entry");
}

// ---------------------------------------------------------------- audit --

/// One hand-made change to a state.
type Craft = Box<dyn Fn(&mut State)>;

/// Member 1's count, to craft.
fn count(st: &mut State) -> &mut Count {
    &mut st.members.get_mut(&1).expect("member 1").count
}

/// **The audit holds a count to what offline purchases could have recorded,
/// and an epoch of suspension to a suspension**: a recorded stretch below the
/// floor, empty, past `MAX_COUNT`, or naming a pass read at an epoch the
/// ledger has not reached; a floor past `MAX_COUNT`; an epoch of suspension
/// on an active member or from the future. Each is refused, named.
///
/// Mutation that bites: drop `count_row` from `invariants::audit_inner`;
/// every crafted state passes.
#[test]
fn the_audit_refuses_a_count_no_transition_records() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 2, 50.0);
    c.back(0, 1, 100.0);
    let p = pass(&c, 1);
    let x = Offline { seller: 2, buyer: 1, amount: 10.0, pass: p, lo: p.floor, hi: p.floor + minor(10.0) };
    c.ok(x.tx(), &x.signers());
    edet_state::invariants::audit(&c.st).expect("fixture: the ledger audits clean");
    let at = x.lo;
    let epoch = c.st.epoch;
    let crafted: Vec<(&str, Craft)> = vec![
        ("below the floor", Box::new(move |st: &mut State| count(st).settled = at + 1)),
        (
            "empty",
            Box::new(move |st: &mut State| {
                count(st)
                    .stretches
                    .insert(at + minor(20.0), Recorded { hi: at + minor(20.0), pass_epoch: epoch });
            }),
        ),
        (
            "past the highest",
            Box::new(move |st: &mut State| {
                count(st)
                    .stretches
                    .insert(at, Recorded { hi: MAX_COUNT + 1, pass_epoch: epoch });
            }),
        ),
        (
            "from the future",
            Box::new(move |st: &mut State| {
                count(st).stretches.insert(at, Recorded { hi: at + 1, pass_epoch: epoch + 1 });
            }),
        ),
        ("a floor past the highest", Box::new(|st: &mut State| count(st).settled = MAX_COUNT + 1)),
        (
            "an epoch on an active member",
            Box::new(move |st: &mut State| st.members.get_mut(&1).unwrap().suspended_at = Some(epoch)),
        ),
        (
            "an epoch from the future",
            Box::new(move |st: &mut State| {
                let m = st.members.get_mut(&1).unwrap();
                m.status = MemberStatus::Suspended;
                m.suspended_at = Some(epoch + 1);
            }),
        ),
    ];
    for (what, craft) in crafted {
        let mut st = c.st.clone();
        craft(&mut st);
        assert!(edet_state::invariants::audit(&st).is_err(), "a count {what} passed the audit");
    }
}

// ----------------------------------------------------------- properties --

/// A deterministic stream for the properties below.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// One device's wallet: where its count stands, and the pass it holds.
#[derive(Clone, Copy)]
struct Wallet {
    next: u64,
    pass: Option<Pass>,
}

/// A purchase both signed, waiting to be sent: the envelope and its offline
/// terms, if it was made with no node answering.
struct Pending {
    tx: Tx,
    signers: [Key; 2],
    id: [u8; 32],
    not_after: u64,
    buyer: MemberId,
    terms: Option<OfflineTerms>,
}

const PASS_LIFE: u64 = edet_kernel::constants::MAX_PASS_LIFE_EPOCHS;
const WINDOW: u64 = edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS;

/// A community of `members` accounts behind one seed member, each backed for
/// 100.00 out of a seed that carries `seed`: neighbours who draw one pool.
fn neighbourhood(seed: f64, members: u64) -> Chain {
    let mut c = Chain::founded_with(&[seed], members as usize);
    for m in 1..=members {
        c.back(0, m, 100.0);
    }
    c
}

/// **An honest single device composes a purchase**: online, the whole amount
/// and no terms; offline, under a pass it read at most `PASS_LIFE` epochs
/// ago (a fresh one one time in three), from where its count stands (the end
/// of its own last stretch, or the pass's top if higher) as far as the
/// pass's ceiling, sent inside the window an offline purchase carries.
fn compose(c: &mut Chain, w: &mut Wallet, rng: &mut Rng, buyer: MemberId, seller: MemberId, offline: bool) -> Pending {
    let amount = (5 + rng.below(56)) as f64;
    let epoch = c.st.epoch;
    let (terms, not_after) = if offline {
        let stale = w.pass.is_none_or(|p| p.epoch + PASS_LIFE < epoch);
        if stale || rng.below(3) == 0 {
            w.pass = Some(pass(c, buyer));
        }
        let p = w.pass.expect("a pass");
        let (lo, hi) = honest_stretch(w.next, p, amount);
        w.next = hi;
        let last = p.epoch + OFFLINE_WINDOW_EPOCHS;
        (Some(OfflineTerms { pass_epoch: p.epoch, stretch: Stretch { lo, hi } }), epoch + rng.below(last - epoch + 1))
    } else {
        (None, epoch + rng.below(WINDOW + 1))
    };
    let tx = Tx::Sale {
        seller: Party::Member(seller),
        buyer: Party::Member(buyer),
        amount,
        maturity_epochs: MATURITY,
        arb: None,
        offline: terms,
    };
    Pending { tx, signers: signed(seller, buyer), id: c.tx_id(), not_after, buyer, terms }
}

/// **The settle rule's invariant: an honest single device's offline promise
/// ordered inside its cover window never starts below the floor, and claims
/// only what no recorded stretch claims.** Each member buys online and
/// offline from one device, whose stretches follow one another in the order
/// it signs them under passes read in that order; its purchases wait in a
/// pool for any part of their window, neighbours draw the one pool of cover
/// first, days pass and stakes decay. At every delivery of an offline
/// purchase inside its cover window (a sale that only nets is a repayment,
/// which claims nothing), its stretch starts at or above the floor the count
/// settles to and no recorded stretch claims any of it; once booked, it is
/// recorded. No purchase is refused on its count, and nobody is suspended.
///
/// Mutation that bites: settle under every recorded stretch whatever its
/// pass (drop the `within_cover_window` filter in `count::floor_now`); a
/// promise that waited is found below the floor.
#[test]
fn an_honest_devices_promise_inside_its_cover_window_never_starts_below_the_floor() {
    let mut checked = 0;
    for seed in 1..=24u64 {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ seed);
        let members = 6u64;
        let mut c = neighbourhood(450.0, members);
        let mut wallets = vec![Wallet { next: 0, pass: None }; members as usize + 1];
        let mut pool: Vec<Pending> = Vec::new();
        let mut booked = 0;
        for _ in 0..160 {
            match rng.below(10) {
                0..=4 => {
                    let buyer = 1 + rng.below(members);
                    let seller = 1 + (buyer + rng.below(members - 1)) % members;
                    let offline = rng.below(2) == 0;
                    let mut w = wallets[buyer as usize];
                    let p = compose(&mut c, &mut w, &mut rng, buyer, seller, offline);
                    wallets[buyer as usize] = w;
                    pool.push(p);
                }
                5..=8 if !pool.is_empty() => {
                    let p = pool.swap_remove(rng.below(pool.len() as u64) as usize);
                    let Tx::Sale { seller, buyer, amount, .. } = &p.tx else { unreachable!("a sale") };
                    // A sale that only nets is a repayment, which draws no
                    // cover and records nothing.
                    let repays = edet_state::repays(&c.st, seller, buyer, *amount).is_some();
                    let inside = p
                        .terms
                        .filter(|o| !repays && c.st.epoch <= o.pass_epoch + window(&c) && c.st.epoch <= p.not_after);
                    if let Some(o) = inside {
                        let count = &c.st.members[&p.buyer].count;
                        let floor = Figures::of(&c.st, count).floor;
                        let Stretch { lo, hi } = o.stretch;
                        assert!(lo >= floor, "seed {seed}: a promise inside its window starts at {lo}, below {floor}");
                        assert_eq!(count.free(lo, hi), hi - lo, "seed {seed}: ({lo}, {hi}] claimed already");
                        checked += 1;
                    }
                    match c.apply_raw(p.tx.clone(), p.id, p.not_after, &p.signers) {
                        Ok(()) => {
                            booked += 1;
                            if let Some(o) = inside {
                                let Stretch { lo, hi } = o.stretch;
                                let count = &c.st.members[&p.buyer].count;
                                assert_eq!(count.free(lo, hi), 0, "seed {seed}: ({lo}, {hi}] booked and not recorded");
                            }
                        }
                        Err(Error(code)) => {
                            assert!(!code.starts_with("ET-CNT"), "seed {seed}: an honest purchase refused {code}")
                        }
                    }
                }
                _ => {
                    let to = c.st.epoch + 1 + rng.below(3);
                    c.goto(to);
                }
            }
        }
        for m in 1..=members {
            assert_eq!(c.status(m), MemberStatus::Active, "seed {seed}: member {m} suspended");
        }
        assert!(booked > 20, "seed {seed}: the run booked {booked} purchases, too few to mean anything");
    }
    assert!(checked > 100, "the runs checked {checked} promises inside their windows, too few to mean anything");
}

/// **An honest offline seller is covered at least what its stretch claims,
/// less only what others drew** (step 2c's claim C): a buyer takes one pass
/// and signs offline purchases under it, honest stretches inside its
/// ceiling, which reach the ledger in any order inside their cover window
/// while neighbours draw the one pool and days pass. At each booking, with
/// `C0` the buyer's capacity at the pass, `own` the cover its purchases drew
/// since, and `C` its capacity just before, the purchase is covered at least
/// `min(r, len) − D`, where `D = C0 − own − C` is what the buyer's capacity
/// lost to anybody but itself. The buyer buys nothing online here: what it
/// would draw online is drawn first come, and its sellers bear it.
///
/// Mutation that bites: read every offline purchase as past its cover window
/// (`count::within_cover_window` answering false); its sellers hold IOUs
/// that nothing others drew explains. Holding nothing back below a stretch
/// does not bite here: the bound counts the buyer's own draws as its own,
/// so which of its sellers is covered first is what the tests above pin.
#[test]
fn an_honest_offline_seller_is_covered_its_stretch_less_what_others_drew() {
    for seed in 1..=32u64 {
        let mut rng = Rng(0x2545_F491_4F6C_DD1D ^ seed);
        let members = 5u64;
        let mut c = neighbourhood(300.0, members);
        let buyer = 1;
        let p = pass(&c, buyer);
        let c0 = p.ceiling - p.floor;
        let mut w = Wallet { next: p.floor, pass: Some(p) };
        let mut pool: Vec<Pending> = Vec::new();
        while w.next < p.ceiling && pool.len() < 6 {
            let seller = 2 + rng.below(members - 1);
            let mut x = compose(&mut c, &mut w, &mut rng, buyer, seller, true);
            // The widest window an offline purchase carries: nothing here
            // waits past it.
            x.not_after = p.epoch + OFFLINE_WINDOW_EPOCHS;
            pool.push(x);
            w.pass = Some(p);
        }
        let mut own = 0u64;
        while !pool.is_empty() {
            match rng.below(4) {
                0 => {
                    let neighbour = 2 + rng.below(members - 1);
                    let seller = 2 + (neighbour - 2 + 1 + rng.below(members - 2)) % (members - 1);
                    let _ = c.apply(sale(seller, neighbour, (5 + rng.below(40)) as f64), &signed(seller, neighbour));
                }
                1 if c.st.epoch < p.epoch + window(&c) => {
                    let to = c.st.epoch + 1;
                    c.goto(to);
                }
                _ => {
                    let x = pool.swap_remove(rng.below(pool.len() as u64) as usize);
                    let len = x.terms.map_or(0, |o| o.stretch.len());
                    let before = c.st.capacity_of_minor(buyer);
                    let row = c.st.next_contract;
                    c.apply_raw(x.tx, x.id, x.not_after, &x.signers)
                        .unwrap_or_else(|e| panic!("seed {seed}: an honest offline purchase refused {e:?}"));
                    let r = &c.st.contracts[&row];
                    let lost = c0.saturating_sub(own).saturating_sub(before);
                    let claimed = r.outstanding.min(len);
                    assert!(
                        r.covered_part() + lost >= claimed,
                        "seed {seed}: covered {} of a stretch of {len} with {lost} drawn by others",
                        r.covered_part(),
                    );
                    own += r.covered_part();
                }
            }
        }
        assert_eq!(c.status(buyer), MemberStatus::Active);
    }
}

/// **The count's arithmetic is a bitmap's**: over random recorded stretches,
/// `free`, `overlaps` and `held` answer what a set of points answers, the
/// part of a stretch no recorded one claims, whether any point is claimed
/// twice, and the unclaimed part between a floor and a point.
///
/// Mutation that bites: `Count::overlaps` reading only the recorded stretch
/// that starts at or below `lo`; a stretch that contains a recorded one
/// overlaps nothing.
#[test]
fn the_counts_arithmetic_is_a_bitmaps() {
    let mut rng = Rng(0x1234_5678_9ABC_DEF1);
    for _ in 0..2_000 {
        let mut count = Count::default();
        let mut points = [false; 64];
        let mut at = rng.below(4);
        while at < 60 {
            let len = 1 + rng.below(5);
            let hi = (at + len).min(64);
            if rng.below(2) == 0 {
                count.stretches.insert(at, Recorded { hi, pass_epoch: 0 });
                for p in at..hi {
                    points[p as usize] = true;
                }
            }
            at = hi + rng.below(4);
        }
        let lo = rng.below(64);
        let hi = lo + rng.below(64 - lo + 1);
        let claimed = (lo..hi).filter(|&p| points[p as usize]).count() as u64;
        assert_eq!(count.free(lo, hi), (hi - lo) - claimed, "free ({lo}, {hi}]");
        assert_eq!(count.overlaps(lo, hi), claimed > 0, "overlaps ({lo}, {hi}]");
        let held = (0..lo).filter(|&p| !points[p as usize]).count() as u64;
        assert_eq!(count.held(0, lo), held, "held below {lo}");
    }
}

/// **A pass's ceiling loses less than an eighth of what a stretch from the
/// top may draw, and sets aside what the member's own promises hold**:
/// `round_down` keeps four significant bits, is on its own grid and never
/// above what it rounds; the figures read the settled floor, the highest
/// point recorded and the gap between them no recorded stretch claims, and
/// the floor rises under a stretch once its cover window has passed.
///
/// Mutations that bite: keep three significant bits in `round_down` (a loss
/// of a quarter); read `held` from the recorded floor rather than the one the
/// count settles to now in `Figures::of` (the old gap is still held).
#[test]
fn a_ceiling_sets_aside_what_is_held_and_loses_less_than_an_eighth() {
    let mut rng = Rng(0x0BAD_5EED_0000_0001);
    for _ in 0..4_000 {
        let x = rng.next() >> rng.below(64);
        let r = round_down(x);
        assert!(r <= x && u128::from(x - r) * 8 <= u128::from(x), "{x} rounds to {r}");
        assert!(r.count_ones() <= 4, "{x}: four significant bits at most, {r:b}");
        assert_eq!(round_down(r), r, "{x}: a rounded figure is on its own grid");
        assert!(round_down(x.saturating_add(1)) >= r, "{x}: rounding is monotone");
    }
    for x in 0..16u64 {
        assert_eq!(round_down(x), x, "below sixteen nothing is lost");
    }

    let count = Count {
        settled: 1_000,
        stretches: [(2_000, Recorded { hi: 3_000, pass_epoch: 4 }), (5_000, Recorded { hi: 6_000, pass_epoch: 9 })]
            .into(),
    };
    let mut st = State { epoch: 9, ..Default::default() };
    let figures = Figures::of(&st, &count);
    assert_eq!(figures, Figures { floor: 1_000, top: 6_000, held: 3_000 });
    assert_eq!(figures.ceiling(1_500), 6_000, "the held part takes the whole cut");
    assert_eq!(figures.ceiling(12_000), 6_000 + round_down(9_000));
    assert_eq!(figures.ceiling(u64::MAX), MAX_COUNT, "never past the count's end");
    st.epoch = 4 + st.params.cover_window_epochs() + 1;
    assert_eq!(
        Figures::of(&st, &count),
        Figures { floor: 3_000, top: 6_000, held: 2_000 },
        "the floor rises to the first stretch's end; the gap above it is still held"
    );
}

// -------------------------------- what the buyer does after its pass is read --

/// **An offline purchase's fate does not turn on what its buyer does after
/// the pass.** Buyer 2 holds a balance of 100.00, earned selling to member
/// 1, when it is read a pass, and signs 80.00 with seller 3 with no node
/// answering, the balance to pay it. The same signed purchase is sent into
/// two futures: in one the buyer keeps its balance, in the other it spends it
/// online before the seller reaches a node. Signed with no term, the purchase
/// is refused in both (`ET-CNT-004`), and the seller can tell when it is
/// signed; signed with a term, it is booked in both, and in the second the
/// seller holds an IOU of 80.00.
///
/// Mutation that bites: drop the term clause from the offline terms in
/// `count::screen`; the term-less purchase is booked in the first future and
/// refused in the second.
#[test]
fn an_offline_purchases_fate_does_not_turn_on_what_its_buyer_spends_after_the_pass() {
    let mut c = Chain::founded(2, 2);
    let (buyer, seller) = (2u64, 3u64);
    c.back(0, seller, 50.0);
    c.back(0, buyer, 100.0);
    c.back(0, 1, 200.0);
    c.lend(buyer, 1, 100.0);
    assert_eq!(c.st.members[&buyer].pos, minor(100.0), "fixture: the buyer holds 100.00, earned selling");
    let p = pass(&c, buyer);
    let signed_with = |term: u64| Tx::Sale {
        seller: Party::Member(seller),
        buyer: Party::Member(buyer),
        amount: 80.0,
        maturity_epochs: term,
        arb: None,
        offline: Some(OfflineTerms { pass_epoch: p.epoch, stretch: Stretch { lo: p.floor, hi: p.floor } }),
    };
    let futures = |c: &Chain| {
        let kept = c.clone_for_control();
        let mut spent = c.clone_for_control();
        spent.ok(sale(0, buyer, 100.0), &signed(0, buyer));
        assert_eq!(spent.st.members[&buyer].pos, 0, "fixture: the balance is spent");
        [kept, spent]
    };
    let at = p.epoch + 10;
    let send = |c: &mut Chain, tx: Tx| {
        let id = c.tx_id();
        c.goto(at);
        let row = c.st.next_contract;
        (c.apply_raw(tx, id, at, &signed(seller, buyer)), row)
    };

    let [mut kept, mut spent] = futures(&c);
    let (a, _) = send(&mut kept, signed_with(0));
    let (b, _) = send(&mut spent, signed_with(0));
    assert_eq!(a, b, "a term-less offline purchase fares alike whatever the buyer spends");
    assert_eq!(a, Err(Error(ET_CNT_OFFLINE)), "refused, as its seller can tell when it is signed");

    let [mut kept, mut spent] = futures(&c);
    let (a, _) = send(&mut kept, signed_with(MATURITY));
    let (b, row) = send(&mut spent, signed_with(MATURITY));
    assert_eq!((a, b), (Ok(()), Ok(())), "with a term it is booked in both");
    let r = &spent.st.contracts[&row];
    assert_eq!((r.debtor, r.creditor, r.uncovered), (buyer, seller, minor(80.0)), "the seller holds its IOU");
}
