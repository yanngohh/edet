//! **The balance medium**: what a purchase pays with, what retires a debt, and
//! who stakes whom when it does.
//!
//! A purchase pays in one order — the seller's IOUs to the buyer net first,
//! then the buyer's balance, newest negative debt first, then the buyer's debt
//! to the community grown as far as it covers, and the rest an IOU the seller
//! holds — and the seller's receipt pays the seller's own debts, earliest due
//! first, before any of it is a balance. Only a balance retires a debt, which
//! is not a rule but conservation (`invariants`: the positives equal what is
//! owed to the community): an IOU is not a balance and has nothing to retire
//! with.

mod common;

use std::collections::BTreeSet;

use common::*;
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

/// `buyer` buys `amount` from `seller` on the minimum term.
fn buy(c: &mut Chain, buyer: MemberId, seller: MemberId, amount: f64) -> ContractId {
    c.lend(seller, buyer, amount)
}

fn pos(c: &Chain, m: MemberId) -> u64 {
    c.st.members[&m].pos
}

fn debt(c: &Chain, m: MemberId) -> u64 {
    c.st.members[&m].debt_out
}

fn edge(c: &Chain, from: MemberId, to: MemberId) -> u64 {
    c.st.edges.get(&(from as usize, to as usize)).copied().unwrap_or(0)
}

/// **A ring of purchases clears with nobody in default.** A buys from B, B
/// from C, C from A, a hundred each, ten epochs apart: each receipt pays the
/// receiver's own debt, and the last purchase is paid from the balance the
/// first one created. In a book of bilateral claims the same ring was three
/// public defaults, each claim discharged only when its creditor bought from
/// its debtor, and a seed member carrying legs for fifty epochs.
#[test]
fn a_ring_of_purchases_clears_with_no_default() {
    let mut c = Chain::founded(1, 3);
    let (a, b, cc) = (1u64, 2u64, 3u64);
    for m in [a, b, cc] {
        c.back(0, m, 500.0);
    }
    buy(&mut c, b, a, 100.0);
    assert_eq!(pos(&c, a), State::to_minor(100.0), "the seller is paid at once, in negative debt");
    c.goto(c.st.epoch + 10);
    buy(&mut c, cc, b, 100.0);
    assert_eq!(debt(&c, b), 0, "B's receipt paid B's debt, to nobody in particular");
    c.goto(c.st.epoch + 10);
    buy(&mut c, a, cc, 100.0);
    for m in [a, b, cc] {
        assert_eq!((pos(&c, m), debt(&c, m)), (0, 0), "member {m} ends at zero");
    }
    c.goto(c.st.epoch + 100);
    assert!(c.st.contracts.values().all(|x| x.status != ContractStatus::Expired), "and nothing ever falls due unpaid");
    assert_eq!(debt(&c, 0), 0, "the seed member stepped in for nobody");
}

/// **An IOU retires nothing.** A key nobody backs buys from a member who owes
/// the community: it has no balance and no cover, so it pays by IOU alone, and
/// the seller's debt stands untouched — nobody is staked on it either.
///
/// Mutation that bites: credit the IOU part to the seller's receipt in
/// `sale::sale`; the audit's conservation clause fails every probe here.
#[test]
fn a_sybils_iou_retires_nothing() {
    let mut c = Chain::founded(1, 3);
    let (a, b, x) = (1u64, 2u64, 3u64);
    c.back(0, b, 500.0);
    let covered = buy(&mut c, b, a, 100.0);
    assert_eq!(c.st.contracts[&covered].community_part(), State::to_minor(100.0));
    let owed = debt(&c, b);
    let staked = edge(&c, a, b);

    let iou = buy(&mut c, x, b, 100.0);
    assert_eq!(
        (c.st.contracts[&iou].community_part(), c.st.contracts[&iou].creditor_part()),
        (0, State::to_minor(100.0)),
        "a key with no balance and no cover pays by IOU alone"
    );
    assert_eq!(debt(&c, b), owed, "and the seller still owes all of it");
    assert_eq!(pos(&c, b), 0, "an IOU is not negative debt");
    assert_eq!(edge(&c, a, b), staked, "nobody staked the seller on it");
    assert_eq!(edge(&c, x, b), 0);
}

/// **Release first.** A customer the shop once carried buys from the shop
/// when the shop owes its whole capacity: the shop's receipt retires the
/// shop's own draw BEFORE the customer's is reserved, and the draw it frees is
/// exactly the room the customer's cover runs through. Reserved first, the
/// customer's purchase found nothing and was an IOU in full.
///
/// Mutation that bites: `covered_after_release` starting its fixpoint from no
/// release (the reservation searched on the graph before the seller's).
#[test]
fn a_customer_backed_through_the_shop_pays_it_covered() {
    let mut c = Chain::founded(1, 3);
    let (r, d, cu) = (1u64, 2u64, 3u64);
    c.back(0, r, 500.0);
    c.back(r, d, 200.0);
    c.back(d, cu, 100.0);
    buy(&mut c, d, r, 200.0);
    assert!(c.cap(d) < 0.01, "the shop owes its whole capacity");
    assert!(c.cap(cu) < 0.01, "so the customer's cover, which runs through it, is taken");

    let row = buy(&mut c, cu, d, 100.0);
    let k = &c.st.contracts[&row];
    assert_eq!(k.uncovered, 0, "release first: the shop's retirement frees the customer's cover");
    assert_eq!(k.community_part(), State::to_minor(100.0));
    assert_eq!(debt(&c, d), State::to_minor(100.0), "and the shop owes half of what it did");
}

/// Member `b` defaults on what it owes after a third party `p`, holding a
/// balance and no standing, either pays `b`'s debt down (the attack) or
/// spends the same balance on goods (the control). Returns what the seed
/// member stepped in for, and the stake `p` wrote on `b`.
fn paid_down(attack: bool) -> (u64, u64) {
    let mut c = Chain::founded(1, 4);
    let (a, b, p, q) = (1u64, 2u64, 3u64, 4u64);
    c.back(0, a, 500.0);
    c.back(0, b, 100.0);
    c.back(0, q, 100.0);
    buy(&mut c, q, p, 100.0); // P is paid a balance of 100
    buy(&mut c, b, a, 100.0); // B owes the community for A's goods
    if attack {
        buy(&mut c, p, b, 100.0); // P buys nothing from B
        let more = c.cap(b);
        buy(&mut c, b, a, more); // and B draws what that freed
    } else {
        buy(&mut c, p, a, 100.0); // P spends its balance on goods
    }
    let stake = edge(&c, p, b);
    c.goto(c.st.epoch + 60);
    (debt(&c, 0), stake)
}

/// **The PAYER stakes, never the originator.** A third party's balance
/// retiring a debt stakes the debtor as far as the PAYER's own standing
/// reaches, so a payer with none confers none: the debtor borrows again only
/// what the retirement released, defaults once, and the seed member steps in
/// for exactly what it does when the debtor simply defaults. Staked on the
/// originator's standing, the third party's balance bought the originator's
/// stake and the seed member stepped in twice.
///
/// Mutation that bites: `sale::receive` staking each retired row's creditor
/// (its originator) in place of the payer.
#[test]
fn a_third_partys_payment_confers_the_payers_standing_not_the_originators() {
    let (control, _) = paid_down(false);
    let (attack, stake) = paid_down(true);
    assert!(control > 0, "the control defaults: {control}");
    assert_eq!(stake, 0, "a payer with no standing confers none");
    assert_eq!(attack, control, "one default either way");
}

/// **A payer with standing stakes the debtor it pays down**, by the amount
/// retired: the creditor who buys from its debtor is one payer among
/// all of them.
#[test]
fn a_payer_with_standing_stakes_the_debtor_it_pays_down() {
    let mut c = Chain::founded(1, 3);
    let (a, b, p) = (1u64, 2u64, 3u64);
    c.back(0, b, 200.0);
    c.back(0, p, 300.0);
    c.back(0, a, 300.0);
    buy(&mut c, a, p, 100.0); // P holds 100
    buy(&mut c, b, a, 100.0); // B owes 100
    let before = edge(&c, p, b);
    buy(&mut c, p, b, 100.0); // P's balance pays B's debt down
    assert_eq!(debt(&c, b), 0);
    assert_eq!(edge(&c, p, b) - before, State::to_minor(100.0), "the payer stakes the debtor by what it retired");
}

/// **An award is booked before it is paid.** The seller of a purchase the
/// panel refunds pays from its balance and owes the rest as an IOU to the
/// buyer; the buyer's receipt then pays what the buyer owes — here the IOU the
/// purchase left with this very seller. Paid first and booked after, the negative debt
/// came back to a seller that owed nothing yet, and it held a balance beside
/// the debt booked a moment later: the audit's "holds a balance beside a
/// debt", on every node.
///
/// Mutation that bites: in `apply::arb_award`, pay from the balance before
/// `open_obligation` books the remainder.
#[test]
fn an_award_is_booked_before_it_is_paid() {
    let mut c = Chain::founded(1, 4);
    let (s, b, other, arb) = (1u64, 2u64, 3u64, 4u64);
    c.back(0, other, 500.0);
    // S has standing to write with, and spends none of it on this: the buyer's
    // purchase is an IOU because the BUYER has no cover.
    c.back(0, s, 100.0);
    buy(&mut c, other, s, 60.0); // S holds 60
    let cid = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(s),
            buyer: Party::Member(b),
            amount: 100.0,
            maturity_epochs: 30,
            arb: Some(ArbTermsWire { arbiters: BTreeSet::from([arb]), quorum: 1, window_epochs: 40, award_cap: 100.0 }),
            offline: None,
        },
        &[key(s as usize), key(b as usize)],
    );
    assert_eq!(c.st.contracts[&cid].creditor_part(), State::to_minor(100.0), "B had no cover: all of it an IOU");
    c.ok(Tx::ArbAttest { contract: cid, arbiter: arb, amount: 100.0 }, &[key(arb as usize)]);
    c.goto(c.st.epoch + 41);
    assert_eq!(c.st.contracts[&cid].arb_award, State::to_minor(100.0));
    for m in [s, b] {
        let mm = &c.st.members[&m];
        assert!(mm.pos == 0 || mm.debt_out == 0, "member {m} holds {} beside a debt of {}", mm.pos, mm.debt_out);
    }
    assert_eq!(debt(&c, b), 0, "the refund cancelled what the buyer owed the seller");
    assert_eq!(pos(&c, s), State::to_minor(60.0), "and the seller keeps the negative debt the other sale paid it");
}

/// **Newest negative debt is spent first.** A buyer holding parts of two ages pays
/// from the one stamped last, so the part stamped first is the one it keeps,
/// on its own listing's line — the order under which washing negative debt
/// between two keys renews nothing.
///
/// Mutation that bites: `spend_oldest` in `sale::sale`.
#[test]
fn a_purchase_spends_the_newest_money_first() {
    let mut c = Chain::founded(1, 3);
    c.st.params.lapse = true;
    let (a, b, s) = (1u64, 2u64, 3u64);
    c.back(0, b, 500.0);
    c.back(0, a, 100.0);
    buy(&mut c, b, a, 50.0);
    let old = c.st.epoch;
    c.goto(old + 5);
    buy(&mut c, b, a, 50.0);
    let young = c.st.epoch;
    let fade = c.st.params.fade_epochs();
    let before = c.st.members[&a].pos_parts.clone();
    assert_eq!(before.iter().map(|p| p.0).collect::<Vec<_>>(), vec![old + fade, young + fade]);
    assert_eq!(before[1].1, 5_000, "the younger part is whole on its day");
    buy(&mut c, a, s, 30.0);
    assert_eq!(c.st.members[&a].pos_parts, vec![before[0], (young + fade, 2_000)], "paid from the younger part");
}

/// **A remainder too small to book is covered by nothing.** A buyer paying
/// from its balance all but one minor unit leaves a remainder at dust, which
/// books no row; covered, it paid the seller a unit of new negative debt and held a
/// reservation no row owned, and the audit halted the chain on the next
/// transition (`edet-swarm support`, seed 11).
///
/// Mutation that bites: search the cover for a remainder at dust in
/// `sale::sale` (drop `books &&` from the cover's guard).
#[test]
fn a_remainder_at_dust_is_neither_booked_nor_covered() {
    let mut c = Chain::founded(1, 3);
    let (a, b, s) = (1u64, 2u64, 3u64);
    c.back(0, b, 500.0);
    c.back(0, a, 500.0);
    buy(&mut c, b, a, 50.0); // A holds 50
    let rows = c.st.contracts.len();
    let owed = debt(&c, a);
    buy(&mut c, a, s, 50.01);
    assert_eq!(pos(&c, a), 0, "the balance paid all it could");
    assert_eq!(debt(&c, a), owed, "and the cent left over is owed to nobody");
    assert_eq!(c.st.contracts.len(), rows + 1, "one row, and it owes nothing:");
    let record = c.st.contracts.values().last().expect("the record");
    assert_eq!((record.owed, record.outstanding, record.original), (Owed::Paid, 0, State::to_minor(50.0)));
    assert_eq!(pos(&c, s), State::to_minor(50.0), "the seller forgoes the cent");
}

/// **A purchase paid from a balance leaves its record**: a closed row naming
/// buyer, seller and what the balance paid, owing nothing and holding nothing,
/// in the history both parties read — and no draw is held on the buyer for
/// it, since a seller's draw follows what a buyer OWES it.
///
/// Mutation that bites: `record_paid` only where a panel was agreed (`sale`),
/// or `Owed::Purchase` on the record, which the seat probes read as a
/// debtor to draw on.
#[test]
fn a_purchase_paid_from_a_balance_leaves_a_closed_record() {
    let mut c = Chain::founded(1, 3);
    let (a, b, s) = (1u64, 2u64, 3u64);
    c.back(0, b, 500.0);
    c.back(0, a, 100.0);
    buy(&mut c, b, a, 80.0); // A holds 80
    let id = c.st.next_contract;
    buy(&mut c, a, s, 30.0);
    let row = c.st.contracts.get(&id).expect("the purchase is on the record");
    assert_eq!((row.debtor, row.creditor), (a, s));
    assert_eq!(row.status, ContractStatus::Settled);
    assert_eq!((row.owed, row.outstanding, row.original), (Owed::Paid, 0, State::to_minor(30.0)));
    assert!(c.st.draw_candidates(s).is_empty(), "a buyer who paid owes the seller nothing to draw on");
}

/// **A free payment down writes no row of its own; a bonded purchase paid from
/// a balance writes its record.** S owes the community 100.00; A holds 100.00
/// and pays S's debt down fifty times, 1.00 each, every one above the
/// installment floor on the row it pays, so every one is free: none books a
/// row, and each is on the row it paid. Then A buys from B, who owes nothing,
/// paid from the same balance: that is a bonded purchase, and it leaves its
/// closed record. A record written by every free payment down was a durable
/// row priced by nothing, since the installment floor bounds it per row paid
/// and never per member: one bonded purchase of 1.00 bought a hundred.
///
/// Mutation that bites: `record_paid` for a free payment down too (drop
/// `!pays_a_debt` from the record's guard in `sale::sale`); fifty records.
#[test]
fn a_free_payment_down_writes_no_row_and_a_bonded_purchase_from_a_balance_writes_its_record() {
    let mut c = Chain::founded(1, 3);
    let (a, s, b) = (1u64, 2u64, 3u64);
    c.back(0, s, 500.0);
    c.back(0, b, 500.0);
    buy(&mut c, b, a, 100.0); // A holds 100
    buy(&mut c, s, b, 100.0); // S owes the community 100, and pays B's debt
    assert_eq!((pos(&c, a), debt(&c, s), debt(&c, b), pos(&c, b)), (10_000, 10_000, 0, 0));
    let rows = c.st.next_contract;
    let records = |c: &Chain| c.st.contracts.values().filter(|r| r.owed == Owed::Paid).count();
    let before = records(&c);
    for _ in 0..50 {
        let tx = Tx::Sale {
            seller: Party::Member(s),
            buyer: Party::Member(a),
            amount: 1.0,
            maturity_epochs: 0,
            arb: None,
            offline: None,
        };
        assert_eq!(edet_state::bond::bond_multiple(&c.st, &tx), 0.0, "a payment down is free");
        c.ok(tx, &[key(s as usize), key(a as usize)]);
    }
    assert_eq!(debt(&c, s), 5_000, "fifty payments paid S's debt down by 50.00");
    assert_eq!((c.st.next_contract, records(&c)), (rows, before), "and not one of them wrote a row");

    let tx = Tx::Sale {
        seller: Party::Member(b),
        buyer: Party::Member(a),
        amount: 10.0,
        maturity_epochs: 0,
        arb: None,
        offline: None,
    };
    assert_eq!(edet_state::bond::bond_multiple(&c.st, &tx), 1.0, "a purchase from a seller owing nothing is bonded");
    c.ok(tx, &[key(b as usize), key(a as usize)]);
    let row = c.st.contracts.get(&rows).expect("the bonded purchase is on the record");
    assert_eq!((row.owed, row.debtor, row.creditor, row.original), (Owed::Paid, a, b, 1_000));
    assert_eq!(records(&c), before + 1, "one record, for the one bonded purchase");
}

/// **An IOU repaid in kind stakes on its cumulative repayment**, whichever act
/// carries each part: half repaid alone and the rest netted inside a larger
/// purchase stake the whole, as paying it at once does. A debt to the
/// community has many payers and no holder, so there the peak is over what
/// one payer retired in one act.
///
/// Mutation that bites: push the netted amount (`take`) in `net_mutual`.
#[test]
fn an_iou_repaid_in_kind_stakes_its_cumulative_repayment() {
    let mut c = Chain::founded(1, 3);
    let (s, d, x) = (1u64, 2u64, 3u64);
    c.back(0, s, 2_000.0);
    c.back(0, x, 500.0);
    buy(&mut c, x, s, 400.0); // S holds a balance to pay with
    let iou = buy(&mut c, d, s, 1_000.0);
    assert_eq!(c.st.contracts[&iou].creditor_part(), State::to_minor(1_000.0), "D has no cover");
    c.repay(iou, 500.0);
    assert_eq!(edge(&c, s, d), State::to_minor(500.0));
    buy(&mut c, s, d, 800.0); // nets the other 500, pays 300 from S's balance
    assert_eq!(c.outstanding(iou), 0.0);
    assert_eq!(edge(&c, s, d), State::to_minor(1_000.0), "the whole IOU, repaid in two acts");
}

/// A purchase at `term`: past the cover horizon it is an IOU on the seller's
/// own signature, whatever the buyer's capacity.
fn sale_at(c: &mut Chain, buyer: MemberId, seller: MemberId, amount: f64, term: u64) {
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

/// **An IOU payment reaching its holder stakes nobody.** Its debtor signed
/// nothing in the transaction that carried it: S lists X and sells, X's share
/// pays X's IOU to H, and H's receipt pays H's own debt. Staking H from X's
/// standing would let a supporter spend its beneficiary's standing on the
/// beneficiary's creditor. S, whose share it was, still stakes X.
///
/// Mutation that bites: `drain` passing the IOU's debtor as the payer of its
/// holder's receipt; X stakes H.
#[test]
fn an_iou_payment_reaching_its_holder_stakes_nobody() {
    let mut c = Chain::founded(1, 5);
    let (s, x, h, buyer, farm) = (1u64, 2u64, 3u64, 4u64, 5u64);
    for m in [s, x, h, buyer] {
        c.back(0, m, 500.0);
    }
    let far = c.st.params.cover_horizon_epochs() + 1;
    sale_at(&mut c, x, h, 100.0, far); // X owes H an IOU
    buy(&mut c, h, farm, 100.0); // H owes the community
    c.ok(Tx::ListBeneficiaries { supporter: s, entries: vec![(x, 1.0)] }, &[key(s as usize)]);
    let before = (edge(&c, x, h), edge(&c, s, x));

    buy(&mut c, buyer, s, 50.0);
    assert_eq!(debt(&c, h), State::to_minor(50.0), "X's share paid its IOU, and H's receipt paid H's debt");
    assert_eq!(edge(&c, x, h), before.0, "X signed nothing: it stakes nobody");
    assert!(edge(&c, s, x) > before.1, "and S, whose share it was, stakes X");
}

/// **A payment into a ring of IOUs nets it, under the audit.** A owes B, B
/// owes C, C owes A, a million each past the cover horizon; D buys one unit
/// from A. The unit goes round, the ring's laps are taken at once, the next
/// lap closes it, and the unit ends as A's. Every invariant holds on the way,
/// and the ring's members stake nobody: none of them signed.
///
/// Mutation that bites: `drain` passing each IOU's debtor as the payer of its
/// holder's receipt; the ring's members stake one another. (The laps' bound is
/// `sale::tests`', which counts the receipts.)
#[test]
fn a_payment_into_a_ring_of_ious_nets_it_under_the_audit() {
    let mut c = Chain::founded_with(&[1.0e7], 4);
    let (a, b, cc, d) = (1u64, 2u64, 3u64, 4u64);
    for m in [a, b, cc, d] {
        c.back(0, m, 100.0);
    }
    let far = c.st.params.cover_horizon_epochs() + 1;
    let ring = 1_000_000.0;
    sale_at(&mut c, a, b, ring, far);
    sale_at(&mut c, b, cc, ring, far);
    sale_at(&mut c, cc, a, ring, far);
    let hops = [(a, b), (b, cc), (cc, a)];
    let before: Vec<u64> = hops.iter().map(|&(p, q)| edge(&c, p, q)).collect();

    buy(&mut c, d, a, 1.0);
    for m in [a, b, cc] {
        assert_eq!(debt(&c, m), 0, "member {m} owes nothing: the ring is netted");
    }
    assert_eq!(pos(&c, a), State::to_minor(1.0), "and the unit that went round is A's");
    for (i, &(p, q)) in hops.iter().enumerate() {
        assert_eq!(edge(&c, p, q), before[i], "{p} signed nothing: it stakes {q} nothing");
    }
}

/// **Leaving waits for a panel.** A panel both parties named may still award
/// to the buyer, or against the seller, until its window closes: an award
/// against a member gone would be an IOU on a row that can never sell, and
/// one to it a negative debt it can never spend. So `Exit` is refused while an
/// open panel names the member, and succeeds once the sweep has closed it.
///
/// Mutation that bites: drop the panel check from `apply::exit`; B leaves
/// inside the window.
#[test]
fn a_member_an_open_panel_names_cannot_leave_until_it_closes() {
    let mut c = Chain::founded(1, 4);
    let (s, b, x, arb) = (1u64, 2u64, 3u64, 4u64);
    c.back(0, s, 500.0);
    c.back(0, x, 500.0);
    buy(&mut c, x, b, 60.0); // B holds 60
    c.ok(
        Tx::Sale {
            seller: Party::Member(s),
            buyer: Party::Member(b),
            amount: 60.0,
            maturity_epochs: 30,
            arb: Some(ArbTermsWire { arbiters: BTreeSet::from([arb]), quorum: 1, window_epochs: 40, award_cap: 60.0 }),
            offline: None,
        },
        &[key(s as usize), key(b as usize)],
    );
    assert_eq!((pos(&c, b), debt(&c, b)), (0, 0), "B paid in full and owes nothing");
    c.ask_to_leave(b, &[key(b as usize)]);
    c.err(Tx::Exit { member: b }, &[key(b as usize)], ET_LIF_OPEN_PANEL);
    c.goto(c.st.epoch + 41);
    c.ok(Tx::Exit { member: b }, &[key(b as usize)]);
}

/// **What would reach an exited row is nobody's.** X sells D 300 on an IOU,
/// D's capacity covering none of it, and leaves while D still owes it. D then
/// sells 300 to B on B's cover: D's receipt pays the IOU, as any receipt pays
/// its receiver's debts, and what it pays goes to the reserve, never to X's
/// row, which can neither spend negative debt nor be levied. D owes nothing,
/// X holds nothing, and the negative debt and the reserve still equal what is
/// owed to the community.
///
/// Mutation that bites: forward the creditor part to an exited creditor as a
/// packet (drop the `exited` arm in `sale::receive`); `sale::credit` refuses
/// the row and B's purchase fails, and with the refusal dropped too the
/// audit finds X exited and holding 300.
#[test]
fn what_an_iou_pays_an_exited_creditor_goes_to_the_reserve() {
    let mut c = Chain::founded(1, 3);
    let (x, d, b) = (1u64, 2u64, 3u64);
    c.back(0, x, 100.0);
    c.back(0, b, 500.0);
    let iou = buy(&mut c, d, x, 300.0);
    assert_eq!(c.st.contracts[&iou].community_part(), 0, "an IOU, nothing covered");
    c.goto(c.st.epoch + 2);
    c.ask_to_leave(x, &[key(x as usize)]);
    c.ok(Tx::Exit { member: x }, &[key(x as usize)]);
    assert_eq!(c.status(x), MemberStatus::Exited, "X leaves while D owes it 300");

    buy(&mut c, b, d, 300.0);
    assert_eq!(c.st.contracts[&iou].outstanding, 0, "D's receipt paid the IOU");
    assert_eq!((pos(&c, d), debt(&c, d)), (0, 0), "and D owes nothing");
    assert_eq!(pos(&c, x), 0, "the exited row is credited nothing");
    assert_eq!(c.st.recovered, State::to_minor(300.0), "what it paid is the reserve's");
    let held: u64 = c.st.members.values().map(|m| m.pos).sum::<u64>() + c.st.recovered;
    let owed: u64 = c.st.contracts.values().map(|x| x.community_part()).sum();
    assert_eq!(held, owed, "and conservation holds");
}

// ------------------------------------------------- a cover is reserved whole --

/// A seed member's room spent while a draw still sits on its arc, and the
/// ledger that has it. Seed member 0 declares `SEED`; seed member 1 declares
/// 100.00, backs the accounts named, and has borrowed 150.00 from `lender`
/// (an IOU nobody covers), so its declaration net of what it owes is nothing
/// (`State::seed_available`) while what an account drew on its arc stays
/// committed there.
fn room_spent(accounts: usize, unit: f64) -> Chain {
    Chain::founded_with(&[SEED * unit, 100.0 * unit], accounts)
}

fn borrow_past_the_seed(c: &mut Chain, lender: MemberId, unit: f64) {
    c.ok(
        Tx::Sale {
            seller: Party::Member(lender),
            buyer: Party::Member(1),
            amount: 150.0 * unit,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(lender as usize), key(1)],
    );
    let room = c.st.seed_available().into_iter().find(|&(u, _)| u == 1).map(|(_, a)| a);
    assert_eq!(room, Some(0), "seed member 1 owes past its declaration");
    assert!(c.st.committed.get(&1).copied().unwrap_or(0) > 0, "and a draw still sits on its arc");
}

/// Sell `amount` to `buyer` on the minimum term, returning the row it books.
fn sell(c: &mut Chain, seller: MemberId, buyer: MemberId, amount: f64) -> ContractId {
    let row = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(seller),
            buyer: Party::Member(buyer),
            amount,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(seller as usize), key(buyer as usize)],
    );
    row
}

/// What a live row owes the community without being a leg a seed member keeps:
/// negative debt whose debt nothing reserves.
fn owed_and_unreserved(c: &Chain) -> Vec<ContractId> {
    let legs: BTreeSet<ContractId> = c.st.members.values().flat_map(|m| m.legs.iter().map(|&(leg, _)| leg)).collect();
    c.st.contracts
        .values()
        .filter(|k| k.outstanding > 0 && k.owed == Owed::Community && !legs.contains(&k.id))
        .map(|k| k.id)
        .collect()
}

/// **A seller is paid on cover exactly what the buyer reserves, whatever its
/// listing pays down.** Seed member 1 has spent its room, and a draw of 100.00
/// by D still sits on its arc. T's only capacity is B's stake on it, which B's
/// own seed does not carry, so T's 100.00 of cover is that draw rerouted:
/// seed member 0 stakes D, the draw is re-sourced there, and B's arc carries T
/// instead. The seller S lists D for half of what it earns. Paid its half,
/// D's draw falls to 50.00 and so does the route the cover took: a reservation
/// taken after the share finds 50.00 of the 100.00 read, the seller having
/// been paid the 100.00, and the 50.00 left is a debt to the community that
/// nothing reserves, no default of a seed member answers for and the levy
/// lends no part of.
///
/// The reservation is taken the moment the seller's receipt has freed what the
/// reading counted, before any share is paid: the cover is reserved whole, the
/// share is paid after it, and no row is owed to the community that is not a
/// leg.
///
/// Mutation that bites: in `sale::purchase`, receive the shares before the
/// reservation is taken.
#[test]
fn a_seller_is_paid_on_cover_exactly_what_the_buyer_reserves_when_its_listing_pays_a_draw_down() {
    // Seed members 0 and 1; D 2, T 3, S 4, X 5, Y 6.
    let mut c = room_spent(5, 1.0);
    let (a, b, d, t, s, x, y) = (0u64, 1u64, 2u64, 3u64, 4u64, 5u64, 6u64);
    c.back(b, d, 100.0);
    c.back(b, t, 100.0);
    for m in [s, x, y] {
        c.back(a, m, 500.0);
    }
    // D draws its whole capacity, which is B's stake alone; seed member 0
    // stakes it only after, so the draw is on B's arc and could be re-sourced.
    sell(&mut c, x, d, 100.0);
    c.back(a, d, 200.0);
    borrow_past_the_seed(&mut c, y, 1.0);
    c.ok(Tx::ListBeneficiaries { supporter: s, entries: vec![(d, 0.5)] }, &[key(s as usize)]);
    assert_eq!(c.cap(t), 100.0, "T's capacity is the rerouted draw");
    let owed_before = debt(&c, d);

    let row = sell(&mut c, s, t, 100.0);

    assert_eq!(owed_and_unreserved(&c), Vec::<ContractId>::new(), "no debt to the community that nothing reserves");
    let booked = &c.st.contracts[&row];
    assert_eq!(booked.covered_part(), State::to_minor(100.0), "the whole of what T could draw is covered");
    assert_eq!(booked.pooled, State::to_minor(100.0), "and reserved on the pool");
    assert_eq!(booked.uncovered, 0);
    assert_eq!(owed_before - debt(&c, d), State::to_minor(50.0), "D's draw was paid its half after the reservation");
    assert_eq!(pos(&c, s), State::to_minor(50.0), "and the seller kept the rest");
}

/// **The release a cover is read at is the release its seller's receipt makes,
/// the netting before it included.** S owes T 60.00 as an IOU due before S's
/// own draw of 50.00 on seed member 1's spent arc, and T's cover is that draw
/// rerouted. T buys 100.00 from S: the purchase nets the 60.00 in kind first,
/// so the 40.00 S then receives walks past the IOU, already paid, to the draw.
/// Read before the netting the same 40.00 is eaten by the IOU and releases
/// nothing, so the room it found, the draw whole, was a room the receipt then
/// took away.
///
/// Mutation that bites: in `sale::purchase`, read the cover with `&[]` for the
/// netting.
#[test]
fn a_cover_is_read_at_the_release_the_netting_leaves_its_sellers_receipt() {
    // Seed members 0 and 1; S 2, T 3, X 4, Y 5.
    let mut c = room_spent(4, 1.0);
    let (a, b, s, t, x, y) = (0u64, 1u64, 2u64, 3u64, 4u64, 5u64);
    c.back(b, s, 50.0);
    c.back(b, t, 100.0);
    for m in [x, y] {
        c.back(a, m, 500.0);
    }
    // S draws its whole capacity (B's 50.00), due after the IOU it then writes
    // to T, which nobody covers; seed member 0 stakes S only after.
    c.ok(
        Tx::Sale {
            seller: Party::Member(x),
            buyer: Party::Member(s),
            amount: 50.0,
            maturity_epochs: 2 * MATURITY,
            arb: None,
            offline: None,
        },
        &[key(x as usize), key(s as usize)],
    );
    let iou = sell(&mut c, t, s, 60.0);
    assert_eq!(c.st.contracts[&iou].creditor_part(), State::to_minor(60.0), "an IOU, nothing covered");
    c.back(a, s, 200.0);
    borrow_past_the_seed(&mut c, y, 1.0);

    let row = sell(&mut c, s, t, 100.0);

    assert_eq!(owed_and_unreserved(&c), Vec::<ContractId>::new(), "no debt to the community that nothing reserves");
    assert_eq!(c.st.contracts[&iou].outstanding, 0, "the 60.00 netted in kind");
    let booked = &c.st.contracts[&row];
    assert_eq!(booked.original, State::to_minor(40.0), "and the 40.00 left is T's");
    assert_eq!(booked.pooled, booked.covered_part(), "its cover is reserved on the pool");
    assert!(booked.covered_part() > 0, "some of it is covered");
}

/// **A seller whose own draw is the cover's route is paid the cover that
/// route still carries once the seller's receipt has paid it down.** S draws
/// 100.00 on seed member 1's spent arc, and T's only capacity is that draw
/// rerouted, so what S's receipt releases takes room away from T. The cover
/// that is read at no release (100.00) pays the draw whole and leaves T none,
/// and the one read at the release it buys (0.00) frees all. Neither is a
/// cover the booking finds: the largest that is, is the half, where what the
/// receipt of it pays down leaves the room to carry it.
///
/// Mutation that bites: in `sale::covered_after_release`, return the fixed
/// point where the release it buys is at least the one it was read at.
#[test]
fn a_cover_the_receipt_takes_the_room_of_is_read_at_the_half_the_room_carries() {
    // Seed members 0 and 1; S 2, T 3, X 4, Y 5. At 1,000 times the amounts the
    // search halves on a grid coarser than a unit.
    for unit in [1.0, 1_000.0] {
        let mut c = room_spent(4, unit);
        let (a, b, s, t, x, y) = (0u64, 1u64, 2u64, 3u64, 4u64, 5u64);
        let draw = 70.01 * unit;
        c.back(b, s, draw);
        c.back(b, t, draw);
        for m in [x, y] {
            c.back(a, m, 500.0 * unit);
        }
        sell(&mut c, x, s, draw);
        c.back(a, s, 200.0 * unit);
        borrow_past_the_seed(&mut c, y, unit);
        assert_eq!(c.cap(t), draw, "T's capacity is S's own draw rerouted");

        let row = sell(&mut c, s, t, 100.0 * unit);

        assert_eq!(owed_and_unreserved(&c), Vec::<ContractId>::new(), "no debt to the community that nothing reserves");
        let booked = &c.st.contracts[&row];
        let half = State::to_minor(draw) / 2;
        assert!(
            (half - half / 65_536..=half).contains(&booked.covered_part()),
            "the half is what the receipt of it leaves the room for, to a 65,536th: {} of {half} at {unit}",
            booked.covered_part()
        );
        assert_eq!(booked.pooled, booked.covered_part(), "and it is reserved whole");
        assert_eq!(booked.original, State::to_minor(100.0 * unit), "the rest is the seller's IOU");
    }
}
