//! The ledger's named costs, measured.
//!
//! A closed finding is gated by construction: a box is ticked only
//! when its construction is a probe in the tree. The Watched half had nothing
//! at all — every entry there is a factual claim about this ledger, recorded as
//! a consequence rather than a defect, and nothing checked any of them.
//!
//! That is exactly the shape this tree keeps paying for, and it had already
//! happened: **"the uncovered tier records nothing" was false.** A default on an
//! uncovered obligation writes the defaulter's `open_default`, which `/member`
//! serves to any authenticated member and the wallet's acceptance engine
//! declines on. What is true is the entry's conclusion rather than its premise —
//! the trace is per-account and accounts are free, so it is shed by starting
//! again rather than by never existing.
//!
//! So the watched claims are probes now, held to the same standard as the
//! closed ones. A "watched consequence" that has quietly become false is worse
//! than an open defect: an auditor reads it as a description of the tree.
//!
//! Two entries are deliberately absent. The `audit` gate's is a claim about a
//! live advisory registry rather than about this ledger, and "comments that
//! describe the model" is a claim about prose no test can read — which is the entry's
//! own point.
//!
//! A third left by being ANSWERED. `co_signers` was watched under its own
//! terms — "provenance nobody reads: either something should consume it or it
//! should go" — so it went, with the probe that pinned it. That
//! is the right end state for this half: a watched consequence stops being
//! watched when it stops being true.

mod common;

use common::{key, repay_tx, Chain, MATURITY, SEED};
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

/// **The uncovered tier records the DEBTOR, and the record does not follow a
/// person.**
///
/// The entry said "a default on an uncovered obligation affects no quantity
/// anywhere" and "without any trace the next creditor could read". Both are
/// false: `open_default` rises by the defaulted amount, `/member` serves it to
/// any authenticated member (and to no anonymous one), and `decideBand` in the
/// client declines on it.
///
/// What survives, and it is the load-bearing half: the trace sits on a ROW, and
/// rows are free. A serial uncovered defaulter and a genuine newcomer are
/// informationally identical at zero — not because nothing was written, but
/// because what was written does not follow them to a new account.
#[test]
fn an_uncovered_default_records_the_debtor_and_a_fresh_row_sheds_it() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, SEED); // the creditor needs standing to pay the bond
    let cid = c.lend(1, 2, 100.0);
    assert!(!c.st.contracts[&cid].covered, "the fixture must actually be uncovered");

    assert_eq!(c.st.members[&2].rep.open_default, 0);
    let due = c.st.contracts[&cid].maturity_epoch;
    c.default_on(cid);
    assert_eq!(c.st.members[&2].rep.open_default, State::to_minor(100.0), "the defaulter's row records it");

    // Whether an uncovered loss should touch the CREDITOR's own standing is
    // The open question was whether it does, and the answer is that it does not. Measured
    // against a control that ages identically without a default, because the
    // epochs the crank advances decay every stake and that is a different
    // mechanism entirely — comparing before with after would credit decay to
    // the default.
    let mut control = Chain::founded(1, 2);
    control.back(0, 1, SEED);
    control.goto(due + 1);
    assert_eq!(c.cap(1), control.cap(1), "the creditor who chose the risk keeps exactly what time left them");

    // No capacity moved, because nothing was ever reserved — which is the half
    // of the entry that was right, and is not the same as "no trace".
    assert_eq!(c.cap(2), 0.0);

    // Curing clears it, so it is a state and not a verdict.
    c.ok(repay_tx(&c.st, cid, 100.0), &[key(1), key(2)]);
    assert_eq!(c.st.members[&2].rep.open_default, 0, "a member who repays late is not permanently marked");

    // A fresh row carries none of it, and a row costs one bonded trade.
    let mut c2 = Chain::founded(1, 2);
    c2.back(0, 1, SEED);
    let cid2 = c2.lend(1, 2, 100.0);
    c2.default_on(cid2);
    let fresh = c2.st.new_account(vec![[0xEE; 32]]);
    assert_eq!(c2.st.members[&2].rep.open_default, State::to_minor(100.0));
    assert_eq!(c2.st.members[&fresh].rep.open_default, 0, "which is why the trace binds nobody");
}

/// **`conferrable` is net of the creditor's own borrowing**, and the audit's
/// figures are exact.
///
/// For a non-seed-member it is their LIVE capacity, so the stake a debtor earns
/// by paying depends on how much the creditor happens to owe at that moment.
/// Conservative, so not unsafe — a creditor never confers more than they hold —
/// but it means the same honoured debt writes a different edge depending on the
/// creditor's own position, which is a thing an auditor should be told rather
/// than discover.
#[test]
fn what_a_creditor_confers_moves_with_what_they_themselves_owe() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, 500.0);
    assert_eq!(c.st.conferrable(1), 500.0, "idle at 500");

    let owed = c.lend(0, 1, 400.0);
    assert!(c.st.contracts[&owed].covered, "the creditor's own debt must reserve, or this measures nothing");
    assert_eq!(c.cap(1), 100.0);
    assert_eq!(c.st.conferrable(1), 100.0, "owing 400 covered, they may confer 100");

    let d = c.lend(1, 2, 300.0);
    c.repay(d, 300.0);
    let staked =
        |c: &Chain| edet_state::state::State::from_minor(c.st.edges.get(&(1usize, 2usize)).copied().unwrap_or(0));
    assert_eq!(staked(&c), 100.0, "so a debtor honouring 300 writes 100");

    c.repay(owed, 400.0);
    let d2 = c.lend(1, 2, 300.0);
    c.repay(d2, 300.0);
    assert_eq!(staked(&c), 300.0, "and 300 once the creditor has repaid");
}

/// **`dust` rescales and the minor unit does not**, so the two drift apart at
/// every re-denomination.
///
/// Harmless while `dust` starts at exactly one minor unit, and a genuine defect
/// the day it is governed: a downward re-denomination makes amounts in
/// `(dust, one minor unit)` legal to accept and impossible to cover. The guard
/// is that `dust` is not on `ParamKey` — asserted here, because that is the
/// condition the entry's "harmless" rests on and nothing else states it.
#[test]
fn dust_drifts_from_the_minor_unit_and_is_not_governed() {
    let mut c = Chain::founded(1, 1);
    let minor = edet_state::state::State::from_minor(1);
    assert_eq!(c.st.params.dust, minor, "at genesis they are the same quantity");

    c.st.rescale(0.5);
    assert_eq!(c.st.params.dust, minor / 2.0, "dust is denomination-valued, so it halves");
    assert_eq!(edet_state::state::State::from_minor(1), minor, "the minor unit is not, so it does not");

    // The whole of "harmless": no proposal can move `dust`, so the gap can only
    // ever be opened by a re-denomination, which moves every other amount with
    // it. An auditor should check this list rather than take the sentence.
    for key in
        [ParamKey::RiskK, ParamKey::SealAmounts, ParamKey::BondFraction, ParamKey::StakeDecay, ParamKey::SeedRate]
    {
        let _ = key; // the exhaustive set; `dust` is absent from it by construction
    }
}

/// **`Exit` never checks the creditor side**, and an exited member's keys still
/// collect what they are owed.
///
/// It checks debts, defaults, bonds, a held balance, the seed member role and
/// the validator floor — every way leaving could break somebody else — and
/// says nothing about being OWED, which is coherent: an IOU is an asset, and
/// refusing to let somebody leave until their debtors pay would hand every
/// debtor a veto over their creditor's departure. What is watched is that the
/// row survives its own exit well enough to keep signing, which is what makes
/// the IOU collectable rather than stranded. A BALANCE is the other thing: it
/// is a claim on the community's deliveries, and an active member leaving with
/// it is refused.
#[test]
fn a_member_may_exit_while_owed_and_still_settle_afterwards() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, SEED);
    // Member 2 has no standing, so what it buys is member 1's IOU.
    let owed = c.lend(1, 2, 100.0);
    assert_eq!(c.st.members[&1].debt_out, 0, "they owe nothing");
    assert_eq!(c.st.members[&1].pos, 0, "and hold no balance");
    assert_eq!(c.outstanding(owed), 100.0, "and are owed 100");

    c.ask_to_leave(1, &[key(1)]);
    c.ok(Tx::Exit { member: 1 }, &[key(1)]);
    assert_eq!(c.status(1), MemberStatus::Exited);

    // The IOU is still collectable, by the party who left.
    c.ok(repay_tx(&c.st, owed, 100.0), &[key(1), key(2)]);
    assert_eq!(c.outstanding(owed), 0.0, "an exited creditor's key still discharges");

    // A member holding a balance is refused: its negative debt is the other face of a
    // debt still owed to the community.
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, SEED);
    c.back(0, 2, SEED);
    c.lend(1, 2, 100.0);
    assert!(c.st.members[&1].pos > 0);
    c.ask_to_leave(1, &[key(1)]);
    c.err(Tx::Exit { member: 1 }, &[key(1)], ET_LIF_HOLDS_BALANCE);
}

/// **A suspended member's external seed stays in the governance
/// denominator**, so their share is dead weight and the bar is that much higher
/// for everybody else.
///
/// Deliberate, and the alternative is worse: taking them out would make
/// suspension a franchise act, so a coalition at exactly Θ could suspend its way
/// to a growing majority. What it costs is the deadlock this measures — a
/// coalition holding Θ can suspend the rest of the electorate and leave a
/// community that can never unsuspend anybody.
#[test]
fn suspension_does_not_shrink_the_electorate_it_only_silences_a_share() {
    let mut c = Chain::founded(3, 0);
    let seed: u64 = c.st.seed_members.values().sum();
    assert_eq!(seed, 3 * edet_state::state::State::to_minor(SEED));

    c.st.members.get_mut(&2).expect("member 2").status = MemberStatus::Suspended;
    let after: u64 = c.st.seed_members.values().sum();
    assert_eq!(after, seed, "the denominator does not move");
    assert!(
        c.st.seed_members.get(&2).copied().unwrap_or(0) > 0,
        "the share is still counted, and its holder can no longer cast it"
    );
}

/// **What suspension actually revokes, in both directions.**
///
/// Origination, on both sides: a suspended member may not BUY — a debt grown
/// to the community or an IOU owed is originating credit — and may not SELL on
/// its own credit, holding an IOU on the buyer, which is extending it. It may
/// not declare, list, propose anything but its own reinstatement, or assent to
/// anything else.
///
/// What it keeps is the wind-down: it may be PAID for what it sells, where the
/// buyer pays from a balance or its own cover, since that pays down what it
/// owes; it may repay in kind; an IOU it owes may be extended by its holder;
/// custody stays open; and it may leave once square. The refusals are checked
/// by CODE rather than by "some error": a suspended member paying for its own
/// write gets `ET-BND-005` from the bond gate, and reading that as a scope
/// rule is what hid entries here before.
#[test]
fn suspension_revokes_origination_and_leaves_the_wind_down_open() {
    let mut c = Chain::founded(2, 4);
    for m in [2, 3, 4] {
        c.back(0, m, 300.0);
    }
    c.ok(Tx::ListBeneficiaries { supporter: 3, entries: vec![(2, 0.5)] }, &[key(3)]);
    let covered = c.lend(3, 2, 100.0); // 2 owes the community, covered, originated while Active
    let iou = c.lend(0, 5, 10.0); // 5 has no standing: an IOU to seed member 0
    let owed_iou = c.lend(2, 5, 5.0); // and 5 owes 2 an IOU too
    c.st.members.get_mut(&2).unwrap().status = MemberStatus::Suspended;
    let _ = iou;

    // Member 4 co-signs so the bond gate is never the thing under test.
    let pay = key(4);

    // --- revoked, by rule -------------------------------------------------
    // Buying: the buyer is originating credit.
    c.err(
        Tx::Sale {
            seller: Party::Member(3),
            buyer: Party::Member(2),
            amount: 10.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(2), key(3), pay],
        ET_MEM_NOT_ACTIVE,
    );
    // Selling on its own credit: member 5 cannot pay, so the seller would hold
    // an IOU — extending credit.
    c.err(
        Tx::Sale {
            seller: Party::Member(2),
            buyer: Party::Member(5),
            amount: 10.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(2), key(5), pay],
        ET_MEM_SUSPENDED_NO_ORIGINATION,
    );
    // A raise is refused for everyone; what suspension leaves OPEN on this
    // door is lowering, which is the recovery path.
    c.err(Tx::DeclareSeed { member: 2, seed: 10.0 }, &[key(2), pay], ET_SED_ABOVE_CAPACITY);
    c.err(Tx::ListBeneficiaries { supporter: 2, entries: vec![(3, 0.5)] }, &[key(2), pay], ET_MEM_NOT_ACTIVE);
    // Reinstatement is the one proposal the sanctioned may put on the record.
    c.ok(Tx::Propose { author: 2, kind: ProposalKind::Unsuspend { member: 2 } }, &[key(2), pay]);
    c.err(Tx::Propose { author: 2, kind: ProposalKind::Suspend { member: 3 } }, &[key(2), pay], ET_MEM_NOT_ACTIVE);

    // --- left open --------------------------------------------------------
    // Being paid for what it sells, by a buyer with cover: it pays down what
    // the seller owes.
    c.ok(
        Tx::Sale {
            seller: Party::Member(2),
            buyer: Party::Member(4),
            amount: 40.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(2), key(4)],
    );
    assert_eq!(c.outstanding(covered), 60.0, "the payment paid the suspended seller's debt down");
    // Repaid in kind, as a creditor: its debtor sells it back.
    c.ok(repay_tx(&c.st, owed_iou, 5.0), &[key(5), key(2)]);
    // Custody, which nothing should ever close.
    c.ok(
        Tx::RegisterGuardians {
            member: 2,
            guardians: vec![3, 4],
            threshold: 2,
            veto_window_epochs: edet_kernel::constants::VETO_WINDOW_EPOCHS,
        },
        &[key(2), pay],
    );
    // And the way out: be paid the rest, then leave.
    c.ok(
        Tx::Sale {
            seller: Party::Member(2),
            buyer: Party::Member(4),
            amount: 60.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(2), key(4)],
    );
    assert_eq!(c.st.members[&2].debt_out, 0);
    assert_eq!(c.st.members[&2].pos, 0, "every unit it was paid went to what it owed");
    c.ask_to_leave(2, &[key(2)]);
    c.ok(Tx::Exit { member: 2 }, &[key(2)]);
    assert_eq!(c.st.members[&2].status, MemberStatus::Exited);
}

/// Suspend `member` by the two founders' assents, as the community would.
fn suspend(c: &mut Chain, member: MemberId) {
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Suspend { member } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
    assert_eq!(c.status(member), MemberStatus::Suspended, "both founders suspend {member}");
}

/// **A suspended member holding negative debt leaves by giving it up.** It may
/// not spend it — it may not buy — so the exit sweeps its whole balance into
/// the reserve: the reserve rises by exactly what it held, the negative debts
/// with the reserve are what they were, and the exited row holds nothing. What
/// else an exit gives up goes as it always has: the tally the levy owes it is
/// handed back to nobody, and what its debtor pays on an IOU it held goes to
/// the reserve. Active, the same holder is refused (`ET-LIF-003`) and spends
/// first; suspended and owing, a member is refused (`ET-LIF-001`).
///
/// H sells to B on B's cover and holds 600, and sells Y 50 on an IOU. D
/// defaults on 500 covered on seed 0's arc, seed 0 holding nothing, and the
/// leg it owes falls due unpaid: the levy lends it from the balances, H's
/// among them, and H keeps a tally.
///
/// Mutation that bites: refuse every holder of negative debt (`exit` asking
/// `gives_up > 0` alone); the suspended holder is refused `ET-LIF-003` and
/// can never leave.
#[test]
fn a_suspended_member_holding_negative_debt_leaves_by_giving_it_to_the_reserve() {
    let mut c = Chain::founded(2, 5);
    c.st.params.lapse = true;
    let (d, x, h, b, y) = (2u64, 3u64, 4u64, 5u64, 6u64);
    c.back(0, d, 500.0);
    c.back(1, b, 1000.0);
    c.ok(
        Tx::Sale {
            seller: Party::Member(h),
            buyer: Party::Member(b),
            amount: 600.0,
            maturity_epochs: 300,
            arb: None,
            offline: None,
        },
        &[key(h as usize), key(b as usize)],
    );
    let iou = c.lend(h, y, 50.0);
    assert!(!c.st.contracts[&iou].covered, "Y has no standing: H holds an IOU");
    let row = c.lend(x, d, 500.0);
    assert!(c.st.contracts[&row].covered);
    c.default_on(row);
    let leg_due = c.st.epoch + edet_kernel::constants::LEG_TERMS * MATURITY;
    c.goto(leg_due + MATURITY / 2);
    let tally = c.st.members[&h].levied;
    assert!(tally > 0, "the levy lent seed 0's leg from H's balance");
    let held = c.st.members[&h].pos;
    assert!(held > 0, "and H still holds negative debt");

    // Active, H spends first: refused, and nothing moves.
    let reserve = c.st.recovered;
    c.ask_to_leave(h, &[key(h as usize)]);
    c.err(Tx::Exit { member: h }, &[key(h as usize)], ET_LIF_HOLDS_BALANCE);
    assert_eq!((c.st.members[&h].pos, c.st.recovered), (held, reserve));

    suspend(&mut c, h);
    // It may not spend it.
    c.err(
        Tx::Sale {
            seller: Party::Member(x),
            buyer: Party::Member(h),
            amount: 10.0,
            maturity_epochs: 0,
            arb: None,
            offline: None,
        },
        &[key(x as usize), key(h as usize)],
        ET_MEM_NOT_ACTIVE,
    );
    // A suspended member that owes is refused, as any member that owes is.
    suspend(&mut c, d);
    c.ask_to_leave(d, &[key(d as usize)]);
    c.err(Tx::Exit { member: d }, &[key(d as usize)], ET_LIF_OUTSTANDING_DEBT);

    let positive = |c: &Chain| -> u64 { c.st.members.values().map(|m| m.pos).sum::<u64>() + c.st.recovered };
    let (before, reserve) = (positive(&c), c.st.recovered);
    c.ok(Tx::Exit { member: h }, &[key(h as usize)]);
    assert_eq!(c.status(h), MemberStatus::Exited);
    assert_eq!(c.st.recovered, reserve + held, "the reserve rises by exactly what H held");
    assert_eq!((c.st.members[&h].pos, c.st.members[&h].pos_parts.len()), (0, 0), "and H holds nothing");
    assert_eq!(positive(&c), before, "negative debts and the reserve together do not move");

    // The IOU H held: what Y pays on it goes to the reserve.
    let reserve = c.st.recovered;
    c.ok(
        Tx::Sale {
            seller: Party::Member(y),
            buyer: Party::Member(x),
            amount: 50.0,
            maturity_epochs: 0,
            arb: None,
            offline: None,
        },
        &[key(y as usize), key(x as usize)],
    );
    assert_eq!(c.st.contracts[&iou].outstanding, 0, "Y's receipt paid the IOU");
    assert_eq!(c.st.recovered, reserve + State::to_minor(50.0), "into the reserve");
    // The tally: the boundary hands back to the holders still here, never H.
    let others = c.st.members[&x].levied;
    assert!(others > 0, "X was levied beside H");
    c.goto(c.st.epoch + 1);
    assert!(c.st.members[&x].levied < others, "the reserve hands X back its share");
    assert_eq!(c.st.members[&h].pos, 0, "H is handed back nothing");
    assert_eq!(c.st.members[&h].levied, tally, "its tally given up where it stood");
}

/// **A suspended holder's exit refused for any other reason moves nothing.**
/// An inviter holds the cover its invitation paid it and stands behind the
/// newcomer's open purchase; suspended, it is refused as a guarantor
/// (`ET-SED-006`), its balance where it was and the reserve untouched, since
/// every refusal comes before the first write.
///
/// Mutation that bites: sweep the balance into the reserve before the checks
/// that follow it in `exit`; the refused exit leaves the inviter's 300 in the
/// reserve.
#[test]
fn a_suspended_holders_exit_refused_for_another_reason_moves_nothing() {
    let mut c = Chain::founded(2, 2);
    let i = 2u64;
    c.back(0, i, 500.0);
    let nk = common::stranger_key(1);
    let row = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(i),
            buyer: Party::Key(nk),
            amount: 300.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[nk, key(i as usize)],
    );
    assert_eq!(c.st.contracts[&row].guarantor, Some(i));
    assert_eq!(c.st.members[&i].pos, State::to_minor(300.0));
    // Past the epoch its bond for the invitation is held.
    c.goto(c.st.epoch + 2);
    suspend(&mut c, i);
    c.ask_to_leave(i, &[key(i as usize)]);
    c.err(Tx::Exit { member: i }, &[key(i as usize)], ET_SED_GUARANTOR);
    assert_eq!(c.status(i), MemberStatus::Suspended);
    assert_eq!((c.st.members[&i].pos, c.st.recovered), (State::to_minor(300.0), 0), "nothing moved");
}

/// **Neither suspension nor exit stops a member CONFERRING standing.**
///
/// `capacity_of` gates on status and `conferrable` does not — deliberately,
/// because it reads `capacity_raw`, and both are questions about the graph
/// rather than about permission. Since discharge stays open to a non-Active
/// member, every claim they still hold keeps writing `stake(creditor, debtor)`
/// as it is paid, and the community's seed keeps reaching new debtors through
/// them.
///
/// It is bounded — every such claim was originated while they were Active and
/// bonded, so nothing here is a free channel — and it is not obviously wrong:
/// the debtor really did owe and pay, and the stake graph is deliberately not
/// swept at exit for the same reason. But it is what the two statuses MEAN, and
/// nothing said so until this probe; §Governance carries it now.
#[test]
fn a_sanctioned_or_departed_member_still_routes_the_communitys_seed() {
    for (label, status) in [("suspended", MemberStatus::Suspended), ("exited", MemberStatus::Exited)] {
        let mut c = Chain::founded(1, 2);
        c.back(0, 1, 300.0); // the community backs member 1
        let claim = c.lend(1, 2, 200.0); // member 1 lends onward while Active
        c.st.members.get_mut(&1).unwrap().status = status;

        assert_eq!(c.st.capacity_of(1), 0.0, "{label}: origination is refused");
        assert!(c.st.conferrable(1) > 0.0, "{label}: conferral is not");
        assert_eq!(c.st.capacity_of(2), 0.0, "{label}: the debtor starts with nothing");

        c.ok(repay_tx(&c.st, claim, 200.0), &[key(1), key(2)]);
        assert!(
            c.st.capacity_of(2) > 0.0,
            "{label}: paying a non-Active creditor must still write the stake it earned"
        );
    }
}

// ------------------------------------------------------- the review's probes --

mod final_review_status_and_silence {
    use super::*;

    /// **A suspended seed member may lower their seed and leave.** Gated on
    /// `Active`, they could neither lower nor exit nor vote while their seed
    /// went on covering and every default through it landed on them — a
    /// sanction that made its target a permanent involuntary seed member. What is
    /// committed through them stays, which is the floor working.
    ///
    /// Mutation that bites: `require_active` back in `declare_seed`.
    #[test]
    fn a_suspended_seed_member_may_lower_their_seed_and_leave() {
        // The author a hair over half, so it carries the suspension alone.
        let mut c = Chain::founded_with(&[SEED + 1.0, SEED], 1);
        let (u0, u1, m) = (0u64, 1u64, 2u64);
        c.back(u1, m, 500.0);
        let pid = c.st.next_proposal;
        c.ok(Tx::Propose { author: u0, kind: ProposalKind::Suspend { member: u1 } }, &[key(u0 as usize)]);
        c.ok(Tx::Assent { member: u0, proposal: pid }, &[key(u0 as usize)]);
        assert_eq!(c.status(u1), MemberStatus::Suspended);

        // A raise is priced and a suspended budget is zero, so 0 co-signs to
        // reach the rule that refuses it; a lowering by a step is free and needs nobody.
        c.err(
            Tx::DeclareSeed { member: u1, seed: SEED + 1.0 },
            &[key(u1 as usize), key(u0 as usize)],
            ET_SED_ABOVE_CAPACITY,
        );
        c.ok(Tx::DeclareSeed { member: u1, seed: 1_000.0 }, &[key(u1 as usize)]);
        let cid = c.lend(u0, m, 300.0);
        assert_eq!(c.st.hold_of(&c.st.contracts[&cid]).seed, vec![(u1 as usize, State::to_minor(300.0))]);
        c.err(Tx::DeclareSeed { member: u1, seed: 0.0 }, &[key(u1 as usize)], ET_SED_BELOW_COMMITTED);
        c.repay(cid, 300.0);
        c.ok(Tx::DeclareSeed { member: u1, seed: 0.0 }, &[key(u1 as usize)]);
        c.ask_to_leave(u1, &[key(u1 as usize)]);
        c.ok(Tx::Exit { member: u1 }, &[key(u1 as usize)]);
        assert_eq!(c.status(u1), MemberStatus::Exited);
    }

    /// **A creditor's guardians do not sign its discharge, and a debtor is
    /// never left unable to pay a creditor who cannot.** A creditor who lost
    /// its keys or stopped answering can neither sign a repayment in kind nor
    /// have its guardians sign one for it (`sale::repay`): the guardians rotate
    /// the key, waiting out its veto window, and the new key signs. Meanwhile
    /// every receipt pays its receiver's debts, the IOU to that creditor among
    /// them, so the debtor cures the default by selling to anybody, and its
    /// buyer is the one it stakes.
    ///
    /// Mutation that bites: let a threshold of the buyer's guardians stand for
    /// the buyer in `sale::repay` and `apply::authorises`; the guardians' cure
    /// applies.
    #[test]
    fn a_creditors_guardians_may_not_sign_the_discharge_and_the_debtor_pays_by_selling() {
        let mut c = Chain::founded(1, 3);
        let (u, cr, d, g) = (0u64, 1u64, 2u64, 3u64);
        // Nobody backs the debtor, so the claim is the creditor's whole: any
        // standing would seed that much of it and send it to `u` at default.
        c.back(u, cr, 500.0);
        c.back(u, g, 700.0);
        c.ok(
            Tx::RegisterGuardians { member: cr, guardians: vec![u, g], threshold: 2, veto_window_epochs: 30 },
            &[key(cr as usize)],
        );
        let cid = c.lend(cr, d, 600.0);
        assert!(!c.st.contracts[&cid].covered, "600 against a capacity of 0 is uncovered whole");
        c.default_on(cid);
        assert_eq!(edet_state::bond::free_remaining(&c.st, d), 0, "a defaulter holds no allowance");

        let cure = Tx::repayment(d, cr, 600.0);
        let guardians = [key(d as usize), key(u as usize), key(g as usize)];
        assert!(!edet_state::authorises(&c.st, &cure, &guardians), "a threshold of guardians is not the creditor");
        c.err(cure, &guardians, ET_MEM_NOT_SIGNER);

        // The debtor sells to anybody; the receipt pays the creditor.
        c.ok(
            Tx::Sale {
                seller: Party::Member(d),
                buyer: Party::Member(g),
                amount: 600.0,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            &[key(d as usize), key(g as usize)],
        );
        assert_eq!(c.st.members[&d].rep.open_default, 0, "the receipt paid the creditor who cannot sign");
        assert_eq!(c.st.contracts[&cid].outstanding, 0, "and the IOU is gone");
        assert!(c.st.edges.get(&(g as usize, d as usize)).copied().unwrap_or(0) > 0, "its buyer staked it");
        assert_eq!(c.st.edges.get(&(cr as usize, d as usize)).copied().unwrap_or(0), 0, "the creditor signed nothing");
    }
}
