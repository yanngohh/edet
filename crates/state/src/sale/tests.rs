//! Tests of the purchase: the levy and the hand back, a leg lent in slices, and the rings
//! an IOU payment goes round.

use std::collections::VecDeque;

use crate::state::State;
use crate::types::*;

use super::cover::{levy_order, slice_due, RELEASE_ROUNDS};
use super::*;

fn account(st: &mut State, i: u8) -> MemberId {
    st.new_account(vec![[i; 32]])
}

fn row(st: &mut State, debtor: MemberId, creditor: MemberId, amount: u64, owed: Owed) -> ContractId {
    let id = st.next_contract;
    st.next_contract += 1;
    st.contracts.insert(
        id,
        Contract {
            id,
            debtor,
            creditor,
            outstanding: amount,
            original: amount,
            maturity_epoch: st.epoch + 30,
            status: ContractStatus::Active,
            created_epoch: st.epoch,
            accepted_epoch: st.epoch,
            owed,
            covered: false,
            uncovered: amount,
            held: Default::default(),
            pooled: 0,
            sources: Vec::new(),
            arb: None,
            arb_attestations: Default::default(),
            arb_awarded: false,
            arb_award: 0,
            guarantor: None,
            lent: 0,
            send: None,
        },
    );
    st.members.get_mut(&debtor).expect("debtor").debt_out += amount;
    id
}

fn counted() -> Searches {
    SEARCHES.with(|c| *c.borrow())
}

/// **The levy's order, tier by tier** (`levy_order`): the seed members'
/// balances first, pro rata among them; then the parts past their stamp,
/// pro rata across holders; then everyone by what each still holds. S, a
/// seed member, holds 100; X 300 past its stamp; Y 200 and Z 100 young.
/// Fifty is S's alone; 250 is S's whole 100 and 150 of X's old part; 600
/// is S's and X's whole balances and 200 from Y and Z by what each holds,
/// largest remainder.
///
/// Mutations that bite: drop the seed members' tier (S lends a slice by
/// amount like anybody); drop the tier of parts past their stamp (X lends
/// by amount at 250).
#[test]
fn the_levy_takes_the_seed_members_then_the_parked_parts_then_everyone() {
    let mut st = State::default();
    let s = st.add_seed_member(vec![[9; 32]], 1_000.0).expect("seed member");
    let (x, y, z) = (account(&mut st, 1), account(&mut st, 2), account(&mut st, 3));
    st.epoch = 100;
    for (m, stamp, amount) in [(s, 300, 10_000u64), (x, 50, 30_000), (y, 200, 20_000), (z, 200, 10_000)] {
        let mm = st.members.get_mut(&m).expect("member");
        mm.pos = amount;
        mm.pos_parts = vec![(stamp, amount)];
    }
    let holders: Vec<(MemberId, u64)> = [s, x, y, z].iter().map(|&m| (m, st.members[&m].pos)).collect();
    assert_eq!(levy_order(&st, &holders, 5_000), vec![5_000, 0, 0, 0], "the seed member's balance first");
    assert_eq!(levy_order(&st, &holders, 25_000), vec![10_000, 15_000, 0, 0], "then the parked part");
    assert_eq!(
        levy_order(&st, &holders, 60_000),
        vec![10_000, 30_000, 13_333, 6_667],
        "then everyone by what each still holds"
    );
}

/// **The levy checks every take before its first write.** Two holders
/// whose balances sum past a `u64`, a book no conservation admits: the
/// saturated total makes the proportional takes sum to more than the leg.
/// Refused with nothing moved — the reserve, every balance and every tally
/// as they were — so the audit names the book. Taken as it went, the
/// reserve was drawn and the holders spent past the leg before anything
/// said so, and conservation was broken by the levy itself.
///
/// Mutation that bites: drop the check in `levy_legs`; it answers `Ok`
/// with twice the leg spent.
#[test]
fn the_levy_checks_every_take_before_its_first_write() {
    let mut st = State::default();
    st.params.lapse = true;
    let (u, h1, h2) = (account(&mut st, 1), account(&mut st, 2), account(&mut st, 3));
    let leg = row(&mut st, u, u, 1_000, Owed::Community);
    st.contracts.get_mut(&leg).expect("leg").status = ContractStatus::Expired;
    // A leg is lent only where its seed member keeps it paired.
    let piece = row(&mut st, h1, u, 1_000, Owed::Creditor);
    st.members.get_mut(&u).expect("seed member").legs.push((leg, piece));
    // Past the leg's term of slices, so the sweep lends what is left of
    // it whole.
    st.epoch = st.contracts[&leg].maturity_epoch + st.params.min_maturity_epochs + 1;
    for h in [h1, h2] {
        let m = st.members.get_mut(&h).expect("holder");
        m.pos = u64::MAX;
        m.pos_parts = vec![(0, u64::MAX)];
    }
    let before: Vec<(u64, u64)> = [h1, h2].iter().map(|h| (st.members[h].pos, st.members[h].levied)).collect();
    let from = st.epoch - 1;
    assert!(levy_legs(&mut st, from).is_err(), "refused");
    let after: Vec<(u64, u64)> = [h1, h2].iter().map(|h| (st.members[h].pos, st.members[h].levied)).collect();
    assert_eq!((after, st.recovered, st.contracts[&leg].owed), (before, 0, Owed::Community), "nothing moved");
}

/// **The hand-back checks every share before its first write**, as the
/// levy does: tallies summing past a `u64` saturate the total, and the
/// shares of what the reserve holds sum to more than it. Refused, the
/// reserve and every tally as they were.
///
/// Mutation that bites: drop the check in `hand_back`; the walk pays out
/// twice what the reserve held, and the second share underflows it.
#[test]
fn the_hand_back_checks_every_share_before_its_first_write() {
    let mut st = State::default();
    let (h1, h2) = (account(&mut st, 1), account(&mut st, 2));
    for h in [h1, h2] {
        st.members.get_mut(&h).expect("holder").levied = u64::MAX;
    }
    st.recovered = u64::MAX / 2;
    assert!(hand_back(&mut st).is_err(), "refused");
    assert_eq!(st.recovered, u64::MAX / 2, "the reserve as it was");
    assert!([h1, h2]
        .iter()
        .all(|h| st.members[h].levied == u64::MAX && st.members[h].pos == 0));
}

/// **Who carries a covered debt falling due** (`carry`): the largest holding
/// past its stamp, the lowest id among equals, and never a row that has left,
/// a corridor row or young negative debt; and no row a corridor row owes. F's
/// 650 parked carries the first row (400) over A's and B's 500 each, though
/// both come first by id; the corridor's 900 and the exited row's 800 carry
/// nothing, nor E's 1,000 stamped ahead. The second row (300) finds A and B
/// level at 500 and F at 250, and A, the lower id, carries it. The corridor
/// row's own debt is not carried.
///
/// Mutations that bite: order the holders by id alone (A carries the first);
/// order equals by the highest id (B carries the second); drop the corridor
/// holder's filter (the corridor carries the first); drop the exited row's
/// (the exited row does); carry what a corridor row owes.
#[test]
fn the_carry_takes_the_largest_parked_holding_and_no_corridor_row() {
    let mut st = State::default();
    st.params.lapse = true;
    let ids: Vec<MemberId> = (1..=7).map(|i| account(&mut st, i)).collect();
    let (d, cor, ex, a, b, e, f) = (ids[0], ids[1], ids[2], ids[3], ids[4], ids[5], ids[6]);
    st.epoch = 100;
    for (m, stamp, amount) in
        [(cor, 50, 90_000u64), (ex, 50, 80_000), (a, 60, 50_000), (b, 70, 50_000), (e, 200, 100_000), (f, 90, 65_000)]
    {
        let mm = st.members.get_mut(&m).expect("member");
        mm.pos = amount;
        mm.pos_parts = vec![(stamp, amount)];
    }
    st.members.get_mut(&cor).expect("corridor").corridor = Some("partner".into());
    st.members.get_mut(&ex).expect("exited").status = MemberStatus::Exited;
    let covered = |st: &mut State, debtor: MemberId, amount: u64, due: u64| -> ContractId {
        let id = row(st, debtor, e, amount, Owed::Purchase);
        let c = st.contracts.get_mut(&id).expect("row");
        (c.covered, c.uncovered, c.maturity_epoch) = (true, 0, due);
        // Drawn on the pool from one seed arc, as a member's covered debt is.
        c.hold(Taken::Pooled(amount, vec![(9, amount)]));
        id
    };
    let first = covered(&mut st, d, 40_000, 80);
    let second = covered(&mut st, d, 30_000, 90);
    let owed_by_corridor = covered(&mut st, cor, 10_000, 95);
    carry(&mut st).expect("carried");
    assert_eq!(st.contracts[&first].creditor, f, "the largest parked holding");
    assert_eq!(st.contracts[&second].creditor, a, "the lower id among equals");
    assert_eq!(st.members[&f].pos, 25_000);
    assert_eq!(st.members[&a].pos, 20_000);
    for m in [cor, ex, b, e] {
        assert!(st.members[&m].pos >= 50_000, "member {m} carries nothing");
    }
    let c = &st.contracts[&owed_by_corridor];
    assert_eq!((c.owed, c.creditor), (Owed::Purchase, e), "a corridor row's debt is not carried");
}

/// **How far each holder reaches** (`takes`): the largest first, each as much
/// of what is left as it holds parked, and no piece and no rest at or below
/// dust. With dust at 10: 500, 300 and 205 carry a debt of 1,000 as 500, 300
/// and the last 200; 500 and 495 carry 500 and 489, leaving a rest of 11 where
/// 495 would have left 5; and 500 and 8 carry 500 alone, the rest of 100 left
/// owed to the community, since a piece of 8 is dust. The debtor carries
/// nothing of its own debt.
///
/// Mutations that bite: let a take leave a rest at or below dust (495 carries
/// 495); let a take at or below dust be a piece (8 is carried).
#[test]
fn a_debt_is_carried_by_the_largest_holdings_with_no_piece_and_no_rest_at_dust() {
    use std::cmp::Reverse;
    let set = |hs: &[(u64, MemberId)]| hs.iter().map(|&(p, id)| (Reverse(p), id)).collect();
    assert_eq!(
        takes(&set(&[(500, 1), (300, 2), (205, 3)]), 9, 1_000, 10),
        (vec![(1, 500, 500), (2, 300, 300), (3, 200, 205)], 0)
    );
    assert_eq!(takes(&set(&[(500, 1), (495, 2)]), 9, 1_000, 10), (vec![(1, 500, 500), (2, 489, 495)], 11));
    assert_eq!(takes(&set(&[(500, 1), (8, 2)]), 9, 600, 10), (vec![(1, 500, 500)], 100));
    assert_eq!(takes(&set(&[(500, 9), (300, 2)]), 9, 600, 10), (vec![(2, 300, 300)], 300), "never the debtor");
}

/// **A hold divides among the pieces exactly, by route** (`split_hold`). A
/// pooled draw of 300 on seed arcs 0 and 1 divides into 150, 120 and a rest of
/// 30 as the next stretch of its sources each, summing to them; a fixed hold
/// from two seed members, one route each and a circulation beside them,
/// divides into two flows, the circulation with the first, the routes cut
/// where the first ends, and the two sum to the hold arc for arc. A hold that
/// does not cover the amounts is not divided.
///
/// Mutations that bite: hand a fixed part the whole of each route it reaches
/// instead of its stretch (the parts sum past the hold, refused); hand a
/// pooled part the whole of each source it reaches.
#[test]
fn a_hold_divides_among_the_pieces_exactly_by_route() {
    let mut st = State::default();
    let (d, s) = (account(&mut st, 1), account(&mut st, 2));
    let id = row(&mut st, d, s, 30_000, Owed::Purchase);
    let mut c = st.contracts[&id].clone();
    (c.covered, c.uncovered) = (true, 0);
    c.hold(Taken::Pooled(30_000, vec![(0, 10_000), (1, 20_000)]));
    let (parts, rest) = split_hold(&c, &[15_000, 12_000], 3_000).expect("divides");
    assert_eq!(
        parts,
        vec![Taken::Pooled(15_000, vec![(0, 10_000), (1, 5_000)]), Taken::Pooled(12_000, vec![(1, 12_000)])]
    );
    assert_eq!(rest, Taken::Pooled(3_000, vec![(1, 3_000)]));
    assert!(split_hold(&c, &[15_000], 1_000).is_none(), "amounts short of the hold");

    let debtor = d as usize;
    let held = edet_kernel::flow::Held {
        edges: vec![((5, 6), 4_000), ((5, debtor), 10_000), ((6, 5), 4_000), ((6, debtor), 20_000)],
        seed: vec![(5, 10_000), (6, 20_000)],
    };
    c.hold(Taken::Fixed(held.clone()));
    let (parts, rest) = split_hold(&c, &[12_000], 18_000).expect("divides");
    let (Taken::Fixed(a), Taken::Fixed(b)) = (&parts[0], &rest) else { panic!("fixed parts: {parts:?} {rest:?}") };
    assert_eq!((a.amount(), b.amount()), (12_000, 18_000));
    assert_eq!(a.seed, vec![(5, 10_000), (6, 2_000)], "the first stretch of the routes, in seed member order");
    for h in [a, b] {
        assert!(edet_kernel::flow::decompose(h, debtor).is_ok(), "each part is a flow: {h:?}");
    }
    let sum = |k: (usize, usize)| -> u64 {
        [a, b]
            .iter()
            .flat_map(|h| h.edges.iter())
            .filter(|&&(x, _)| x == k)
            .map(|&(_, w)| w)
            .sum()
    };
    for &(k, w) in &held.edges {
        assert_eq!(sum(k), w, "arc {k:?}");
    }
}

fn reset() {
    SEARCHES.with(|c| *c.borrow_mut() = Searches::default());
}

/// **A leg is lent in a term of slices, whole at its last boundary.** Each
/// boundary lends a ceiling of what is not lent yet over the boundaries
/// left: 100 minor units over thirty boundaries lend 4 ten times and 3
/// twenty times; a leg smaller than the term lends one unit a boundary
/// until it is lent; a sweep crossing five boundaries lends five shares;
/// one at or past the term's end lends what is left.
///
/// Mutation that bites: answer `unlent` from `slice_due` whatever the
/// boundary; the first boundary lends all 100.
#[test]
fn a_leg_is_lent_in_a_term_of_slices_and_whole_at_its_last_boundary() {
    let (m, t) = (100u64, 30u64);
    let run = |whole: u64| -> Vec<u64> {
        let mut left = whole;
        (1..=t)
            .map(|k| {
                let s = slice_due(m, t, m + k - 1, m + k, left);
                left -= s;
                s
            })
            .collect()
    };
    let slices = run(100);
    assert_eq!(slices.iter().sum::<u64>(), 100, "whole by the last boundary");
    assert_eq!((slices[..10].to_vec(), slices[10..].to_vec()), (vec![4; 10], vec![3; 20]));
    let small = run(10);
    assert_eq!((small[..10].to_vec(), small[10..].iter().sum::<u64>()), (vec![1; 10], 0), "a unit a boundary");
    assert_eq!(slice_due(m, t, m, m + 5, 300), 50, "five boundaries at once, five shares");
    assert_eq!(slice_due(m, t, m + 29, m + 40, 77), 77, "the term's end lends what is left");
    assert_eq!(slice_due(m, t, m + 35, m + 36, 5), 5, "and so does any sweep past it");
}

/// **A payment into a ring of IOUs goes round it in one step.** One unit
/// paid to `a`, who owes `b`, who owes `c`, who owes `a`, a million each:
/// lap by lap that is three receipts a unit, three million here, with no
/// bound but the amounts. The laps the ring can take are taken at once, the
/// next lap closes it, and the unit that went round ends as `a`'s.
///
/// Mutation that bites: never take the laps in `receive` (drop the trail
/// test); the count reaches three million.
#[test]
fn a_payment_into_a_ring_of_ious_goes_round_it_in_one_step() {
    let mut st = State::default();
    let (a, b, c) = (account(&mut st, 1), account(&mut st, 2), account(&mut st, 3));
    let ring = 1_000_000u64;
    let rows = [
        row(&mut st, a, b, ring, Owed::Creditor),
        row(&mut st, b, c, ring, Owed::Creditor),
        row(&mut st, c, a, ring, Owed::Creditor),
    ];
    reset();
    pay_unstaked(&mut st, a, vec![(u64::MAX, 1)]).expect("a payment");
    assert!(counted().receipts <= 10, "a ring is gone round in one step: {:?}", counted());
    for id in rows {
        assert_eq!(st.contracts[&id].outstanding, 0, "the ring is netted");
    }
    for m in [a, b, c] {
        assert_eq!(st.members[&m].debt_out, 0, "member {m} owes nothing");
    }
    assert_eq!(st.members[&a].pos, 1, "and the unit that went round is a's");
}

/// A piece D owes S, the leg S owes beside it, and S's IOU to D, each of
/// `ring`: the ring a seed member closes by buying from its own key on an
/// IOU. S's IOU and its leg fall due together, the IOU first by id, so a
/// receipt walked earliest due first would pay the IOU and go round.
fn piece_ring(st: &mut State, ring: u64) -> (MemberId, MemberId, [ContractId; 3]) {
    let (s, d) = (account(st, 1), account(st, 2));
    let piece = row(st, d, s, ring, Owed::Creditor);
    let iou = row(st, s, d, ring, Owed::Creditor);
    let leg = row(st, s, s, ring, Owed::Community);
    st.members.get_mut(&s).expect("seed member").legs.push((leg, piece));
    (s, d, [piece, iou, leg])
}

/// **A payment into a ring through a piece pays its leg and goes no
/// further.** A hundred units paid to D, who owes S the piece, while S owes
/// D an IOU a million strong and a leg beside the piece: the piece's
/// payment reaches S and pays the leg first, which absorbs it, so the
/// piece and the leg are each a hundred lower, the IOU untouched, and the
/// walk ends in a handful of receipts. Walked earliest due first, the
/// payment went round the IOU and the piece lap after lap — ten thousand
/// of them, the amounts' trip count, since a piece whose leg stands may be
/// lapped only above it — and cured the piece below its leg.
///
/// Mutation that bites: forward a piece's payment with no leg to pay
/// first; the count reaches twenty thousand and the piece is cured.
#[test]
fn a_payment_into_a_ring_through_a_piece_pays_its_leg_and_goes_no_further() {
    let mut st = State::default();
    let ring = 1_000_000u64;
    let (_, d, [piece, iou, leg]) = piece_ring(&mut st, ring);
    reset();
    pay_unstaked(&mut st, d, vec![(u64::MAX, 100)]).expect("a payment");
    assert!(counted().receipts <= 10, "the walk ends at the leg: {:?}", counted());
    assert_eq!(st.contracts[&piece].outstanding, ring - 100, "the piece is paid by the receipt");
    assert_eq!(st.contracts[&leg].outstanding, ring - 100, "and its leg by as much");
    assert_eq!(st.contracts[&iou].outstanding, ring, "and the IOU not at all");
}

/// **A lap pays no row more than it may be paid in kind.** The same ring,
/// reached by a payment that has already gone round it once — its trail
/// names the piece and the IOU — so the walk would take the laps every row
/// of the ring can take at once. A lap is a netting in kind, and the piece
/// may be netted in kind only above its leg (`in_kind_part`), which here is
/// nothing: no lap is taken, and the payment pays the piece and then its
/// leg, as a receipt does.
///
/// Mutation that bites: size the laps on the creditor part alone; the
/// piece and the IOU are lapped down to a hundred units apiece and the
/// piece is cured, its leg still owing all but a hundred.
#[test]
fn a_lap_pays_no_row_more_than_it_may_be_paid_in_kind() {
    let mut st = State::default();
    let ring = 1_000_000u64;
    let (_, d, [piece, iou, leg]) = piece_ring(&mut st, ring);
    let trail = Trail { rows: vec![piece, iou], at: [(piece, 0), (iou, 1)].into_iter().collect() };
    let (mut queue, mut earned) = (VecDeque::new(), Earned::new());
    receive(&mut st, d, vec![(u64::MAX, 100)], None, trail, None, &mut queue, &mut earned).expect("a receipt");
    drain(&mut st, queue, &mut earned).expect("the walk");
    assert_eq!(st.contracts[&piece].outstanding, ring - 100, "the piece takes no lap below its leg");
    assert_eq!(st.contracts[&iou].outstanding, ring, "so neither does the ring round it");
    assert_eq!(st.contracts[&leg].outstanding, ring - 100, "and what the piece was paid pays the leg");
}

/// **The release-first search is bounded whatever share the seller lists.**
/// A shop owing its whole capacity on the pool lists a millionth to a
/// beneficiary owing more than any share of it, so the share is never
/// capped; its customer's only cover runs through the shop's draw.
/// Round by round the release narrows by a millionth, two million rounds
/// to the fixed point, each a capacity query. Bounded, the search finds
/// the largest release the cover it buys still pays for — a unit under a
/// million, where a millionth of the shop's receipt first floors to one —
/// to within a 65,536th of the range it halves.
///
/// Mutation that bites: search by rounds alone (`RELEASE_ROUNDS` at ten
/// million); the count reaches two million.
#[test]
fn the_release_first_search_is_bounded_by_its_rounds_and_halvings() {
    let (mut st, Listed { shop, customer, want, .. }) = listed_shop();
    reset();
    let covered = covered_after_release(&mut st, Some(shop), customer, 0, &[], want);
    assert!(counted().covers <= 64, "the search is bounded: {:?}", counted());
    assert!(
        (999_999 - want / 65_536..=999_999).contains(&covered),
        "the largest release that pays for itself, to within the halvings: {covered}"
    );
}

/// Who `listed_shop` seats: the seed member, the shop, its customer, the
/// beneficiary it lists, and the shop's whole draw.
struct Listed {
    seed: MemberId,
    shop: MemberId,
    customer: MemberId,
    z: MemberId,
    want: u64,
}

/// The scene of `the_release_first_search_is_bounded_…`: a shop owing its
/// whole capacity on the pool lists a millionth to a beneficiary owing more
/// than any share of it, and its customer's only cover runs through the
/// shop's draw.
fn listed_shop() -> (State, Listed) {
    let mut st = State::default();
    // φ off: the scene measures the search, and its stakes are whole.
    st.params.stake_fraction = 1.0;
    let u = st.add_seed_member(vec![[9; 32]], 1.0e7).expect("seed member");
    let (shop_creditor, shop, customer, z) =
        (account(&mut st, 1), account(&mut st, 2), account(&mut st, 3), account(&mut st, 4));
    let x = 100_000.0;
    st.place_stake(u, shop_creditor, x);
    st.place_stake(shop_creditor, shop, x);
    st.place_stake(shop, customer, x);
    let want = State::to_minor(x);
    let taken = st.reserve_capacity_up_to_minor(shop, want).expect("the shop draws");
    assert_eq!(taken.amount(), want, "its whole capacity");
    let id = row(&mut st, shop, shop_creditor, want, Owed::Purchase);
    let c = st.contracts.get_mut(&id).expect("row");
    c.hold(taken);
    c.covered = true;
    c.uncovered = 0;
    st.members.get_mut(&shop).expect("shop").beneficiaries.insert(z, 1e-6);
    row(&mut st, z, shop_creditor, want, Owed::Creditor);
    (st, Listed { seed: u, shop, customer, z, want })
}

/// **A purchase made with a node answering**: no offline terms, and a window
/// that ends now. What every purchase here books.
#[allow(clippy::too_many_arguments)]
fn sale(
    st: &mut State,
    seller: Party,
    buyer: Party,
    amount: f64,
    maturity_epochs: u64,
    arb: Option<ArbTermsWire>,
    signers: &[Key],
    sponsor: Option<crate::apply::Sponsor>,
) -> crate::errors::Res<()> {
    let not_after = st.epoch;
    super::sale(st, seller, buyer, amount, maturity_epochs, arb, None, not_after, signers, sponsor)
}

/// A pair that has never traded: the seed member backs both, and the seller
/// owes the community what it bought from the seed member on cover, so the
/// buyer's payment has a debt to pay down and stakes its seller.
fn fresh_pair() -> (State, MemberId, MemberId, MemberId) {
    let mut st = State::default();
    let u = st.add_seed_member(vec![[9; 32]], 10_000.0).expect("seed member");
    let (seller, buyer) = (account(&mut st, 1), account(&mut st, 2));
    st.place_stake(u, seller, 5_000.0);
    st.place_stake(u, buyer, 5_000.0);
    sale(&mut st, Party::Member(u), Party::Member(seller), 400.0, 30, None, &[[9; 32], [1; 32]], None)
        .expect("the seller buys on cover and owes the community");
    assert!(st.members[&seller].debt_out > 0, "the seller owes what the buyer's payment will pay down");
    (st, u, seller, buyer)
}

/// **A stake query stops at the amount.** A buyer with room for far more
/// than the purchase pays a seller it has never traded with, and its
/// payment stakes the seller from it, capped by what the buyer may confer.
/// The edge is `min(amount, conferrable)` either way, so the query for
/// the cap needs only to find the amount: asked with no limit it is a full
/// maximum flow, and opens the pool's reverse arcs, since the buyer's own
/// cover is pooled flow. Asked up to the amount it stops where the forward
/// residual has found it, and a covered trade between a fresh pair opens
/// no reverse arc at all.
///
/// Mutation that bites: read the payer's conferrable with no limit in
/// `Conferrable::stake`; the payment asks one unbounded query.
#[test]
fn a_stake_query_stops_at_the_amount() {
    let (mut st, _, seller, buyer) = fresh_pair();
    assert!(!st.edges.contains_key(&(buyer as usize, seller as usize)), "a fresh pair");
    reset();
    sale(&mut st, Party::Member(seller), Party::Member(buyer), 200.0, 30, None, &[[1; 32], [2; 32]], None)
        .expect("a covered trade between a fresh pair");
    let staked = st.edges.get(&(buyer as usize, seller as usize)).copied();
    assert_eq!(staked, Some(State::to_minor(200.0)), "the payment staked its seller the whole amount");
    assert_eq!(counted().unbounded, 0, "and asked no capacity without a limit: {:?}", counted());
}

/// **A payer is read once, however many debtors it stakes.** Three
/// debtors paid down by one payer with room for all of it, in amounts that
/// rise with the debtor: the payer's conferrable is read once, up to the
/// largest, by the writer of a transition's stakes and by the one that
/// stakes what a listing relieved. Read up to each amount as it came,
/// every one past the last limit would ask again.
///
/// Mutation that bites: drop the `expect` calls from `write_stakes` or
/// `stake_relieved`; the payer is read three times.
#[test]
fn a_payer_is_read_once_however_many_debtors_it_stakes() {
    let mut st = State::default();
    // φ off: the probe counts readings, and its stakes are whole.
    st.params.stake_fraction = 1.0;
    let u = st.add_seed_member(vec![[9; 32]], 10_000.0).expect("seed member");
    let payer = account(&mut st, 1);
    st.place_stake(u, payer, 5_000.0);
    let debtors = [account(&mut st, 2), account(&mut st, 3), account(&mut st, 4)];
    let amounts = [100u64, 20_000, 300_000];
    reset();
    let earned: Earned = debtors.iter().zip(amounts).map(|(&d, a)| (payer, d, a)).collect();
    write_stakes(&mut st, earned).expect("the stakes");
    assert_eq!(counted().queries, 1, "a transition's stakes read the payer once: {:?}", counted());
    for (&d, a) in debtors.iter().zip(amounts) {
        assert_eq!(st.edges.get(&(payer as usize, d as usize)).copied(), Some(a), "{a} staked on {d}");
    }

    let mut st = State::default();
    // φ off: the probe counts readings, and its stakes are whole.
    st.params.stake_fraction = 1.0;
    let u = st.add_seed_member(vec![[9; 32]], 10_000.0).expect("seed member");
    let holder = account(&mut st, 1);
    st.place_stake(u, holder, 5_000.0);
    let debtors = [account(&mut st, 2), account(&mut st, 3), account(&mut st, 4)];
    st.members.get_mut(&holder).expect("holder").relieved = debtors.iter().copied().zip(amounts).collect();
    reset();
    stake_relieved(&mut st, &[[1; 32]]);
    assert_eq!(counted().queries, 1, "and so do the stakes a listing relieved: {:?}", counted());
    for (&d, a) in debtors.iter().zip(amounts) {
        assert_eq!(st.edges.get(&(holder as usize, d as usize)).copied(), Some(a), "{a} staked on {d}");
    }
}

/// **An invitation reads its inviter's conferrable up to the purchase.** A
/// member with room for far more sells to a key with no account and seats
/// it: the guarantee stakes the newcomer what the inviter may confer up to
/// the purchase, which is found at the amount and no further, so the
/// trade asks no capacity without a limit and the newcomer is staked and
/// covered the whole purchase.
///
/// Mutation that bites: read the inviter's conferrable whole in
/// `guarantee`; the invitation asks one unbounded query.
#[test]
fn an_invitation_reads_its_inviters_conferrable_up_to_the_purchase() {
    let mut st = State::default();
    let u = st.add_seed_member(vec![[9; 32]], 10_000.0).expect("seed member");
    let inviter = account(&mut st, 1);
    st.place_stake(u, inviter, 5_000.0);
    let sponsor = crate::apply::Sponsor { id: inviter, drawn_for: None };
    reset();
    sale(&mut st, Party::Member(inviter), Party::Key([7; 32]), 100.0, 30, None, &[[1; 32], [7; 32]], Some(sponsor))
        .expect("an invitation");
    let newcomer = st.member_signing(&[7; 32]).expect("the newcomer is seated");
    assert_eq!(
        st.edges.get(&(inviter as usize, newcomer as usize)).copied(),
        Some(State::to_minor(100.0)),
        "the inviter staked the newcomer the purchase"
    );
    assert_eq!(counted().unbounded, 0, "and asked no capacity without a limit: {:?}", counted());
}

/// **The release-first search builds the buyer's network once, however
/// many readings it takes.** The listed shop's customer reads its cover
/// through the rounds and the halvings, over one build; the same shop
/// listing nothing settles in one reading and one build, as does a buyer
/// with no seller to release; a seed member buying reads forward, once
/// built; a buyer who cannot draw builds nothing. Each answer is the one a
/// fresh build per reading gives (`flow`'s
/// `a_network_built_once_answers_every_release_as_a_fresh_build_does`).
///
/// Mutation that bites: build the network again for each reading in
/// `covered_after_release`; the builds then count the readings.
#[test]
fn the_release_first_search_builds_its_network_once_however_many_readings_it_takes() {
    let (mut st, Listed { seed, shop, customer, z, want }) = listed_shop();
    reset();
    covered_after_release(&mut st, Some(shop), customer, 0, &[], want);
    let c = counted();
    assert!(c.covers > RELEASE_ROUNDS as u64 + 8, "the search took its rounds and halvings: {c:?}");
    assert_eq!(c.builds, 1, "and built the network once: {c:?}");

    reset();
    covered_after_release(&mut st, None, customer, 0, &[], want);
    assert_eq!((counted().covers, counted().builds), (1, 1), "nobody to release: one reading, one build");

    reset();
    covered_after_release(&mut st, Some(shop), seed, 0, &[], 100);
    assert_eq!(counted().builds, 1, "a seed member's forward reading, built once: {:?}", counted());

    st.members.get_mut(&shop).expect("shop").beneficiaries.remove(&z);
    reset();
    let covered = covered_after_release(&mut st, Some(shop), customer, 0, &[], want);
    assert_eq!((counted().covers, counted().builds), (1, 1), "a seller listing nothing: one reading, one build");
    assert_eq!(covered, want, "its whole draw released is the customer's whole cover");

    reset();
    assert_eq!(covered_after_release(&mut st, Some(shop), 9_999, 0, &[], want), 0);
    assert_eq!(counted().builds, 0, "a buyer with no row builds nothing");
}
