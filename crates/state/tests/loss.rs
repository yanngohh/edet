//! What a seed member actually pays (the paper's §Recourse).
//!
//! The bound on a seed member's loss was measured long before this suite; the
//! settlement of it is what these probe. In a closed system the only way
//! anyone can pay is to become a debtor, so a default splits into two moves
//! that are one event: the community's loss lands on the seed members, each
//! owing its share as a LEG (**substitution**), and the defaulter's debt moves
//! to them (**subrogation**). The seller was paid at the sale and is not a
//! party to either.
//!
//! **Tested at the quantifier the theorem uses.** Every defect this model has
//! carried was a bound asserted over a set and tested over a singleton, and
//! the shape here is exactly the one that invites it: one seed arc, many
//! debtors, all defaulting. A per-default check passes in every one of them.
//!
//! **A leg is the seed member's own debt for a term.** It is written one term
//! out and paid as any debt is, by what its debtor sells; only a leg that has
//! fallen due is lent by the levy on the community's negative debt, and it
//! stays the seed member's own debt, owed back to the levy. While the leg
//! stands, whomever it is owed to, the piece the seed member holds on the
//! defaulter may be cured in kind, two signatures and no delivery, only above
//! it: what the seed member paid itself (`sale::in_kind_part`). A cure by PAYMENT reaches the seed
//! member as negative debt and pays its leg in turn, which is how the
//! defaulter makes the community whole; the probes below cure that way where
//! the seed member paid nothing itself.

mod common;

use common::{key, repay_tx, Chain, MATURITY, SEED};
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

/// What `debtor` owes `creditor` over live claims.
fn owed_to(c: &Chain, debtor: MemberId, creditor: MemberId) -> f64 {
    c.st.contracts
        .values()
        .filter(|x| x.debtor == debtor && x.creditor == creditor)
        .filter(|x| matches!(x.status, ContractStatus::Active | ContractStatus::Expired))
        .map(|x| x.outstanding)
        .sum::<u64>() as f64
        / 100.0
}

/// What `seed_member` owes the community for losses it stepped in for: its
/// live legs.
fn legs(c: &Chain, seed_member: MemberId) -> f64 {
    c.st.contracts
        .values()
        .filter(|x| x.debtor == seed_member && x.owed == Owed::Community)
        .filter(|x| matches!(x.status, ContractStatus::Active | ContractStatus::Expired))
        .map(|x| x.community_part())
        .sum::<u64>() as f64
        / 100.0
}

/// What `seed_member` owes back to the levy: what the levy lent of its live
/// legs.
fn owed_back(c: &Chain, seed_member: MemberId) -> u64 {
    c.st.contracts
        .values()
        .filter(|x| x.debtor == seed_member && x.creditor == seed_member)
        .filter(|x| matches!(x.status, ContractStatus::Active | ContractStatus::Expired))
        .map(|x| x.lent)
        .sum()
}

/// A seed member pays its legs the way anybody pays a debt: it sells to a
/// member holding a balance, and the receipt pays them down.
fn pay_legs(c: &mut Chain, seed_member: MemberId, buyer: MemberId) {
    let owed = legs(c, seed_member);
    c.ok(
        Tx::Sale {
            seller: Party::Member(seed_member),
            buyer: Party::Member(buyer),
            amount: owed,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(seed_member as usize), key(buyer as usize)],
    );
    assert_eq!(legs(c, seed_member), 0.0, "the legs are paid");
}

/// The defaulter pays `amount` of `cid` the way any debt is paid: it sells to
/// a member holding negative debt, who is not a seed member, and the receipt
/// pays its rows earliest due first. What reaches the seed member holding the
/// piece pays the seed member's own debts in turn, its leg first.
fn cure(c: &mut Chain, cid: ContractId, amount: f64) {
    let debtor = c.st.contracts[&cid].debtor;
    // What the debtor owes a candidate by IOU nets first and costs it no
    // negative debt, so a holder needs only the rest in hand.
    let owed_to = |holder: MemberId| -> u64 {
        c.st.contracts
            .values()
            .filter(|x| x.debtor == debtor && x.creditor == holder)
            .filter(|x| matches!(x.status, ContractStatus::Active | ContractStatus::Expired))
            .map(|x| x.creditor_part())
            .sum()
    };
    let holder =
        c.st.members
            .values()
            .filter(|m| m.id != debtor && !c.st.seed_members.contains_key(&m.id))
            .filter(|m| m.pos + owed_to(m.id) >= State::to_minor(amount))
            .map(|m| m.id)
            .next()
            .expect("a member holding enough negative debt to buy the cure");
    c.ok(
        Tx::Sale {
            seller: Party::Member(debtor),
            buyer: Party::Member(holder),
            amount,
            maturity_epochs: 0,
            arb: None,
            offline: None,
        },
        &[key(debtor as usize), key(holder as usize)],
    );
}

/// One seed member, a debtor and a creditor it has backed, and a defaulted
/// covered obligation of `amount` between them. Returns the chain and the
/// original contract id.
fn defaulted(amount: f64) -> (Chain, ContractId) {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, SEED);
    c.back(0, 2, SEED);
    let cid = c.lend(2, 1, amount);
    assert!(c.st.contracts[&cid].covered, "the fixture is about the COVERED tier");
    c.default_on(cid);
    (c, cid)
}

// ------------------------------------------------------- the two movements --

/// The community is made whole, and by somebody concrete. The seller was paid
/// at the sale, so its position is untouched; the covered debt was owed to the
/// community, and the seed member now owes it instead — goods and services,
/// which is the only thing "you lose 1000" can mean in a system with no
/// external redemption.
#[test]
fn a_default_lands_the_communitys_loss_on_the_seed_member() {
    let (c, _cid) = defaulted(1000.0);
    assert_eq!(owed_to(&c, 1, 2), 0.0, "the seller holds no claim on the defaulter");
    assert_eq!(c.st.members[&2].pos, State::to_minor(1000.0), "it was paid at the sale, and keeps it");
    assert!((legs(&c, 0) - 1000.0).abs() < 1e-9, "the seed member owes the community the loss");
    assert!(c.st.members[&0].debt_out == State::to_minor(1000.0), "which is a real debt, cached like any other");
}

/// The defaulter's debt does not vanish; it runs to the seed member. This is
/// classical subrogation arrived at from inside the model, and it is why
/// `Cure` needs no special case — only a new creditor.
#[test]
fn the_defaulters_debt_subrogates_to_the_seed_member() {
    let (c, cid) = defaulted(1000.0);
    assert!((owed_to(&c, 1, 0) - 1000.0).abs() < 1e-9, "the defaulter owes the seed member now");
    assert_eq!(c.st.contracts[&cid].creditor, 0, "and it is the same claim, not a new one");
    assert_eq!(c.st.contracts[&cid].status, ContractStatus::Expired, "still in default");
    assert!(c.st.members[&1].rep.open_default == State::to_minor(1000.0), "and still on the record");
}

/// Curing pays the seed member, who is the party now at risk, and what reaches
/// it pays the leg it owes for the same loss: the community is made whole
/// once, by the defaulter, and the seed member keeps nothing it was not owed.
#[test]
fn curing_after_substitution_pays_the_seed_member() {
    let (mut c, cid) = defaulted(1000.0);
    assert!((legs(&c, 0) - 1000.0).abs() < 1e-9, "the leg stands for the term the seed member has to pay it");

    cure(&mut c, cid, 1000.0);
    assert_eq!(c.st.contracts[&cid].status, ContractStatus::Cured);
    assert_eq!(owed_to(&c, 1, 0), 0.0, "the seed member has recovered");
    assert_eq!(legs(&c, 0), 0.0, "and its receipt paid its leg: the community is made whole once");
    assert!(c.st.edges.contains_key(&(2, 1)), "whoever pays stakes: the holder who bought the cure stakes the debtor");
}

/// The creditor cannot sign the cure of a claim that is no longer theirs.
/// Every discharge is authorised by the party who loses if it is wrong, and
/// after substitution that party is the seed member.
#[test]
fn the_old_creditor_can_no_longer_discharge_the_claim() {
    let (mut c, cid) = defaulted(1000.0);
    c.err(repay_tx(&c.st, cid, 1000.0), &[key(1), key(2)], ET_MEM_NOT_SIGNER);
    assert!((owed_to(&c, 1, 0) - 1000.0).abs() < 1e-9, "nothing moved");
}

// ------------------------------------------------------------ the sanction --

/// **The defaulter's standing stays consumed.** Substitution must not release
/// the flow the default committed, or the community paying a loss would
/// restore the member who caused it — and stealing through a default would
/// stop costing anything.
#[test]
fn substitution_does_not_give_the_defaulter_their_standing_back() {
    // Two seed members, backing different people: the creditor draws on the
    // second, so it keeps the headroom to keep writing after the first one's
    // seed is wholly absorbed.
    let mut c = Chain::founded(2, 2);
    let (debtor, creditor) = (2u64, 3u64);
    c.back(0, debtor, SEED);
    c.back(1, creditor, SEED);
    let cid = c.lend(creditor, debtor, SEED);
    c.default_on(cid);

    assert_eq!(c.cap(debtor), 0.0, "their capacity does not come back");
    assert_eq!(c.st.committed_total(), SEED, "the flow they took stays taken");

    // And they cannot do it again: the seed behind them is wholly absorbed.
    let second = c.lend(creditor, debtor, 100.0);
    assert!(!c.st.contracts[&second].covered, "a second obligation falls to the uncovered tier");

    // Only paying gives it back, and a payment gives back both at once: the
    // defaulter's cure releases the flow its default committed, reaches the
    // seed member as negative debt and pays the leg it owes for the same
    // loss. A cure in kind could not: while the leg stands the piece nets
    // only above it, so a seed member and its own defaulter cannot cure with
    // no delivery and cover the same seed again (`sale::in_kind_part`).
    c.err(repay_tx(&c.st, cid, SEED), &[key(debtor as usize), key(0)], ET_CTR_NO_TERM_BOOKS);
    // The holder is the creditor of the uncovered row too, which nets first:
    // the cure carries that row's amount beside the piece's.
    cure(&mut c, cid, SEED + 100.0);
    assert_eq!(c.st.committed_total(), 0.0);
    // Back, and more: whoever pays stakes, so the holder who bought the cure
    // now backs the debtor beside the seed member whose seed it drew.
    assert!(c.st.gross_capacity_of_set(&[debtor]) >= SEED, "the standing is back");
    assert_eq!(legs(&c, 0), 0.0, "the seed member's leg is paid by what reached it");
    assert!(c.cap(debtor) >= SEED, "and so is the room");
}

/// **One loss is netted once, and only while its leg owes.** A default leaves
/// its seed member holding the subrogated piece, whose hold stands on the
/// seed arc until the defaulter pays, and owing the leg until it pays; they
/// are one loss, since what the defaulter pays on the piece reaches the seed
/// member and pays the leg. New cover reads the seed less each loss ONCE,
/// while its leg still owes: the first default's leg paid, its piece's hold
/// is lifted from the seed (`State::lifted`) and the room is back, while the
/// defaulter's standing stays consumed; the second default, cured by payment,
/// leaves no mark at all — its cure paid the leg it answers ahead of an IOU
/// of the seed member's due earlier. At any moment, what honest sellers can
/// lose to one seed member is still its seed. That the overlap is read per PAIR is held by
/// `state::tests::a_loss_is_netted_once_per_pair_and_never_across_two_defaults`,
/// since a piece cured with its leg standing now arises only where a
/// re-denomination floored the piece below its leg.
///
/// Mutation that bites: drop the overlap from `State::seed_available` — a
/// loss of 1,000 leaves 500 of a seed of 2,500 to cover.
#[test]
fn a_seed_members_loss_is_netted_once_per_default() {
    let mut c = Chain::founded(1, 4);
    let (u, d, e, h, f) = (0u64, 1u64, 2u64, 3u64, 4u64);
    for m in [d, e, h, f] {
        c.back(u, m, SEED);
    }
    let first = c.lend(h, d, 1000.0);
    assert!(c.st.contracts[&first].covered);
    c.default_on(first);
    assert_eq!(
        c.cap(e),
        1500.0,
        "a loss of 1,000 against a seed of 2,500: counted as the hold, not the hold and the leg"
    );

    let second = c.lend(h, e, 1500.0);
    assert!(c.st.contracts[&second].covered, "the seed covers what the one loss left of it");
    // An IOU of the seed member's to F, due after the first leg and before
    // the second will be. Owed to F and not to H, so the sale to H below is
    // paid in negative debt rather than netted against it.
    let between = 31 + (edet_kernel::constants::LEG_TERMS - 1) * MATURITY;
    c.ok(
        Tx::Sale {
            seller: Party::Member(f),
            buyer: Party::Member(u),
            amount: 1500.0,
            maturity_epochs: between,
            arb: None,
            offline: None,
        },
        &[key(f as usize), key(u as usize)],
    );
    c.default_on(second);
    assert_eq!(c.cap(f), 0.0, "losses of 2,500 against a seed of 2,500 leave nothing");

    // The first leg paid — a receipt of the seed member's own pays its
    // earliest-due debt first — and its piece still standing on the arc.
    c.ok(
        Tx::Sale {
            seller: Party::Member(u),
            buyer: Party::Member(h),
            amount: 1000.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(u as usize), key(h as usize)],
    );
    assert_eq!(legs(&c, u), 1500.0, "the first leg is paid");
    assert_eq!(c.cap(f), 0.0, "and the second loss and the IOU to F net what the first gave back");
    // The second piece cured by payment: what reached the seed member through
    // it pays the leg it answers before the IOU to F, which fell due first.
    cure(&mut c, second, 1500.0);
    assert_eq!(c.st.contracts[&second].status, ContractStatus::Cured);
    assert_eq!(legs(&c, u), 0.0, "the cure paid the leg its piece answers");
    assert_eq!(owed_to(&c, u, f), 1500.0, "and the IOU due before it still stands");
    assert_eq!(c.cap(f), 1000.0, "the seed is net of the IOU, as of any debt, and of no paid leg");

    // The seed member repays F in kind, and nothing stands against its seed:
    // what the first defaulter still owes is its own standing, consumed.
    c.ok(Tx::repayment(u, f, 1500.0), &[key(u as usize), key(f as usize)]);
    let stake = State::from_minor(c.st.edges[&(u as usize, f as usize)]);
    assert!(stake < SEED, "F's own stake has decayed below the seed: {stake}");
    assert_eq!(c.cap(f), stake, "the seed covers again, its legs paid, and F's own stake is what binds");
    let behind_d = State::from_minor(c.st.edges[&(u as usize, d as usize)]);
    assert_eq!(c.cap(d), behind_d - 1000.0, "and the first defaulter's standing stays consumed by what it owes");
}

/// **A defaulter whose seed member pays its leg draws nothing again.** D is
/// backed on U's seed and buys 1,000 on cover from A, who holds what it was
/// paid; D never pays. U's leg is paid by U's own sale, so U's room is back
/// (`State::lifted`), but the piece's hold stays where it was: D's standing,
/// and what was staked through it, stays consumed until D pays, and D's next
/// purchase from A is A's own risk. A defaulter and an accomplice draw a
/// seed member's room once, however many times it is paid back.
///
/// Mutation that bites: release a piece's hold as its leg is paid (shrink
/// the piece to what its leg owes in `sale::receive`) instead of lifting it
/// from the seed; D's capacity is back and its second purchase is covered.
#[test]
fn a_defaulter_whose_seed_member_pays_its_leg_draws_nothing_again() {
    let mut c = Chain::founded(1, 3);
    let (u, d, a, h) = (0u64, 1u64, 2u64, 3u64);
    c.back(u, d, 1_000.0);
    c.back(u, h, 1_400.0);
    let first = c.lend(a, d, 1_000.0);
    assert!(c.st.contracts[&first].covered, "covered on U's seed");
    c.default_on(first);
    assert_eq!(legs(&c, u), 1_000.0, "U owes the community the leg");

    // U pays its leg by selling to H, who buys on its own cover.
    pay_legs(&mut c, u, h);
    let held_by_h = c.st.committed[&(u as usize)] - State::to_minor(1_000.0);
    assert_eq!(c.st.seed_floor(u), held_by_h, "the leg paid, only H's purchase stands against U's seed");
    assert_eq!(c.cap(d), 0.0, "while D's standing stays consumed by the piece");

    let second = c.lend(a, d, 500.0);
    assert!(!c.st.contracts[&second].covered, "so D's next purchase is A's own risk");
    assert_eq!(c.st.contracts[&first].holds(), State::to_minor(1_000.0), "the piece holds until D pays");
}

/// **An absorbed loss throttles the seed member's declaration while its leg
/// owes** — §Stability's floor stops a withdrawal out from under it, and new
/// cover reads the seed less it. This is the clause that stops a seed member
/// absorbing losses, never paying them, and covering the same amount over
/// again. Paying its leg frees it (`State::lifted`): the loss was the seed
/// member's own and is paid, and what the defaulter still owes is the
/// defaulter's standing, consumed until it pays.
///
/// Mutation that bites: drop the lifted part from `State::seed_floor`; the
/// seed stays drawn after the leg is paid.
#[test]
fn an_absorbed_loss_throttles_the_seed_members_declaration_while_its_leg_owes() {
    let (mut c, _cid) = defaulted(SEED);
    assert_eq!(c.st.seed_floor(0), edet_state::state::State::to_minor(SEED));
    c.err(Tx::DeclareSeed { member: 0, seed: SEED - 1.0 }, &[key(0)], ET_SED_BELOW_COMMITTED);
    assert_eq!(c.cap(2), 0.0, "and there is nothing left to cover anybody with");

    pay_legs(&mut c, 0, 2);
    assert_eq!(c.st.seed_floor(0), 0, "the leg paid, the seed is drawn by nothing");
    assert!(c.cap(2) > 0.0, "and covers again: {}", c.cap(2));
    assert_eq!(c.cap(1), 0.0, "while the defaulter's standing stays consumed");
}

/// **The substitution leg is uncovered, deliberately.** A covered one would
/// draw on what OTHERS have put behind this seed member — the loss walking a
/// hop further out through the graph, which is the path contagion the model
/// refuses. Losses land on source arcs, not on paths.
#[test]
fn the_substitution_leg_does_not_cascade_to_the_next_ring() {
    let mut c = Chain::founded(2, 2);
    // Seed member 1 has backed seed member 0, so if the leg were covered
    // there would be somewhere for the loss to go.
    c.back(1, 0, SEED);
    c.back(0, 2, SEED);
    c.back(0, 3, SEED);
    let cid = c.lend(3, 2, 1000.0);
    let drawn_before = c.st.committed_total();

    c.default_on(cid);

    let leg =
        c.st.contracts
            .values()
            .find(|x| x.debtor == 0 && x.owed == Owed::Community)
            .expect("the seed member's leg");
    assert!(!leg.covered, "the seed member's own liability is not covered by anybody else");
    assert_eq!(
        c.st.committed_total(),
        drawn_before,
        "and no further seed is drawn: the loss stops at the source arc it came from"
    );
}

/// **The bottom of the waterfall.** If the seed member lets its leg fall due
/// unpaid too, that is a public default of its own, and nothing further is
/// minted: the leg is uncovered, so there is nobody behind it to substitute.
/// Without an external asset the system cannot do better and must not pretend
/// to.
#[test]
fn a_seed_member_who_lets_its_leg_fall_due_is_in_default_in_public() {
    let (mut c, _cid) = defaulted(1000.0);
    let leg =
        c.st.contracts
            .values()
            .find(|x| x.debtor == 0 && x.owed == Owed::Community && x.status == ContractStatus::Active)
            .expect("the seed member's leg")
            .id;
    let contracts_before = c.st.contracts.len();

    c.default_on(leg);

    assert_eq!(c.st.contracts[&leg].status, ContractStatus::Expired);
    assert_eq!(c.st.contracts.len(), contracts_before, "nothing further is minted — there is nobody left to bill");
    assert!(c.st.members[&0].rep.open_default == State::to_minor(1000.0), "and the seed member's failure is on record");
}

// ---------------------------------------------------- who is substituted --

/// A creditor who is themselves the only seed member behind the claim covered
/// it themselves, and there is nothing to move. The same clause that stops a
/// coalition seeding itself, one level down. It was paid the cover at the
/// sale and pays its share back from that balance: the one row written is the
/// leg, closed as it is written, and nothing is owed toward oneself.
#[test]
fn a_creditor_who_underwrote_their_own_claim_simply_bears_it() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, SEED);
    let cid = c.lend(0, 1, 1000.0);
    let contracts_before = c.st.contracts.len();
    assert_eq!(c.st.members[&0].pos, State::to_minor(1000.0), "the seller was paid the cover");

    c.default_on(cid);

    assert_eq!(c.st.contracts.len(), contracts_before + 1, "one row: the leg");
    let leg = c.st.contracts.values().last().expect("the leg").clone();
    assert_eq!((leg.debtor, leg.creditor, leg.owed), (0, 0, Owed::Community), "{leg:?}");
    assert_eq!((leg.outstanding, leg.status), (0, ContractStatus::Settled), "paid as it was written: {leg:?}");
    assert_eq!((c.st.members[&0].pos, c.st.members[&0].debt_out), (0, 0), "from the balance; nothing owed");
    assert_eq!(c.st.contracts[&cid].creditor, 0, "and the claim does not move");
    assert_eq!(c.st.committed_total(), 1000.0, "the flow stays committed, as a default always leaves it");
}

/// An uncovered default substitutes nothing: nobody stood behind it, so the
/// creditor bears it alone — which is exactly what §Recourse promised when they chose
/// to lend beyond the debtor's capacity.
#[test]
fn an_uncovered_default_substitutes_nothing() {
    let mut c = Chain::founded(1, 2);
    // Nobody backs the debtor, so nothing of the claim is covered.
    c.back(0, 2, SEED);
    let cid = c.lend(2, 1, 400.0);
    assert!(!c.st.contracts[&cid].covered);
    let contracts_before = c.st.contracts.len();

    c.default_on(cid);
    assert_eq!(c.st.contracts.len(), contracts_before);
    assert_eq!(c.st.contracts[&cid].creditor, 2, "the creditor keeps a claim nobody will make good");
}

/// The crank is idempotent, so two nodes running it in the same block cannot
/// substitute twice. The second call finds a claim that is no longer Active
/// and refuses.
#[test]
fn a_second_crank_cannot_substitute_the_same_loss_again() {
    let (mut c, cid) = defaulted(1000.0);
    let contracts_before = c.st.contracts.len();
    let debt_before = c.total_debt();

    for _ in 0..3 {
        c.err(Tx::MarkExpired { contract: cid }, &[], ET_CTR_BAD_STATE);
    }
    assert_eq!(c.st.contracts.len(), contracts_before);
    assert!((c.total_debt() - debt_before).abs() < 1e-9);
}

// ---------------------------------------------------------- over the set --

/// **One seed, lent once, and absorbed once.** k debtors all backed by the
/// same seed member, all defaulting: the total the seed member is substituted
/// into is bounded by what they declared, however many defaults there are.
///
/// This is the exact scene a per-default check passes in every time — each
/// individual substitution is plainly within the seed, and the question is
/// whether the SUM is.
#[test]
fn many_defaults_racing_one_seed_arc_absorb_one_seed_in_total() {
    for k in [2usize, 5, 20] {
        // Seed member 0 backs every debtor; seed member 1 backs the creditor,
        // so the creditor keeps the headroom to keep writing while the first
        // seed is absorbed out from under everybody else.
        let mut c = Chain::founded(2, k + 1);
        let debtors: Vec<MemberId> = (2..2 + k as MemberId).collect();
        let creditor = 2 + k as MemberId;
        for &d in &debtors {
            c.back(0, d, SEED);
        }
        c.back(1, creditor, SEED);
        // Each of them looks fully backed on its own; together they share one
        // seed, and here they draw exactly all of it.
        let share = SEED / k as f64;
        let ids: Vec<ContractId> = debtors.iter().map(|&d| c.lend(creditor, d, share)).collect();
        assert!((c.st.committed_total() - SEED).abs() < 0.011, "k={k}: one seed, lent once");
        for &cid in &ids {
            assert!(c.st.contracts[&cid].covered, "k={k}: every one of them is covered");
        }

        // One boundary, every default at once — which is the racing case: the
        // sweep substitutes k losses into one seed arc inside a single
        // `begin_block`, with no ordering anybody chose.
        c.goto(MATURITY + 2);
        for &cid in &ids {
            assert_eq!(c.st.contracts[&cid].status, ContractStatus::Expired, "k={k}: all of them, in one sweep");
        }

        let absorbed: u64 = State::to_minor(legs(&c, 0));
        assert!(
            absorbed <= State::to_minor(SEED),
            "k={k}: the seed member is substituted into {absorbed} against a declared seed of {SEED}"
        );
        // Exact, not within a hundredth: the split partitions integers that
        // are already on the ledger's grid, so the bound is tight by
        // construction rather than to a tolerance.
        assert_eq!(absorbed, State::to_minor(SEED), "k={k}: and the bound must be tight, not vacuous");
        assert!((c.st.committed_total() - SEED).abs() < 0.011, "k={k}: every unit of it still drawn");
    }
}

/// A loss split across several seed members lands on each in proportion to
/// what their arc actually carried — a lookup, not an estimate, because the
/// obligation already remembers which seed arcs it drew and how much on
/// each.
#[test]
fn a_loss_splits_across_seed_members_by_what_each_arc_carried() {
    let mut c = Chain::founded_with(&[2500.0, 1000.0], 2);
    let (debtor, creditor) = (2u64, 3u64);
    c.back(0, debtor, 2500.0);
    c.back(1, debtor, 1000.0);
    c.back(0, creditor, 100.0);
    assert_eq!(c.cap(debtor), 3500.0, "backed by both");

    let cid = c.lend(creditor, debtor, 3500.0);
    let drawn: Vec<(usize, u64)> = c.st.hold_of(&c.st.contracts[&cid]).seed.clone();
    assert_eq!(drawn.len(), 2, "both arcs carried some of it");

    c.default_on(cid);

    let _ = creditor;
    for (u, f) in drawn {
        let owed = legs(&c, u as MemberId);
        let want = edet_state::state::State::from_minor(f);
        assert!(
            (owed - want).abs() < 0.011,
            "seed member {u} carried {want} and must be substituted into exactly that, not {owed}"
        );
    }
    let total: f64 = (0..2).map(|u| legs(&c, u)).sum();
    assert!((total - 3500.0).abs() < 0.011, "and together, the whole loss: {total}");
    assert!((c.total_debt() - 7000.0).abs() < 0.011, "the defaulter still owes it too, now to the seed members");
}

/// The split must lose nothing. Every unit of the defaulter's debt lands on
/// some seed member's subrogated claim, and every unit of the flow the
/// obligation held stays exactly where the caches say it is — §Verification invariant 2
/// asks for equality, not closeness, and the audit after every transition is
/// what enforces it.
#[test]
fn the_split_conserves_the_debt_and_the_flow_it_was_holding() {
    let mut c = Chain::founded_with(&[900.0, 700.0, 500.0], 2);
    let (debtor, creditor) = (3u64, 4u64);
    for u in 0..3 {
        c.back(u, debtor, 900.0);
    }
    c.back(0, creditor, 100.0);
    let cid = c.lend(creditor, debtor, 2100.0);
    let held_before = c.st.hold_of(&c.st.contracts[&cid]).clone();
    let committed_before = c.st.committed_total();
    let reserved_before = c.st.reserved_total();

    c.default_on(cid);

    assert_eq!(c.st.committed_total(), committed_before, "no seed released, none conjured");
    assert_eq!(c.st.reserved_total(), reserved_before, "and the defaulter's edges are exactly where they were");
    let subrogated: u64 =
        c.st.contracts
            .values()
            .filter(|x| x.debtor == debtor && matches!(x.status, ContractStatus::Expired))
            .map(|x| x.outstanding)
            .sum::<u64>();
    assert_eq!(subrogated, State::to_minor(2100.0), "the defaulter owes exactly what they owed");

    // Every piece's held sums back to the original, arc for arc.
    let mut edges: std::collections::BTreeMap<(usize, usize), u64> = Default::default();
    let mut seed: std::collections::BTreeMap<usize, u64> = Default::default();
    for x in c.st.contracts.values().filter(|x| x.debtor == debtor) {
        for &(k, a) in &x.held.edges {
            *edges.entry(k).or_default() += a;
        }
        for &(u, a) in &x.held.seed {
            *seed.entry(u).or_default() += a;
        }
    }
    for &(k, a) in &held_before.edges {
        assert_eq!(edges.get(&k).copied().unwrap_or(0), a, "arc {k:?} lost or gained in the split");
    }
    for &(u, a) in &held_before.seed {
        assert_eq!(seed.get(&u).copied().unwrap_or(0), a, "seed arc {u} lost or gained in the split");
    }
}

/// A defaulter who cures every subrogated piece pays each seed member what
/// that seed member was substituted into, and gets the whole of their standing
/// back — nothing is stranded by the split.
#[test]
fn curing_every_piece_makes_each_seed_member_whole_and_frees_the_flow() {
    let mut c = Chain::founded_with(&[2500.0, 1000.0], 2);
    let (debtor, creditor) = (2u64, 3u64);
    c.back(0, debtor, 2500.0);
    c.back(1, debtor, 1000.0);
    c.back(0, creditor, 100.0);
    let cid = c.lend(creditor, debtor, 3500.0);
    c.default_on(cid);

    let pieces: Vec<(ContractId, MemberId, f64)> =
        c.st.contracts
            .values()
            .filter(|x| x.debtor == debtor && x.status == ContractStatus::Expired)
            .map(|x| (x.id, x.creditor, State::from_minor(x.outstanding)))
            .collect();
    assert_eq!(pieces.len(), 2);
    // One payment, the whole of it, from the seller who holds the balance the
    // sale paid it: the receipt pays the pieces earliest due first, and what
    // reaches each seed member pays its leg.
    let whole: f64 = pieces.iter().map(|&(_, _, a)| a).sum();
    cure(&mut c, pieces[0].0, whole);

    assert_eq!(c.st.committed_total(), 0.0, "every seed arc is free again");
    assert!(c.st.members[&debtor].rep.open_default <= c.st.params.dust_minor(), "and the default is fully cured");
    assert_eq!(c.st.gross_capacity_of_set(&[debtor]), 3500.0, "with the whole of their standing back");
    for u in [0u64, 1u64] {
        assert_eq!(legs(&c, u), 0.0, "seed member {u}'s leg is paid by what reached it");
    }
    assert_eq!(c.cap(debtor), 3500.0, "and, the legs paid, the whole of their room");
}

/// A defaulter is not released by the community having paid. Substitution
/// moves who is owed; it does not shrink what is owed, and the audit's
/// conservation check is what says so after every step.
#[test]
fn substitution_moves_the_claim_without_shrinking_it() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, SEED);
    c.back(0, 2, SEED);
    let cid = c.lend(2, 1, 1000.0);
    let debt_before = c.total_debt();

    c.default_on(cid);

    assert!(
        (c.total_debt() - debt_before - 1000.0).abs() < 1e-9,
        "total obligation grows by exactly the loss: the seed member really did accept a liability"
    );
    assert!((owed_to(&c, 1, 0) - 1000.0).abs() < 1e-9, "the defaulter's half");
    assert!((legs(&c, 0) - 1000.0).abs() < 1e-9, "and the seed member's");
}

// ----------------------------------------- the tier is the whole of the rule --

/// **The default covered by its own creditor alone, which a loss pool would pay** —
/// the construction, and the reason there is no pool (§Recourse) rather
/// than patched.
///
/// `substitute` leaves through an early return when every seed arc behind a
/// claim is the creditor's own, and a `pool_covered = false` written after
/// the loop sits *after* that return. So a claim could be covered AND
/// pool-covered at once, and `PoolClaim` then wrote the loss off the defaulted
/// row, re-held it, and minted restitution from the covenanters. Measured
/// with such a layer, on this exact scene: **D's outstanding 300 → 0, D's capacity
/// restored to 300, the honest covenanter H drained 500 → 200.60, and D left
/// owing 0.60** — its own 1/501 restitution share. The defaulter walked and the
/// members who paid held nothing.
///
/// What this asserts is the model with no pool in it: the loss stays exactly
/// where §Recourse and §Recourse put it. A tier cannot be enforced by a flag cleared inside
/// one branch of something else, so the fix is at the tier.
#[test]
fn a_default_covered_by_its_own_creditor_releases_nobody_and_drains_nobody() {
    let mut c = Chain::founded(1, 2);
    // D (1) earns standing from U (0) alone, so U is the only seed member
    // behind anything D borrows — exactly the 300 it borrows, so no standing
    // is left over for decay to wear down beside the claim.
    c.back(0, 1, 300.0);
    // H (2) is the honest third party a pool would conscript.
    c.back(0, 2, SEED);

    let cid = c.lend(0, 1, 300.0);
    assert_eq!(
        c.st.hold_of(&c.st.contracts[&cid]).seed,
        vec![(0, 30_000)],
        "covered by its own creditor and nobody else"
    );

    let (contracts_before, debt_before) = (c.st.contracts.len(), c.total_debt());
    let h_debt_before = c.st.members[&2].debt_out;
    c.default_on(cid);

    assert!((c.outstanding(cid) - 300.0).abs() < 1e-9, "the loss is not written off: nothing pays it");
    assert_eq!(c.st.contracts[&cid].creditor, 0, "and it does not move — there is nobody to move it to");
    assert!(c.st.members[&1].debt_out == State::to_minor(300.0), "the defaulter still owes the whole of it");
    assert!(c.st.members[&1].rep.open_default == State::to_minor(300.0), "and is on record for it");
    assert_eq!(c.st.committed_total(), 300.0, "their flow stays consumed, which is the sanction");
    assert_eq!(c.cap(1), 0.0, "so no standing comes back");
    // U was paid the cover at the sale and pays its share back from it: the
    // one row written is U's leg, closed as it is written.
    assert_eq!(c.st.contracts.len(), contracts_before + 1, "no restitution, no second claim anywhere");
    let leg = c.st.contracts.values().last().expect("the leg").clone();
    assert_eq!((leg.debtor, leg.creditor, leg.owed, leg.outstanding), (0, 0, Owed::Community, 0), "{leg:?}");
    assert!((c.total_debt() - debt_before).abs() < 1e-9, "and total obligation is unmoved by a loss nobody moved");
    assert_eq!(c.st.members[&2].debt_out, h_debt_before, "H signed nothing and owes nothing");
}

/// **A signature manufactures no community backing.**
///
/// A pool commitment was uncapped and unreserved, so coverage was a free
/// signal: measured, a member holding **1.0** of standing committed **1e9**,
/// was recorded as 1,000,000,501 of "balance", and minted **399.9998** of a 400
/// claim while an honest member's 500 minted **nothing** — an uncovered
/// obligation the attacker never honours. A debtor covered by its own creditor with 1.0 to
/// show "pool covered" to every creditor, because coverage was keyed on the
/// debtor's own covenant.
///
/// After §Recourse there is exactly one quantity that says the community stands
/// behind a claim, and it is the cut. This is that assertion at the quantifier
/// the free-signature bound uses: whatever A signs, A confers what A holds.
#[test]
fn no_signature_manufactures_community_backing() {
    let mut c = Chain::founded(1, 4);
    // A (1) holds one honoured purchase and nothing more — enough to write
    // with, and nowhere near enough to carry anybody.
    c.back(0, 1, 50.0);
    c.back(0, 2, SEED); // H, honest and well backed
                        // D (3), the debtor, has no standing at all: any would seed that much of
                        // the claim (`Contract::uncovered`), and this probe is about the tier a
                        // claim nobody stands behind is left in.
    c.back(0, 4, SEED); // C, who lends

    assert!((c.st.conferrable(1) - 50.0).abs() < 1e-9, "A confers exactly what A holds");
    assert!(!c.st.fits_capacity(3, 400.0), "and D cannot carry 400 covered");

    let cid = c.lend(4, 3, 400.0);
    assert!(!c.st.contracts[&cid].covered, "so the claim sits in the uncovered tier, where §Recourse leaves it");
    assert_eq!(c.st.hold_of(&c.st.contracts[&cid]).seed, vec![], "backed by nothing, which is what uncovered means");

    // A signs everything A can, on its own behalf and D's. None of it is a
    // declaration of coverage, because there is no such transition — and none
    // of it moves the tier.
    //
    // The 1e9 is the point of comparison. `PoolCommit` took it: a commitment
    // was checked only against the member's own self-declared ceiling, so 1.0
    // of standing pledged a billion. The nearest thing the alphabet still has
    // is `DeclareSeed`, and it is refused outright — a declaration is capped
    // by what the community has actually put behind the declarer (plus their
    // external seed), which is the cut. That cap is what a covenant would need and what
    // a covenant could never carry, because a pledge reserves nothing at the
    // moment it matters.
    c.ok(Tx::ListBeneficiaries { supporter: 1, entries: vec![(3, 1.0)] }, &[key(1)]);
    c.err(Tx::DeclareSeed { member: 1, seed: 1e9 }, &[key(1)], ET_SED_ABOVE_CAPACITY);
    assert!((c.st.conferrable(1) - 50.0).abs() < 1e-9, "A confers what A held before signing all of it");
    assert!(!c.st.fits_capacity(3, 400.0), "and D still cannot carry 400");
    assert!(!c.st.contracts[&cid].covered, "the live claim is not upgraded by anybody's signature");

    // And the default lands where it was always going to land.
    let h_debt_before = c.st.members[&2].debt_out;
    let contracts_before = c.st.contracts.len();
    c.default_on(cid);
    assert!((c.outstanding(cid) - 400.0).abs() < 1e-9, "the creditor bears it, alone and in full");
    assert_eq!(c.st.contracts.len(), contracts_before, "nothing is minted from anybody who did not sign");
    assert_eq!(c.st.members[&2].debt_out, h_debt_before, "least of all from H");
}

// ------------------------------------------------------------- the throttle --

/// A defaulted covered claim subrogated to `U_b` (id 1), with `U_a` (id 0) also
/// reaching the debtor through one honoured uncovered purchase. Returns the
/// chain and the subrogated claim.
///
/// The honoured purchase is the whole point of the fixture: it is what gives
/// `flow::reserve` a second, cheaper arc to find, and `U_a` is id 0 so Dinic
/// finds it FIRST.
fn subrogated_with_a_second_arc() -> (Chain, ContractId) {
    let mut c = Chain::founded(2, 2);
    c.back(1, 2, 300.0);
    let cid = c.lend(3, 2, 300.0);
    assert_eq!(c.st.hold_of(&c.st.contracts[&cid]).seed, vec![(1, 30_000)], "covered by U_b alone");
    c.default_on(cid);
    assert_eq!(c.st.contracts[&cid].creditor, 1, "and subrogated to U_b");
    c.back(0, 2, 300.0);
    (c, cid)
}

/// **The throttle stays on the seed member that was substituted** —
/// construction, and §Recourse's load-bearing line made true.
///
/// "The seed arc stays committed until the defaulter repays the seed member"
/// assumed the hold left after a partial repayment sits where the old one sat.
/// `rehold` released the whole thing and re-solved, so the defaulter's own
/// honoured trade with a third party handed the solver a cheaper arc. Measured
/// on a re-solving cure, on this fixture: a cure of 100 moves **committed `{U_b: 300}`
/// → `{U_a: 200}`** — U_b, who bore a loss it has not paid, free to cover 300
/// again, and U_a's seed frozen indefinitely by a claim owed to somebody else.
#[test]
fn a_partial_cure_leaves_the_throttle_on_the_seed_member_that_was_substituted() {
    let (mut c, cid) = subrogated_with_a_second_arc();

    cure(&mut c, cid, 100.0);

    let held = &c.st.hold_of(&c.st.contracts[&cid]);
    assert_eq!(held.seed, vec![(1, 20_000)], "the piece still draws U_b, and only U_b");
    assert_eq!(held.edges, vec![((1, 2), 20_000)], "on the arc that was holding it");
    assert_eq!(c.st.seed_floor(1), 20_000, "U_b stays throttled by what it has not been repaid");
    assert_eq!(c.st.seed_floor(0), 0, "and U_a, who was never substituted, is free");
    assert!((c.outstanding(cid) - 200.0).abs() < 1e-9);
}

/// **The same repayment through a sale, which the audit did not name.**
/// `net_mutual` partially discharges Expired claims too — a subrogated claim
/// runs debtor → seed member, so the defaulter delivering goods to the
/// seed member it owes nets against it — and it reaches the same `rehold`.
/// Measured with a re-solve on this fixture: `committed {U_b: 300}` →
/// **`{U_a: 200}`**, identically. One code path, two economic acts, and the
/// audit had named one of them.
#[test]
fn netting_a_subrogated_claim_repays_the_same_seed_member() {
    let (mut c, cid) = subrogated_with_a_second_arc();
    // Paid its leg by selling, the seed member may take the piece in kind.
    pay_legs(&mut c, 1, 3);

    c.ok(
        Tx::Sale {
            seller: Party::Member(2),
            buyer: Party::Member(1),
            amount: 100.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(2), key(1)],
    );

    assert_eq!(c.st.contracts[&cid].status, ContractStatus::Expired, "a partial net leaves it defaulted");
    assert_eq!(c.st.hold_of(&c.st.contracts[&cid]).seed, vec![(1, 20_000)], "and repays U_b, not U_a");
    assert_eq!(c.st.seed_floor(0), 0, "U_a is untouched");
}

/// Repaying every unit frees every unit, and the seed lands exactly on zero
/// rather than near it.
#[test]
fn curing_a_piece_to_the_end_frees_exactly_what_it_held() {
    let (mut c, cid) = subrogated_with_a_second_arc();
    // A third of what is left each time, never below the installment floor,
    // and the last payment whole.
    let floor = State::from_minor(c.st.contracts[&cid].original.div_ceil(edet_kernel::constants::MAX_INSTALLMENTS));
    for _ in 0..40 {
        let left = c.outstanding(cid);
        if left <= c.st.params.dust {
            break;
        }
        let amount = if left <= 2.0 * floor { left } else { (left / 3.0).max(floor) };
        cure(&mut c, cid, amount);
        let ct = c.st.contracts[&cid].clone();
        if ct.status == ContractStatus::Expired {
            assert_eq!(ct.holds(), ct.outstanding, "hold vs book");
            assert_eq!(ct.held.seed.iter().map(|&(u, _)| u).collect::<Vec<_>>(), vec![1]);
        }
    }
    assert_eq!(c.st.contracts[&cid].status, ContractStatus::Cured);
    assert_eq!(c.st.committed_total(), 0.0, "every unit of seed is free again");
    assert_eq!(c.st.reserved_total(), 0.0, "and so is every arc");
}

/// A re-denomination and THEN a partial cure. The old path re-reserved and could
/// come up short — the fallback its own comment calls unreachable; a shrink
/// cannot, because it hands back a share of what it already holds. Stronger by
/// construction rather than by luck, at every factor the boundary suite uses.
#[test]
fn a_cure_after_a_re_denomination_keeps_its_seeding_and_its_seed_member() {
    for (num, den) in [(2u64, 3u64), (3, 2), (5, 7), (7, 5)] {
        let (mut c, cid) = subrogated_with_a_second_arc();
        c.st.rescale(num as f64 / den as f64);
        edet_state::invariants::audit(&c.st).expect("the re-denomination itself must hold");
        let before = c.st.contracts[&cid].clone();
        // The smallest partial the installment floor admits, and never one
        // that closes the row: a downward re-denomination can take `dust`
        // below the finest unit the ledger holds, and an amount that rounds to
        // nothing is refused rather than booked.
        let pay = before.original.div_ceil(edet_kernel::constants::MAX_INSTALLMENTS).max(1);
        if !before.covered || before.outstanding <= pay + 2 {
            continue;
        }

        cure(&mut c, cid, State::from_minor(pay));

        let after = c.st.contracts[&cid].clone();
        assert!(after.covered, "a cure after {num}/{den} lost the cover the fallback was meant to keep");
        assert_eq!(after.held.seed.iter().map(|&(u, _)| u).collect::<Vec<_>>(), vec![1], "at {num}/{den}");
        assert_eq!(after.holds(), after.outstanding, "at {num}/{den}");
    }
}

/// The shrink is per-arc and the seed side is allocated globally, so the two
/// could in principle disagree — A3's shape, one transition over: a hold whose
/// seed claims more than its own kept arcs can deliver. Probed on the topology
/// that has an intermediary in it, one seed member reaching the debtor down TWO
/// two-hop paths, at every cure amount from one minor unit to four hundred.
#[test]
fn a_shrunk_hold_never_claims_more_seed_than_its_arcs_deliver() {
    let mut checked = 0;
    for step in 0..400u64 {
        let mut c = Chain::founded(1, 4);
        c.back(0, 1, 1000.0);
        c.back(0, 2, 1001.0);
        c.back(1, 3, 1000.0);
        c.back(2, 3, 1001.0);
        let room = c.cap(3);
        let cid = c.lend(4, 3, room);
        if !c.st.contracts[&cid].covered {
            continue;
        }
        c.default_on(cid);
        // Four hundred cure amounts, one minor unit apart, starting at the
        // smallest partial the installment floor admits: this probe is about
        // the shrink and not the floor.
        let cure_minor = c.st.contracts[&cid].original.div_ceil(edet_kernel::constants::MAX_INSTALLMENTS) + step;
        let amount = cure_minor as f64 / 100.0;
        if amount >= c.outstanding(cid) {
            continue;
        }
        cure(&mut c, cid, amount);

        let ct = &c.st.contracts[&cid];
        let mut arcs = edet_kernel::flow::Edges::new();
        for &(k, a) in &ct.held.edges {
            *arcs.entry(k).or_insert(0) += a;
        }
        let claimed = ct.holds();
        let deliverable = edet_kernel::flow::capacity(
            &arcs,
            &Default::default(),
            &Default::default(),
            &ct.held.seed,
            &[ct.debtor as usize],
            c.st.next_member as usize,
            claimed,
        );
        assert_eq!(deliverable, claimed, "cure of {amount}: seed claims {claimed}, arcs deliver {deliverable}");
        checked += 1;
    }
    assert!(checked > 300, "only {checked} cures actually landed — the sweep is vacuous");
}

/// Randomised: many defaulted scenes, each with an arc the solver would have
/// preferred, and a partial cure of every piece. The audit runs after every
/// transition; what this adds is that no piece's throttle ever wanders and the
/// hold never disagrees with the book.
#[test]
fn randomised_partial_cures_never_move_a_throttle() {
    struct R(u64);
    impl R {
        fn pick(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }
    let mut rng = R(0x7E11_7A1E_5EED_0001);
    let (mut scenes, mut cures) = (0, 0);
    for _ in 0..120 {
        let k = 2 + rng.pick(3) as usize;
        let seeds: Vec<f64> = (0..k)
            .map(|_| 200.0 + rng.pick(2000) as f64 + rng.pick(100) as f64 / 100.0)
            .collect();
        let mut c = Chain::founded_with(&seeds, 3);
        let (d, cr) = (k as u64, k as u64 + 1);
        let mut backed = 0;
        for u in 0..k as u64 {
            if rng.pick(3) > 0 {
                c.back(u, d, 100.0 + rng.pick(500) as f64 + rng.pick(100) as f64 / 100.0);
                backed += 1;
            }
        }
        if backed == 0 {
            continue;
        }
        let room = c.cap(d);
        if room <= 1.0 {
            continue;
        }
        let cid = c.lend(cr, d, (room * (50 + rng.pick(51)) as f64 / 100.0).max(1.0));
        if !c.st.contracts[&cid].covered {
            continue;
        }
        c.default_on(cid);
        scenes += 1;
        // The defaulter honours an uncovered purchase from a seed member that
        // did NOT back it — the arc a re-solve walks onto.
        for u in 0..k as u64 {
            if !c.st.edges.contains_key(&(u as usize, d as usize)) {
                c.back(u, d, 100.0 + rng.pick(300) as f64);
                break;
            }
        }
        let pieces: Vec<(ContractId, MemberId)> =
            c.st.contracts
                .values()
                .filter(|x| x.debtor == d && x.status == ContractStatus::Expired && x.covered)
                .map(|x| (x.id, x.creditor))
                .collect();
        // A payment lands on the defaulter's rows earliest due first, and the
        // pieces fall due together, so each piece is cured in part and then
        // whole before the next is reached: the partial cure is what the
        // probe measures, the whole one what clears the way.
        for (id, seed_member) in pieces {
            let left = c.outstanding(id);
            let pay = (left * (1 + rng.pick(90)) as f64 / 100.0).max(0.01);
            if left <= 3.0 * c.st.params.dust || pay >= left {
                cure(&mut c, id, left);
                continue;
            }
            cure(&mut c, id, pay);
            cures += 1;
            let ct = c.st.contracts[&id].clone();
            if ct.status == ContractStatus::Expired {
                assert_eq!(
                    ct.held.seed.iter().map(|&(u, _)| u as MemberId).collect::<Vec<_>>(),
                    vec![seed_member],
                    "piece {id} moved its throttle off seed member {seed_member}"
                );
                assert_eq!(ct.holds(), ct.outstanding, "piece {id}");
            }
            let rest = c.outstanding(id);
            cure(&mut c, id, rest);
        }
    }
    assert!(scenes > 40 && cures > 40, "not enough scenes ({scenes}) or cures ({cures}) — the sweep is vacuous");
    // Printed rather than pinned: the floor above is the gate, and a document
    // quoting "114 scenes, 204 cures" should be able to read the figure off a
    // run rather than off a written claim.
    println!("randomised partial cures: {scenes} scenes, {cures} cures");
}

/// **A seed member's exposure is bounded at a moment, and it ends it by
/// paying its legs and lowering to zero.** The room a default holds clears as
/// its leg is paid (`State::lifted`): a seed member that has honoured the
/// substitution leg in full is floored at nothing for that default, may lower
/// its declaration to zero at once, and the declaration then caps nothing it
/// still answers for. The piece's hold stands where it was, so the
/// defaulter's standing stays consumed until it pays, whoever holds the seed
/// now; the defaulter's cure is what releases it.
///
/// Mutation that bites: drop the lifted part from `State::seed_floor`; the
/// seed member is floored at the piece's hold, by the defaulter's choice
/// alone.
#[test]
fn a_seed_member_that_has_paid_its_leg_is_floored_at_nothing_for_it() {
    let mut c = Chain::founded(2, 2);
    let (d, cr) = (2u64, 3u64);
    c.back(0, d, 500.0);
    c.back(1, cr, SEED);
    let cid = c.lend(cr, d, 500.0);
    assert!(c.st.contracts[&cid].covered);
    c.default_on(cid);
    assert_eq!(c.st.seed_floor(0), State::to_minor(500.0), "while the leg owes, the seed stands behind it");
    c.err(Tx::DeclareSeed { member: 0, seed: 0.0 }, &[key(0)], ET_SED_BELOW_COMMITTED);

    // The seed member pays everything its leg owes.
    assert!(legs(&c, 0) > 0.0);
    pay_legs(&mut c, 0, cr);

    assert_eq!(c.st.seed_floor(0), 0, "the leg paid, nothing stands against the seed for it");
    assert_eq!(c.st.committed[&0], State::to_minor(500.0), "while the piece's hold stands where it was");
    assert_eq!(c.cap(d), 0.0, "so the defaulter's standing stays consumed");
    c.ok(Tx::DeclareSeed { member: 0, seed: 0.0 }, &[key(0)]);
    assert!(!c.st.seed_members.contains_key(&0), "the seed member has lowered to nothing");
    assert!((c.outstanding(cid) - 500.0).abs() < 1e-9, "and the defaulter still owes it the piece");

    // The defaulter's cure releases the hold.
    c.ok(repay_tx(&c.st, cid, 500.0), &[key(d as usize), key(0)]);
    assert_eq!(c.st.committed.get(&0).copied().unwrap_or(0), 0, "the defaulter repaying releases its standing");
}

/// What `u`'s seed has room for in new cover: what new cover reads of it
/// (`State::seed_available`) less what it commits.
fn room(c: &Chain, u: MemberId) -> u64 {
    let avail =
        c.st.seed_available()
            .iter()
            .find(|&&(i, _)| i == u as usize)
            .map_or(0, |&(_, a)| a);
    avail.saturating_sub(c.st.committed.get(&(u as usize)).copied().unwrap_or(0))
}

/// **A share paid from the balance at the substitution clears its room at
/// once.** Seed member 0's seed covers 500 to member 2, who defaults. Holding
/// 600 when the default lands, 0 pays its whole share from it: the leg is
/// written closed beside its piece, and the 500 the piece holds on 0's arc
/// stands against the seed no more, for new cover and for the floor, so 0 may
/// lower to zero at once, exactly as when it holds nothing at the default and
/// pays its leg by a later sale. One cent short, the cent is a leg that stands
/// against the seed until it is paid, and the rest is lifted. In every arm
/// the piece's hold stays on 0's arc and the defaulter's standing stays
/// consumed, at the default and two hundred epochs on.
///
/// Mutations that bite: write no leg where the balance pays the share whole
/// (`loss::substitution_leg` returning `None`, so no pair is kept); holding
/// 600, seed member 0 is floored at the piece's 500 until the defaulter pays.
/// Lift a hold whatever its leg still owes (`State::lifted` reading every leg
/// as paid); the room is back while the leg still owes.
#[test]
fn a_share_paid_from_the_balance_at_the_substitution_clears_its_room_at_once() {
    let (d, cr, b) = (2u64, 3u64, 4u64);
    // What seed member 0 holds when the default lands; `None` holds nothing
    // then and pays its leg by a sale after it.
    let scene = |held: Option<f64>| -> (Chain, ContractId) {
        let mut c = Chain::founded(2, 3);
        c.back(1, b, 1000.0);
        c.back(0, d, 500.0);
        if let Some(h) = held {
            // Paid on b's cover, which seed 1's arc carries: 0's own seed
            // stands behind nothing but the defaulter.
            sell(&mut c, 0, b, h, 300);
            assert_eq!(c.st.members[&0].pos, State::to_minor(h));
        }
        let cid = c.lend(cr, d, 500.0);
        assert!(c.st.contracts[&cid].covered && c.st.contracts[&cid].uncovered == 0);
        c.default_on(cid);
        assert_eq!(c.st.contracts[&cid].creditor, 0, "the piece is 0's");
        if held.is_none() {
            assert_eq!(c.st.seed_floor(0), State::to_minor(500.0), "the leg owes, so the room is held");
            assert_eq!(room(&c, 0), State::to_minor(SEED - 500.0));
            sell(&mut c, 0, b, 600.0, 300);
        }
        (c, cid)
    };
    for held in [Some(600.0), None] {
        let (mut c, cid) = scene(held);
        assert_eq!(legs(&c, 0), 0.0);
        assert_eq!(c.st.members[&0].debt_out, 0);
        assert_eq!(c.st.seed_floor(0), 0, "held {held:?}: the share paid, nothing stands against the seed for it");
        assert_eq!(room(&c, 0), State::to_minor(SEED), "held {held:?}: the whole seed covers new credit");
        let pair = c.st.members[&0].legs.clone();
        assert_eq!(pair.len(), 1, "held {held:?}: the leg is kept beside its piece");
        let leg = c.st.contracts[&pair[0].0].clone();
        assert_eq!(pair[0].1, cid);
        assert_eq!((leg.owed, leg.outstanding), (Owed::Community, 0), "held {held:?}: and owes nothing: {leg:?}");
        assert_eq!(c.st.committed[&0], State::to_minor(500.0), "held {held:?}: the piece's hold stays where it was");
        assert_eq!(c.cap(d), 0.0, "held {held:?}: so the defaulter's standing stays consumed");
        c.goto(c.st.epoch + 200);
        assert_eq!((c.st.seed_floor(0), room(&c, 0)), (0, State::to_minor(SEED)), "held {held:?}: and stays so");
        assert_eq!(c.cap(d), 0.0);
        c.ok(Tx::DeclareSeed { member: 0, seed: 0.0 }, &[key(0)]);
        assert!(!c.st.seed_members.contains_key(&0), "held {held:?}: 0 lowers to nothing");
        // The defaulter's payment releases the hold, as any cure does.
        c.ok(repay_tx(&c.st, cid, 500.0), &[key(d as usize), key(0)]);
        assert_eq!(c.st.committed.get(&0).copied().unwrap_or(0), 0);
    }

    // One cent short: the cent is the leg, and holds the room it owes.
    let (mut c, cid) = scene(Some(499.99));
    assert_eq!(c.st.members[&0].pos, 0, "the balance paid what it could");
    assert_eq!(legs(&c, 0), 0.01);
    assert_eq!(c.st.seed_floor(0), 1, "one minor unit stands against the seed");
    assert_eq!(room(&c, 0), State::to_minor(SEED - 0.01));
    c.err(Tx::DeclareSeed { member: 0, seed: 0.0 }, &[key(0)], ET_SED_BELOW_COMMITTED);
    assert_eq!(c.st.committed[&0], State::to_minor(500.0));
    assert_eq!(c.cap(d), 0.0);
    // A sale of a cent would be dust: one of a unit pays the cent first.
    sell(&mut c, 0, b, 1.0, 300);
    assert_eq!(legs(&c, 0), 0.0);
    assert_eq!((c.st.seed_floor(0), room(&c, 0)), (0, State::to_minor(SEED)), "the cent paid, the room is back");
    assert!(c.st.contracts[&cid].outstanding > 0, "while the defaulter still owes the piece");
}

/// The same lock with **no default at all** is bounded in TIME by the cover
/// horizon, measured from the ACCEPTANCE, and in v0.8 at the booking alone: a
/// covered debt is owed to the community, which nobody can consent for, so it
/// is never extended — and a purchase dated past the horizon is covered not at
/// all. So a seed member's seed is held by a purchase at most the horizon, a
/// year at genesis, whatever its parties sign.
#[test]
fn a_seed_is_held_only_to_the_cover_horizon_from_acceptance() {
    let mut c = Chain::founded(2, 2);
    let (d, cr) = (2u64, 3u64);
    c.back(0, d, 500.0);
    c.back(1, cr, SEED);
    let h = c.st.params.cover_horizon_epochs();
    let cid = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(cr),
            buyer: Party::Member(d),
            amount: 500.0,
            maturity_epochs: h,
            arb: None,
            offline: None,
        },
        &[key(d as usize), key(cr as usize)],
    );
    assert!(c.st.contracts[&cid].covered, "within the horizon, covered");
    assert_eq!(c.st.seed_floor(0), edet_state::state::State::to_minor(500.0));
    c.err(
        Tx::Extend { contract: cid, new_maturity_epoch: c.st.contracts[&cid].maturity_epoch + 1 },
        &[key(d as usize), key(cr as usize)],
        ET_CTR_BAD_STATE,
    );
    let past = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(cr),
            buyer: Party::Member(d),
            amount: 10.0,
            maturity_epochs: h + 1,
            arb: None,
            offline: None,
        },
        &[key(d as usize), key(cr as usize)],
    );
    assert!(!c.st.contracts[&past].covered, "past the horizon, the seller's own risk");
    // The one lever is the dial, and its genesis value.
    assert_eq!(h, edet_kernel::constants::COVER_HORIZON_EPOCHS);
    assert_eq!(edet_kernel::constants::COVER_HORIZON_EPOCHS, 365);
    assert_eq!(edet_kernel::constants::EPOCH_SECS, 86_400);
}

// ------------------------------------------------------- the review's probes --

mod final_review_panel {
    use super::*;
    use std::collections::BTreeSet;

    /// **The panel survives substitution, and the award runs between the
    /// parties it was consented by.** The row becomes the seed member's claim
    /// at a default, and dropping the panel with the change of creditor closed
    /// the buyer's remedy for non-delivery in the one case a buyer withholds
    /// payment. The terms name the parties they bind, so the award is paid by
    /// the original seller to the original buyer — out of the balance the sale
    /// paid it, first — bounded by the original amount, and never against the
    /// seed member. The buyer's receipt then pays down what the buyer owes, as
    /// any receipt does: here, the seed member it defaulted onto.
    ///
    /// Mutation that bites: clear `arb` in `substitute`, or read the award's
    /// parties off the row.
    #[test]
    fn the_panel_survives_substitution_and_the_award_runs_between_the_original_parties() {
        let mut c = Chain::founded(1, 3);
        let (u, d, cr, arb) = (0u64, 1u64, 2u64, 3u64);
        c.back(u, d, 500.0);
        let cid = c.st.next_contract;
        c.ok(
            Tx::Sale {
                seller: Party::Member(cr),
                buyer: Party::Member(d),
                amount: 300.0,
                maturity_epochs: 30,
                arb: Some(ArbTermsWire {
                    arbiters: BTreeSet::from([arb]),
                    quorum: 1,
                    window_epochs: 90,
                    award_cap: 300.0,
                }),
                offline: None,
            },
            &[key(d as usize), key(cr as usize)],
        );
        assert!(c.st.contracts[&cid].covered);
        c.default_on(cid);
        let row = (*c.st.contracts[&cid]).clone();
        assert_eq!(row.creditor, u, "the row is the seed member's claim now");
        let terms = row.arb.expect("the panel survives the change of creditor");
        assert_eq!((terms.debtor, terms.creditor, terms.amount), (d, cr, State::to_minor(300.0)));

        assert_eq!(c.st.members[&cr].pos, State::to_minor(300.0), "the seller holds what the sale paid it");
        c.ok(Tx::ArbAttest { contract: cid, arbiter: arb, amount: 300.0 }, &[key(arb as usize)]);
        c.goto(92);
        assert_eq!(c.st.members[&cr].pos, 0, "paid at the window's close, from the seller's balance");
        assert_eq!(c.st.members[&d].debt_out, 0, "and the buyer's receipt paid what it owed the seed member");
        assert!(
            c.st.contracts.values().all(|x| !(x.debtor == u && x.creditor == d)),
            "nothing is minted against the seed member, who was never asked"
        );
    }
}

/// **A seed member loses its seed once, not once per round.** After
/// substitution the seed member IS the creditor of the defaulted claim, and a
/// cure is two signatures and no delivery — so a seed member and its own
/// defaulter can "cure" with nothing delivered, and the committed flow comes
/// back. Read on the gross declaration, the same seed then covered the next
/// honest seller while the leg owed to the last one was never paid: measured,
/// a seed of 2,500 took 10,000 from four sellers in four rounds, every one of
/// them told the credit was covered, every invariant green throughout.
///
/// While the leg stands the piece may be cured in kind only above it, what
/// the seed member paid itself (`sale::in_kind_part`), so the pair's cure is
/// refused outright; and a seed covers nothing new while its declarer owes
/// (`State::seed_available`), so even a leg paid by selling hands back the
/// flow and not the room: what honest sellers can lose to one seed member,
/// over any number of rounds, is its declared seed.
///
/// At every fraction of what the seed still covers, since a loss netted once
/// per default adds back the most where each round takes only part of it.
#[test]
fn a_colluding_cure_does_not_let_a_seed_member_seed_the_same_seed_again() {
    for fraction in [1.0, 0.5, 0.3] {
        colluding_cures_at(fraction);
    }
}

fn colluding_cures_at(fraction: f64) {
    // U = 0 declares 2,500; D = 1 is U's own key; H = 2..=9 are honest sellers.
    let mut c = Chain::founded(1, 9);
    let (u, d) = (0u64, 1u64);
    c.back(u, d, SEED);
    // The last seller has standing of its own to pay for a write with: the
    // key, owing its whole seed, cannot even pay to be lent to.
    c.back(u, 9, 100.0);

    let mut covered_to_d = 0.0;
    for seller in 2u64..=9 {
        let cap = (c.cap(d) * fraction).floor().max(c.cap(d).min(1.0));
        if cap <= 0.0 {
            break;
        }
        let cid = c.lend(seller, d, cap);
        assert!(c.st.contracts[&cid].covered, "round with {seller}: within capacity, so covered");
        covered_to_d += cap;
        c.default_on(cid);
        assert_eq!(c.st.contracts[&cid].creditor, u, "the claim subrogates to the seed member");
        // The two signatures that owe each other, no delivery: refused, since
        // the seed member paid nothing of this itself and owes the whole leg.
        c.err(repay_tx(&c.st, cid, cap), &[key(d as usize), key(u as usize)], ET_CTR_NO_TERM_BOOKS);
    }
    assert!(
        covered_to_d <= SEED,
        "at {fraction}: honest sellers were told {covered_to_d} was covered against a seed of {SEED}"
    );
    assert!(c.cap(d) <= SEED - covered_to_d, "at {fraction}: what is left is what was never lost");
    if c.cap(d) > 0.0 {
        return;
    }
    let second = c.lend(9, d, 1.0);
    assert!(!c.st.contracts[&second].covered, "so a further loan is the creditor's own risk, and says so");
}

/// **A seed member's own key cannot ride the float.** The colluding pair of
/// `a_colluding_cure_does_not_let_a_seed_member_seed_the_same_seed_again`,
/// over eight terms, beside a float of 100,000 held by an honest seller. With
/// the rule off, the key draws the seed once and defaults, the leg keeps the
/// seed consumed, and a cure with nothing delivered is refused while the leg
/// stands, before its term runs out and after. With it on, the float lends
/// the leg once it has fallen due, and the leg stays the seed member's own,
/// owed back to the levy: the pair still nets nothing in kind, the piece holds
/// the seed until the key pays, and the key draws the seed once either way.
///
/// Mutations that bite: let a piece net in kind below its leg
/// (`sale::in_kind_part` reading the creditor part), and the pair cures with
/// nothing delivered inside the term; close the leg at the levy
/// (`pay_down` and `close_if_paid` in place of the flip to `Owed::Levy` in
/// `sale::levy_legs`), and the pair cures with nothing delivered once the
/// float has paid. Either way the key draws the seed every term.
#[test]
fn a_seed_members_own_key_cannot_ride_the_float() {
    let rounds = |levy: bool| -> (f64, usize, u64) {
        let mut c = Chain::founded_with(&[SEED, 400_000.0], 12);
        c.st.params.lapse = levy;
        let (u, w, d, b, h) = (0u64, 1u64, 2u64, 3u64, 4u64);
        c.back(u, d, SEED);
        c.back(w, b, 100_000.0);
        c.ok(
            Tx::Sale {
                seller: Party::Member(h),
                buyer: Party::Member(b),
                amount: 100_000.0,
                maturity_epochs: 300,
                arb: None,
                offline: None,
            },
            &[key(h as usize), key(b as usize)],
        );
        let (mut covered, mut defaults) = (0.0, 0);
        // Refused as a repayment (`ET-CTR-009`, a sale for no term that books)
        // or, once both are in default, at the gate (`ET-BND-001`): either
        // way nothing nets.
        let cure = |c: &mut Chain, cid: ContractId| {
            let row = c.st.contracts[&cid].clone();
            if row.status == ContractStatus::Expired && row.creditor == u && row.creditor_part() > 0 {
                let tx = repay_tx(&c.st, cid, State::from_minor(row.creditor_part()));
                let out = c.apply(tx, &[key(d as usize), key(u as usize)]);
                assert!(
                    matches!(out, Err(Error(ET_CTR_NO_TERM_BOOKS | ET_BOND_EXHAUSTED))),
                    "a cure with nothing delivered: {out:?}"
                );
                assert_eq!(c.st.contracts[&cid].outstanding, row.outstanding, "and nothing netted");
            }
        };
        for seller in 5u64..=12 {
            let cap = c.cap(d).floor();
            if cap < 1.0 {
                break;
            }
            let cid = c.lend(seller, d, cap);
            let row = c.st.contracts[&cid].clone();
            if !row.covered {
                break;
            }
            covered += State::from_minor(row.covered_part());
            c.goto(c.st.epoch + MATURITY + 1);
            if c.st.contracts[&cid].status == ContractStatus::Expired {
                defaults += 1;
            }
            cure(&mut c, cid);
            // The leg falls due: with the rule on, the float lends it over
            // the term after.
            c.goto(c.st.epoch + (edet_kernel::constants::LEG_TERMS + 1) * MATURITY);
            cure(&mut c, cid);
        }
        (covered, defaults, owed_back(&c, u))
    };
    let (off, off_defaults, off_back) = rounds(false);
    assert_eq!((off, off_defaults, off_back), (SEED, 1, 0), "without the levy the key draws the seed once");
    let (on, on_defaults, on_back) = rounds(true);
    assert_eq!((on, on_defaults), (SEED, 1), "with it too: the leg the levy lent nets nothing in kind");
    assert_eq!(on_back, State::to_minor(SEED), "and the seed member owes the levy what it lent");
}

/// **A seed member's own key extracts nothing net.** S's own key D takes
/// 2,500 of goods from the honest H on S's seed and never pays; once H's
/// float is parked past its stamp it carries D's purchase a term
/// (`sale::carry`) and is handed it back when it falls due again; D defaults,
/// the leg falls due and the levy lends it from H's float. S then sells H 2,500 of goods and
/// its receipts pay the levy back: H is whole, S holds nothing of what it was
/// paid, and the leg paid, S's room is back (`State::lifted`) while the piece
/// keeps D's standing consumed. Over three rounds of a fresh key each, what S
/// delivers equals what its keys took, and the honest holder ends where it
/// began: the room a default clears is paid for by the seed member's own
/// goods, every round.
///
/// Mutations that bite: close the leg at the levy (`pay_down` and
/// `close_if_paid` in place of raising `Contract.lent` in
/// `sale::levy_legs`); S owes the levy nothing and H is left 2,500 short a
/// round. Lift a piece's hold as the levy lends its leg rather than as it is
/// paid (`State::lifted` reading the unlent part); the room comes back before
/// S has delivered anything.
#[test]
fn a_seed_members_own_key_extracts_nothing_net() {
    let (s, w, b, h) = (0u64, 1u64, 2u64, 3u64);
    let mut c = levied(&[SEED, 400_000.0], 8);
    // The float is bought on a term that outlasts the three rounds, the
    // carry's term, the leg's terms and the term of slices after them each,
    // so B's own debt never
    // falls due inside the scene; three, so every key's account is seated
    // inside the row retention a fixture account is kept for.
    c.st.params.cover_horizon = 1000.0;
    c.back(w, b, 100_000.0);
    sell(&mut c, h, b, 100_000.0, 900);
    let float = c.st.members[&h].pos;
    let (mut took, mut delivered, mut carried) = (0u64, 0u64, 0u32);
    for d in 4u64..=6 {
        c.back(s, d, SEED);
        let row = sell(&mut c, h, d, SEED, MATURITY);
        let r = c.st.contracts[&row].clone();
        assert!(r.covered && r.uncovered == 0, "key {d}: covered whole on S's seed: {r:?}");
        took += r.original;
        c.goto(c.st.epoch + MATURITY + 1);
        if c.st.contracts[&row].carried() {
            assert_eq!(c.st.contracts[&row].creditor, h, "key {d}: H's parked float carries it");
            carried += 1;
            c.goto(c.st.contracts[&row].maturity_epoch + 1);
        }
        assert_eq!((c.st.contracts[&row].status, c.st.contracts[&row].creditor), (ContractStatus::Expired, s));
        c.goto(c.st.epoch + (edet_kernel::constants::LEG_TERMS + 1) * MATURITY);
        assert_eq!(owed_back(&c, s), State::to_minor(SEED), "key {d}: the levy lent S its leg");
        assert_eq!(c.st.members[&h].levied, State::to_minor(SEED), "key {d}: from the honest holder's float");
        assert_eq!(c.st.seed_floor(s), State::to_minor(SEED), "key {d}: the leg owes, so S's room is held");

        sell(&mut c, s, h, SEED, 0);
        delivered += State::to_minor(SEED);
        assert_eq!(owed_back(&c, s), 0, "key {d}: S's sale paid the levy back");
        assert_eq!(c.st.members[&s].pos, 0, "key {d}: and S holds nothing of it");
        c.goto(c.st.epoch + 1);
        assert_eq!(c.st.members[&h].levied, 0, "key {d}: the holder has it back");
        assert_eq!(c.st.members[&h].pos, float, "key {d}: and is whole");
        assert_eq!(c.st.seed_floor(s), 0, "key {d}: the leg paid, S's room is back for the next key");
        assert_eq!(c.cap(d), 0.0, "key {d}: while the piece keeps the key's standing consumed");
    }
    assert_eq!(delivered, took, "what S delivered is what its keys took");
    assert_eq!(c.st.members[&h].pos, float, "and the honest holder ends where it began");
    assert!(carried > 0, "once the float is parked, it carries a key's purchase first");
}

/// **A seed member paying its keys' defaults at once from its balance
/// extracts nothing net.** Each round S's own key takes goods from an honest
/// seller on S's seed and never pays, and S sells the honest holder H as much,
/// so that S holds that balance when the key defaults and pays its whole share
/// from it. The room is back at once (`State::lifted`): a fresh key draws the
/// whole seed the next round, while every key before it keeps its standing
/// consumed by its piece. Or the same key draws again, once S nets the piece in
/// kind, nothing delivered, which a share S paid itself allows. Over three
/// rounds either way, what the keys took is what S delivered to earn the
/// balances it paid with, the honest members hold between them what they held
/// before, S holds nothing and owes nothing, and nothing is levied: the seed
/// covers honest sellers once at a moment, and S's goods pay for every round.
///
/// Mutation that bites: write no leg where the balance pays the share whole
/// (`loss::substitution_leg` returning `None`, so no pair is kept); after the
/// first round S's seed is floored at the whole of the first key's piece, and
/// covers nothing for the next.
#[test]
fn a_seed_member_paying_its_keys_defaults_from_its_balance_extracts_nothing_net() {
    let (s, w, b, h) = (0u64, 1u64, 2u64, 3u64);
    for same_key in [false, true] {
        let mut c = Chain::founded_with(&[SEED, 400_000.0], 9);
        // B's debt for the float falls due after the three rounds.
        c.st.params.cover_horizon = 1000.0;
        c.back(w, b, 100_000.0);
        sell(&mut c, h, b, 100_000.0, 900);
        let honest = |c: &Chain| -> u64 { [h, 7, 8, 9].iter().map(|m| c.st.members[m].pos).sum() };
        let before = honest(&c);
        let (mut took, mut delivered) = (0u64, 0u64);
        for round in 0..3u64 {
            let (d, x) = (if same_key { 4 } else { 4 + round }, 7 + round);
            if !same_key || round == 0 {
                c.back(s, d, SEED);
            }
            let cap = c.cap(d).floor();
            assert!(cap > 0.0, "same key {same_key}, round {round}: the key has standing on S's seed");
            let row = sell(&mut c, x, d, cap, MATURITY);
            let r = c.st.contracts[&row].clone();
            assert!(r.covered && r.uncovered == 0, "same key {same_key}, round {round}: covered whole: {r:?}");
            took += r.original;
            if !same_key {
                assert_eq!(r.original, State::to_minor(SEED), "round {round}: the whole seed, again");
            }
            sell(&mut c, s, h, State::from_minor(r.original), 0);
            delivered += r.original;
            assert_eq!(c.st.members[&s].pos, r.original, "S holds what it was paid for its goods");
            c.goto(c.st.epoch + MATURITY + 1);
            let piece = c.st.contracts[&row].clone();
            assert_eq!((piece.status, piece.creditor), (ContractStatus::Expired, s), "round {round}: subrogated");
            assert_eq!(c.st.members[&s].pos, 0, "round {round}: S paid its whole share from that balance");
            assert_eq!(legs(&c, s), 0.0, "round {round}: and owes no leg");
            assert_eq!(c.st.seed_floor(s), 0, "round {round}: so the seed is floored at nothing for it");
            assert_eq!(room(&c, s), State::to_minor(SEED), "round {round}: and covers the whole seed again");
            assert_eq!(c.cap(d), 0.0, "round {round}: while the piece keeps the key's standing consumed");
            if same_key {
                c.ok(repay_tx(&c.st, row, State::from_minor(piece.outstanding)), &[key(d as usize), key(s as usize)]);
                assert_eq!(c.st.contracts[&row].status, ContractStatus::Cured, "round {round}: netted in kind");
            }
        }
        assert_eq!(delivered, took, "same key {same_key}: what S delivered is what its keys took");
        assert_eq!(honest(&c), before, "same key {same_key}: the honest members hold what they held");
        assert_eq!((c.st.members[&s].pos, c.st.members[&s].debt_out), (0, 0), "S holds and owes nothing");
        assert_eq!(c.st.recovered, 0, "and nothing reached the reserve");
    }
}

// ------------------------------------------- a cure pays the leg it answers --

/// A community with the levy on, as every real chain runs: the negative debt
/// honest holders keep is what lends a leg left standing when it falls due.
fn levied(seeds: &[f64], members: usize) -> Chain {
    let mut c = Chain::founded_with(seeds, members);
    c.st.params.lapse = true;
    c
}

/// Sell `amount` from `seller` to `buyer` at `term`; the row's id.
fn sell(c: &mut Chain, seller: MemberId, buyer: MemberId, amount: f64, term: u64) -> ContractId {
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

/// What the levy has taken from every holder, and not given back.
fn taken(c: &Chain) -> u64 {
    c.st.members.values().map(|m| m.levied).sum()
}

/// A seed member S whose own key D defaults on 800 covered on S's seed, with
/// an honest holder H of negative debt. With `earlier`, S first buys 800
/// from its accomplice A on an IOU, due before the leg the default writes.
/// Then X, the seller D defaulted on, buys 800 of goods from D with the
/// negative debt D's purchase paid it: the cure by payment. Returns the chain
/// and the ids `(s, a, h, d)`.
fn cured_with(earlier: bool) -> (Chain, [MemberId; 4]) {
    let (s, u, d, a, x, b, h) = (0u64, 1u64, 2u64, 3u64, 4u64, 5u64, 6u64);
    let mut c = levied(&[SEED, SEED], 5);
    c.back(s, d, 1000.0);
    c.goto(100);
    // Bought now, H's float is short of its stamp when D defaults, so nothing
    // parked carries D's purchase (`sale::carry`).
    c.back(u, b, 2000.0);
    sell(&mut c, h, b, 2000.0, 365);
    if earlier {
        let iou = sell(&mut c, a, s, 800.0, MATURITY);
        assert!(!c.st.contracts[&iou].covered, "S has no capacity of its own: an IOU");
    }
    c.goto(101);
    let row = sell(&mut c, x, d, 800.0, MATURITY);
    assert!(c.st.contracts[&row].covered && c.st.contracts[&row].uncovered == 0, "covered on S's seed");
    c.goto(132);
    let piece = c.st.contracts[&row].clone();
    assert_eq!((piece.status, piece.creditor), (ContractStatus::Expired, s), "subrogated to S");
    assert_eq!(legs(&c, s), 800.0, "S held no negative debt, so it owes the whole leg");
    assert_eq!(edet_state::in_kind_part(&c.st, &piece), 0, "nothing of the piece nets in kind");
    sell(&mut c, d, x, 800.0, 0);
    assert_eq!(c.st.contracts[&row].status, ContractStatus::Cured, "the cure paid the piece");
    (c, [s, a, h, d])
}

/// **A defaulter's cure pays the leg it answers before any earlier debt of
/// its seed member.** The piece and the leg are one loss, so the 800 the
/// defaulter pays on the piece reaches S and pays the leg, whatever else S
/// owes and whenever it falls due: here an IOU to an accomplice, due a day
/// before the leg. Walked earliest due first, the cure went to the
/// accomplice and the piece's hold came off S's seed while the leg stood
/// unpaid, to fall due and be lent from the honest holder's negative debt:
/// the defaulter's payment freeing the room and paying an accomplice, the
/// loss left on holders until S sold. Over time as well as at the moment:
/// the leg's term runs out and nothing is levied.
///
/// Mutation that bites: forward a piece's payment with no leg to pay first
/// (`Packet::leg` always `None` in `sale::receive`); the leg stands after the
/// cure and the levy takes 800 from the holder.
#[test]
fn a_defaulters_cure_pays_the_leg_before_any_earlier_debt_of_its_seed_member() {
    for earlier in [false, true] {
        let (mut c, [s, a, h, d]) = cured_with(earlier);
        assert_eq!(legs(&c, s), 0.0, "earlier IOU {earlier}: the cure paid the leg");
        assert_eq!(c.st.committed.get(&(s as usize)).copied().unwrap_or(0), 0, "and released S's seed arc");
        assert_eq!(c.st.members[&a].pos, 0, "earlier IOU {earlier}: nothing of the cure reached the accomplice");
        if earlier {
            assert_eq!(owed_to(&c, s, a), 800.0, "S's IOU stands, S's own debt to pay");
        }
        c.goto(170);
        assert_eq!(taken(&c), 0, "earlier IOU {earlier}: the leg's term ran out and nothing was levied");
        assert_eq!(c.st.members[&h].pos, State::to_minor(2000.0), "the honest holder keeps every unit");
        assert!(
            c.st.contracts.values().all(|x| x.debtor != d || x.outstanding == 0),
            "and the defaulter owes nothing: it paid"
        );
    }
}

/// **An inviter cannot draw its capacity every term through a diverted
/// cure.** I invites N, whose first purchase of 500 is covered by I's
/// standing; I spends what it holds at the honest seller X, and buys 500 from
/// its accomplice A on an IOU, due before the leg. N defaults and the loss
/// lands on I; a holder buys 500 of goods from N, curing the piece. Three
/// rounds, three fresh invitees. Each cure pays I's leg, so nothing is ever
/// levied from the holders, and what I owes A stays I's own debt, which its
/// later receipts pay before it holds anything. H's float, parked past its
/// stamp, first carries each invitee's purchase a term, guarantee and all
/// (`sale::carry`), and the loss lands on I when it falls due again, as it
/// would have at its date. Walked earliest due first,
/// every cure went to A, every leg was levied from the honest holders —
/// 1,500 over the three rounds — and I's capacity was drawn again each round
/// on the same standing.
///
/// Mutation that bites: forward a piece's payment with no leg to pay first;
/// the first round's leg stands after the cure.
#[test]
fn an_inviter_cannot_draw_its_capacity_every_term_through_a_diverted_cure() {
    use common::stranger_key;
    let (u, i, a, x, b, h) = (0u64, 1u64, 2u64, 3u64, 4u64, 5u64);
    let mut c = levied(&[SEED], 5);
    c.back(u, b, 2000.0);
    sell(&mut c, h, b, 2000.0, 365);
    c.back(u, i, 2000.0);
    c.goto(100);
    let mut covered = 0u64;
    for round in 1..=3u8 {
        let e = c.st.epoch;
        let nk = stranger_key(round);
        let row = c.st.next_contract;
        c.ok(
            Tx::Sale {
                seller: Party::Member(i),
                buyer: Party::Key(nk),
                amount: 500.0,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            &[nk, key(i as usize)],
        );
        let n = c.st.key_index[&nk];
        let r = c.st.contracts[&row].clone();
        let got = r.covered_part();
        if round == 1 {
            assert!(r.covered && r.guarantor == Some(i), "covered on I's guarantee: {r:?}");
        }
        if got == 0 {
            continue;
        }
        covered += got;
        let held = c.st.members[&i].pos;
        if held > 0 {
            sell(&mut c, x, i, State::from_minor(held), 0);
        }
        c.goto(e + 1);
        sell(&mut c, a, i, 500.0, MATURITY);
        c.goto(e + MATURITY + 1);
        if c.st.contracts[&row].carried() {
            assert_eq!(c.st.contracts[&row].guarantor, Some(i), "round {round}: carried with its guarantee");
            c.goto(c.st.contracts[&row].maturity_epoch + 1);
        }
        assert_eq!(c.st.contracts[&row].status, ContractStatus::Expired, "round {round}: N defaulted");
        let defaulted = c.st.epoch;
        assert_eq!(legs(&c, i), State::from_minor(got), "round {round}: I owes the leg");
        let holder = if c.st.members[&x].pos >= got { x } else { h };
        c.ok(
            Tx::Sale {
                seller: Party::Member(n),
                buyer: Party::Member(holder),
                amount: State::from_minor(got),
                maturity_epochs: 0,
                arb: None,
                offline: None,
            },
            &[nk, key(holder as usize)],
        );
        assert_eq!(c.st.contracts[&row].status, ContractStatus::Cured, "round {round}: the piece is paid");
        assert_eq!(legs(&c, i), 0.0, "round {round}: and its leg with it");
        c.goto(defaulted + MATURITY + 1);
        assert_eq!(taken(&c), 0, "round {round}: nothing was ever levied from the holders");
    }
    assert!(covered > 0, "the fixture covered at least one invitation");
}

/// **A ring through a piece pays the piece and its leg by the real receipt
/// alone.** S's own key D buys 1,000 from X covered on S's seed; S buys 1,000
/// from D on an IOU, nothing delivered; D defaults, and S holds the piece
/// beside a leg of 1,000 and owes D the IOU. A buyer pays D 1.00. D's receipt
/// pays the piece, the piece's payment reaches S and pays the leg, and the
/// walk ends there: the piece and the leg each 1.00 lower, the IOU untouched,
/// S's seed arc released by exactly 1.00. Gone round the ring instead, the
/// one unit lapped the piece and the IOU to dust, freed S's whole seed arc,
/// and left the leg to the levy on honest holders, which found no claim to
/// take: 1,000 levied for a cure that delivered 1.00. When the leg falls due
/// the levy lends what stands of it, S owes it back, and the piece keeps S's
/// arc held.
///
/// Mutation that bites: forward a piece's payment with no leg to pay first;
/// the unit goes round the ring and cures the piece below its leg.
#[test]
fn a_ring_through_a_piece_pays_the_piece_and_its_leg_by_the_real_receipt_alone() {
    let (s, u, d, x, y, b) = (0u64, 1u64, 2u64, 3u64, 4u64, 5u64);
    let mut c = levied(&[SEED, SEED], 4);
    c.back(s, d, 1000.0);
    c.back(u, y, 100.0);
    c.back(u, b, 100.0);
    sell(&mut c, y, b, 100.0, 365);
    let row = sell(&mut c, x, d, 1000.0, MATURITY);
    assert!(c.st.contracts[&row].covered);
    let iou = sell(&mut c, d, s, 1000.0, MATURITY);
    assert!(!c.st.contracts[&iou].covered, "S buys from its key on an IOU");
    c.goto(MATURITY + 1);
    assert_eq!(c.st.contracts[&row].creditor, s);
    assert_eq!(legs(&c, s), 1000.0);
    assert_eq!(c.st.contracts[&iou].outstanding, State::to_minor(1000.0), "the boundary netted no ring through it");
    sell(&mut c, d, y, 1.0, 0);
    let (piece, owed) = (c.st.contracts[&row].clone(), c.st.contracts[&iou].clone());
    assert_eq!(piece.outstanding, State::to_minor(999.0), "the piece is paid by the receipt and no more");
    assert_eq!(legs(&c, s), 999.0, "and its leg by as much");
    assert_eq!(owed.outstanding, State::to_minor(1000.0), "the IOU is untouched");
    assert_eq!(c.st.committed[&(s as usize)], State::to_minor(999.0), "S's arc is released by exactly what was paid");
    assert_eq!(c.st.members[&d].pos, 0, "nothing came back to D to hold");
    c.goto((2 + edet_kernel::constants::LEG_TERMS) * MATURITY + 1);
    assert_eq!(legs(&c, s), 0.0, "the levy lent the leg over the term after it fell due");
    assert_eq!(owed_back(&c, s), State::to_minor(999.0), "and S owes it back");
    assert_eq!(c.st.contracts[&row].outstanding, State::to_minor(999.0), "D still owes S the piece");
    assert_eq!(c.st.committed[&(s as usize)], State::to_minor(999.0), "which keeps S's arc held while the leg owes");
}

/// A community founded on the stakes named: seed members and accounts as
/// `Chain::founded_with`, each stake written at genesis.
fn founded_on(seeds: &[f64], m: usize, stakes: &[(MemberId, MemberId, u64)]) -> Chain {
    let mut st = State::default();
    for (i, &s) in seeds.iter().enumerate() {
        st.add_seed_member(vec![key(i)], s).expect("founding seed member");
    }
    for i in seeds.len()..seeds.len() + m {
        st.new_account(vec![key(i)]);
    }
    st.params.lapse = false;
    st.params.stake_fraction = 1.0;
    for &(c, d, w) in stakes {
        st.edges.insert((c as usize, d as usize), w);
    }
    Chain(common::Driver::new(st))
}

/// What `seed_member`'s legs are, as `(leg outstanding, the piece's debtor)`.
fn legs_of(c: &Chain, seed_member: MemberId) -> Vec<(u64, MemberId)> {
    c.st.members[&seed_member]
        .legs
        .iter()
        .map(|&(leg, piece)| (c.st.contracts[&leg].outstanding, c.st.contracts[&piece].debtor))
        .collect()
}

/// **A pooled default lands on the seed arc its booking drew, whatever has
/// rerouted the pool since.** Seed members V and S at 100.00 each; S backs D
/// and A, V backs X, X backs D. D buys 100.00 on the pool, drawn on S. In the
/// treatment S's accomplice A then buys 100.00: the forward residual cannot
/// carry it, so the pool reverses S → D and routes D's draw V → X → D, and A
/// draws S → A; A pays it back at once. The sweep marks D's default: S steps
/// in for all its arc still carries to D — the whole of it where the arc held
/// D's draw, and in the treatment the arc as decay left it while the reroute
/// held nothing on it — and V for what that decay took, under a tenth, never
/// for the claim. Pinned off the pool as it stood that day, the treatment's
/// loss landed on V whole: a seed member with an accomplice moving its
/// defaulter's loss onto a peer at no net cost.
///
/// Mutation that bites: hold the withdrawn routes without the re-take in
/// `state::pinned` (the pin as the pool stood); the treatment's leg is V's,
/// all 100.00.
#[test]
fn a_pooled_default_lands_on_the_seed_its_booking_drew_whatever_reroutes_the_pool_since() {
    let (v, s, d, a, x, y) = (0u64, 1u64, 2u64, 3u64, 4u64, 5u64);
    for accomplice in [false, true] {
        let stakes = [(s, d, 10_000), (s, a, 10_000), (v, x, 10_000), (x, d, 10_000)];
        let mut c = founded_on(&[100.0, 100.0], 4, &stakes);
        let row = sell(&mut c, y, d, 100.0, MATURITY);
        let r = c.st.contracts[&row].clone();
        assert_eq!((r.pooled, r.sources.clone()), (10_000, vec![(s as usize, 10_000)]), "drawn on S: {r:?}");
        assert_eq!(c.st.hold_of(&r).seed, vec![(s as usize, 10_000)]);
        if accomplice {
            let theirs = sell(&mut c, y, a, 100.0, MATURITY);
            let t = c.st.contracts[&theirs].clone();
            assert_eq!((t.pooled, t.covered), (10_000, true), "the accomplice is covered by a reroute");
            assert_eq!(c.st.pool_reserved.get(&(s as usize, d as usize)), None, "which moved D off S's arc");
            assert_eq!(
                c.st.hold_of(&c.st.contracts[&row]).seed,
                vec![(v as usize, 10_000)],
                "while A's claim stands, S's seed is A's, and D's would be V's"
            );
            c.ok(
                Tx::Sale {
                    seller: Party::Member(a),
                    buyer: Party::Member(y),
                    amount: 100.0,
                    maturity_epochs: 0,
                    arb: None,
                    offline: None,
                },
                &[key(a as usize), key(y as usize)],
            );
            assert_eq!(c.st.members[&a].debt_out, 0, "A paid it back");
            assert_eq!(c.st.hold_of(&c.st.contracts[&row]).seed, vec![(s as usize, 10_000)], "and D's is S's again");
        }
        c.goto(r.maturity_epoch + 1);
        assert_eq!(c.st.contracts[&row].status, ContractStatus::Expired, "D defaulted");
        // What S's arc reaches D with, read after the sweep: the pin holds
        // it, so the boundary's decay is all it has taken.
        let reach = c.st.edges[&(s as usize, d as usize)];
        if accomplice {
            assert!(reach < 10_000 && reach > 9_000, "the arc decayed while the reroute held nothing on it: {reach}");
            assert_eq!(legs_of(&c, s), vec![(reach, d)], "S steps in for all its arc carries");
            assert_eq!(legs_of(&c, v), vec![(10_000 - reach, d)], "and V for what decay took from it, never the claim");
        } else {
            assert_eq!(reach, 10_000, "the arc held D's draw and was floored at it");
            assert_eq!(legs_of(&c, s), vec![(10_000, d)], "S steps in for the whole of it");
            assert_eq!(legs_of(&c, v), vec![], "and V for nothing");
        }
    }
}

/// **What a pin would name today is what the sweep pins, for every claim it
/// pins that day.** Seed members V and S each back C, C backs D and E; D buys
/// 100.00, drawn on V, then E, drawn on S. The view names V for D and S for E;
/// both default at one sweep, which pins them in contract order, and V steps
/// in for D and S for E. Read off the pool as it stood, the view named V for
/// both: the walk back from E took the lowest creditor of C, while the sweep,
/// pinning D first, left only S's route into E.
///
/// Mutation that bites: withdraw without the sources' preference in
/// `state::pinned` (the backward walk alone); the view names V for E.
#[test]
fn what_the_view_says_a_pin_would_name_is_what_the_sweep_pins() {
    let (v, s, cc, d, e, y) = (0u64, 1u64, 2u64, 3u64, 4u64, 5u64);
    let stakes = [(v, cc, 10_000), (s, cc, 10_000), (cc, d, 10_000), (cc, e, 10_000)];
    let mut c = founded_on(&[100.0, 100.0], 4, &stakes);
    let dr = sell(&mut c, y, d, 100.0, MATURITY);
    let er = sell(&mut c, y, e, 100.0, MATURITY);
    let view = |c: &Chain, row: ContractId| c.st.hold_of(&c.st.contracts[&row]).seed;
    assert_eq!(view(&c, dr), vec![(v as usize, 10_000)], "the view names V for D");
    assert_eq!(view(&c, er), vec![(s as usize, 10_000)], "and S for E");
    c.goto(c.st.contracts[&dr].maturity_epoch + 1);
    assert_eq!(legs_of(&c, v), vec![(10_000, d)], "V steps in for D");
    assert_eq!(legs_of(&c, s), vec![(10_000, e)], "and S for E, as the view said");
}

/// **A pooled claim's record of who stands behind it is held to its draw.**
/// D's purchase draws 100.00 on the pool and records S as the seed arc its
/// booking drew. A record moved off the draw — a unit more, a seed arc named
/// twice, a record on a row that draws nothing — is refused by the definition
/// and by the delta behind a warm cache alike: the pin reads it first, so a
/// record that drifted would move a loss as surely as a reroute did.
///
/// Mutation that bites: drop the sources clause from `invariants::pooled_row`;
/// every corruption audits clean.
#[test]
fn a_pooled_claims_record_of_its_sources_is_held_to_its_draw() {
    use edet_state::invariants::{audit, audit_with_cache, AuditCache};
    let (s, d, y) = (1u64, 2u64, 5u64);
    let mut c = founded_on(&[100.0, 100.0], 4, &[(s, d, 10_000)]);
    let row = sell(&mut c, y, d, 100.0, MATURITY);
    let plain = sell(&mut c, y, 3, 10.0, MATURITY);
    assert_eq!(c.st.contracts[&row].sources, vec![(s as usize, 10_000)]);
    assert!(!c.st.contracts[&plain].covered, "an IOU drawing nothing");
    let mut warm_st = c.st.clone();
    let mut warm = AuditCache::default();
    audit_with_cache(&mut warm_st, &mut warm).expect("legal");
    type Corrupt = Box<dyn Fn(&mut State)>;
    let cases: Vec<(&str, Corrupt)> = vec![
        ("a unit more", Box::new(move |st| st.contracts.get_mut(&row).unwrap().sources[0].1 += 1)),
        (
            "a seed arc named twice",
            Box::new(move |st| {
                let r = st.contracts.get_mut(&row).unwrap();
                r.sources = vec![(s as usize, 5_000), (s as usize, 5_000)];
            }),
        ),
        (
            "a record on a row that draws nothing",
            Box::new(move |st| st.contracts.get_mut(&plain).unwrap().sources = vec![(1, 1)]),
        ),
    ];
    for (what, corrupt) in cases {
        let (mut st, mut cache) = (warm_st.clone(), warm.clone());
        corrupt(&mut st);
        assert!(audit(&st).is_err(), "{what}: refused by the definition");
        assert!(audit_with_cache(&mut st, &mut cache).is_err(), "{what}: and by the delta");
    }
}
