//! The `f64` / minor-unit boundary.
//!
//! Every quantity in this model exists twice: as an `f64` on the contract book
//! and as an integer in the capacity path. The two are compared for EXACT
//! equality by §Verification invariants 1 and 2, and the audit runs on the commit path —
//! so a disagreement of one hundredth is not a rounding artefact, it is
//! `InvariantViolated` on every honest node at once.
//!
//! > **A quantity that crosses the `f64` / minor-unit boundary is compared
//! > exactly on one side and approximately on the other, and the audit
//! > believes the exact side.**
//!
//! Three halts lived here, all reachable on ordinary traffic with two honest
//! signatures: a partial discharge that leaves at most dust, any
//! re-denomination of a ledger whose holds span two arcs, and a fully drawn
//! community whose cut lands on one of the 6.5% of minor values that do not
//! survive `from_minor` and back. This suite is the gate for all three.
//!
//! **Tested at the quantifier the theorem uses.** The defect was never in one
//! amount, it was in a whole residue class of them — 81.6% of "pay all but one
//! cent" settlements — so the discharge probes below loop over every
//! two-decimal amount rather than sampling three.

mod common;

use common::{key, repay_tx, Chain, MATURITY, SEED};
use edet_kernel::constants as k;
use edet_state::errors::{Error, ET_ARB_BAD_TERMS, ET_CTR_BAD_AMOUNT, ET_CTR_NO_TERM_BOOKS, ET_GOV_BAND, ET_SEED_RATE};
use edet_state::invariants::audit;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

/// Every two-decimal amount from 0.02 to 1000.00 — the grid the audit
/// enumerated the halt over, and the one the fix has to survive whole.
fn every_two_decimal_amount() -> impl Iterator<Item = f64> {
    (2..=100_000u64).map(|cents| cents as f64 / 100.0)
}

/// The same, from 0.03. A `Sale` refuses an amount at or under dust, so
/// "all but one cent" of 0.02 is not a sale anybody can submit.
fn every_two_decimal_sale() -> impl Iterator<Item = f64> {
    (3..=100_000u64).map(|cents| cents as f64 / 100.0)
}

/// Drop closed rows. The transition is what is under test, not the book's
/// growth, and an audit whose cost is linear in a hundred thousand settled
/// contracts turns a gate into a timeout. Closed rows carry `outstanding = 0`
/// on both sides of every conservation sum, so removing them changes no
/// invariant, save a row a leg pair still names: the sweep keeps it until the
/// boundary forgets the pair (`apply::prune_closed_rows`), and so does this.
fn forget_closed(c: &mut Chain) {
    let paired: std::collections::BTreeSet<ContractId> =
        c.st.members
            .values()
            .flat_map(|m| m.legs.iter().flat_map(|&(leg, piece)| [leg, piece]))
            .collect();
    c.st.contracts
        .retain(|id, x| matches!(x.status, ContractStatus::Active | ContractStatus::Expired) || paired.contains(id));
}

/// A community with bonds priced at zero. This suite is about arithmetic at
/// the minor boundary and drives six-figure transition counts through it; the
/// write gate has its own suite, and a member saturated by the grid's own
/// traffic would fail these for a reason that is not what they measure.
fn unbonded(seeds: &[f64], members: usize) -> Chain {
    let mut c = Chain::founded_with(seeds, members).cold_audit_only();
    // The denomination the scene is written in — see `two_arc_ledger`.
    c.st.params.v_base = seeds.iter().copied().fold(0.0f64, f64::max).max(1.0);
    c.st.params.bond_fraction = 0.0;
    c
}

/// Discharge every live row in full and forget the closed ones. The grids need
/// the ledger back where they found it after each amount; clearing it through
/// the alphabet rather than by hand keeps every step under the audit.
///
/// What a row owes its CREDITOR is netted in kind, one repayment per pair.
/// What it owes the COMMUNITY is paid the only way it can be: whoever holds a
/// balance buys it from the debtor, and the receipt pays it down — conservation
/// says there is exactly as much balance as there is of it.
fn clear_book(c: &mut Chain) {
    let mut owed: std::collections::BTreeMap<(u64, u64), u64> = Default::default();
    for x in c.st.contracts.values() {
        if matches!(x.status, ContractStatus::Active | ContractStatus::Expired) && x.creditor_part() > 0 {
            *owed.entry((x.debtor, x.creditor)).or_default() += x.creditor_part();
        }
    }
    for ((debtor, creditor), minor) in owed {
        let signers = [key(debtor as usize), key(creditor as usize)];
        c.ok(Tx::repayment(debtor, creditor, State::from_minor(minor)), &signers);
    }
    loop {
        let mut to_community: std::collections::BTreeMap<u64, u64> = Default::default();
        for x in c.st.contracts.values() {
            if matches!(x.status, ContractStatus::Active | ContractStatus::Expired) && x.community_part() > 0 {
                *to_community.entry(x.debtor).or_default() += x.community_part();
            }
        }
        let Some((&debtor, &minor)) = to_community.iter().next() else { break };
        let (holder, held) =
            c.st.members
                .values()
                .filter(|m| m.id != debtor)
                .map(|m| (m.id, m.pos))
                .max_by_key(|&(id, pos)| (pos, std::cmp::Reverse(id)))
                .expect("a member");
        assert!(held > 0, "conservation: a debt to the community with no balance anywhere to pay it");
        c.ok(
            Tx::Sale {
                seller: Party::Member(debtor),
                buyer: Party::Member(holder),
                amount: State::from_minor(minor.min(held)),
                maturity_epochs: 0,
                arb: None,
                offline: None,
            },
            &[key(debtor as usize), key(holder as usize)],
        );
    }
    forget_closed(c);
}

// --------------------------------------------------------- the round trip --

/// **`to_minor` inverts `from_minor`.** It did not: `x * MINOR` is the nearest
/// double to the product rather than the product, and for 6.5% of minor values
/// it lands one ulp low, so the floor took a whole unit off a quantity that was
/// exact. `to_minor(from_minor(29))` was 28.
///
/// Every quantity in the state machine makes this round trip — `conferrable`
/// and `gross_capacity_of_set` are `from_minor` of an integer the kernel
/// computed and are immediately `to_minor`'d back — so the failure is not
/// cosmetic in any of them.
#[test]
fn a_minor_quantity_survives_the_trip_through_f64_and_back() {
    for u in 0..=1_000_000u64 {
        assert_eq!(State::to_minor(State::from_minor(u)), u, "{u} did not survive from_minor -> to_minor");
    }
}

/// And the floor is still a floor. The snap corrects a representation, never
/// an amount: a genuine 0.289 is a third of a unit clear of the boundary and
/// must still round DOWN, because rounding up would let a reservation claim a
/// unit of standing no stake carries.
#[test]
fn a_real_fraction_of_a_minor_unit_still_rounds_down() {
    assert_eq!(State::to_minor(0.289), 28, "0.289 is 28 units and a fraction");
    assert_eq!(State::to_minor(0.2999), 29);
    assert_eq!(State::to_minor(0.019), 1);
    assert_eq!(State::to_minor(0.0099), 0);
    assert_eq!(State::to_minor(1.15), 115, "the f64 for 1.15 is a whisker low, and it means 115");
    assert_eq!(State::to_minor(0.0), 0);
    assert_eq!(State::to_minor(-1.0), 0);
    assert_eq!(State::to_minor(f64::NAN), 0);
    assert_eq!(State::to_minor(f64::INFINITY), 0);
}

/// **A fully drawn community must not fail its own audit.** §Verification invariant 1
/// compares the drawn flow — an integer straight out of the kernel — against
/// `to_minor(gross_capacity_of_set(..))`, which is the same kind of integer
/// after a round trip through `f64`. When that round trip lost a unit and the
/// community was drawn to its ceiling, the drawn flow exceeded the cut by one
/// and every honest node halted.
///
/// Two founding seed members at 1190.20 and 1190.23 back one member for the
/// whole of each: the cut into them is 238,043 minor units, which is one of
/// the values a naive rescale returns as 238,042. One creditor lends the lot.
#[test]
fn a_community_drawn_to_its_ceiling_audits_clean() {
    let mut c = Chain::founded_with(&[1190.20, 1190.23], 2);
    let (d, cr) = (2, 3);
    c.back(0, d, 1190.20);
    c.back(1, d, 1190.23);
    assert_eq!(c.st.edges[&(0, d as usize)], 119_020, "the fixture's own arithmetic");
    assert_eq!(c.st.edges[&(1, d as usize)], 119_023);
    assert_eq!(State::to_minor(c.cap(d)), 238_043, "the cut is the unlucky value this probe is about");

    // 2380.4301, not 2380.43: the amount has to floor to the whole cut, and
    // the cut itself is one of the values an f64 cannot say exactly.
    let cid = c.lend(cr, d, 2380.4301);
    assert!(c.st.contracts[&cid].covered, "the whole cut is drawn, so the claim is covered");
    assert_eq!(c.st.contracts[&cid].holds(), 238_043, "drawn to the ceiling, exactly");
    audit(&c.st).expect("a fully drawn community is legal, and must audit clean");
}

// ---------------------------------------------------- the partial discharge --

/// **A partial discharge that leaves at most dust closes the row, so the cache
/// must follow the ROW and not the payment.** Owe 10.00, pay 9.99: the book
/// moves by the whole 10.00 and the debtor's cached `debt_out` moved by 9.99,
/// leaving the forgiven cent in the cache. §Verification's conservation check compares
/// the two at `1e-6`, on the commit path.
///
/// Enumerated over every two-decimal amount from 0.02 to 1000.00, because that
/// is where the defect lives: whether `outstanding - amount` lands at or under
/// dust is a property of the f64 subtraction, and it did so 81.6% of the time.
#[test]
fn settling_all_but_one_cent_never_breaks_conservation() {
    let mut c = unbonded(&[SEED], 2);
    let (cr, d) = (1, 2);
    c.back(0, d, SEED);
    for amount in every_two_decimal_amount() {
        let cid = c.lend(cr, d, amount);
        // The creditor buys back all but a cent, paying from the balance the
        // sale paid it: the cent stays owed to the community — it is a cent of
        // somebody's balance and is never forgiven — and the next pay-down,
        // however small, takes it.
        c.ok(repay_tx(&c.st, cid, amount - 0.01), &[key(d as usize), key(cr as usize)]);
        clear_book(&mut c);
    }
}

/// The same, through `Cure`. A cure closes a defaulted row at dust exactly as
/// a settlement closes a live one, and it moves a second cached quantity — the
/// debtor's open default — which must follow the row for the same reason.
///
/// Batched: the whole grid in chunks that fall due together, so one epoch
/// boundary expires a hundred claims instead of one. Substitution runs on each
/// of them, so this walks the cure of a SUBROGATED claim as well.
#[test]
fn curing_all_but_one_cent_never_breaks_conservation() {
    const BATCH: usize = 100;
    // A seed large enough that a whole batch stays covered, so the grid walks
    // the cure of SUBROGATED claims — substitution runs at every expiry — and
    // not only of uncovered ones.
    const BIG_SEED: f64 = 1_000_000.0;
    let mut c = unbonded(&[BIG_SEED], 3);
    let (cr, d, w) = (1, 2, 3);
    let grid: Vec<f64> = every_two_decimal_amount().collect();
    for chunk in grid.chunks(BATCH) {
        // Refresh the backing: thirty-one epochs of decay pass per batch, and
        // a stake is a peak, so this restores the ceiling the batch needs.
        c.back(0, d, BIG_SEED);
        // The seed member holds negative debt for the whole batch, so it pays
        // every loss itself and owes no leg: a piece is then cured in kind
        // whole, which is the cure this grid walks (`sale::in_kind_part`).
        // Bought on a long term by a member it backs, and cleared with the
        // rest of the book after the batch.
        let batch: f64 = chunk.iter().sum();
        c.back(0, w, batch);
        c.ok(
            Tx::Sale {
                seller: Party::Member(0),
                buyer: Party::Member(w),
                amount: batch,
                maturity_epochs: 300,
                arb: None,
                offline: None,
            },
            &[key(0), key(w as usize)],
        );
        let opened: Vec<ContractId> = chunk.iter().map(|&a| c.lend(cr, d, a)).collect();
        let due = c.st.contracts[&opened[0]].maturity_epoch;
        c.goto(due + 1);
        for cid in opened {
            // Substitution moves a covered claim onto the seed member, so the
            // creditor of record is whoever holds it now.
            let holder = c.st.contracts[&cid].creditor;
            let owed = State::from_minor(c.st.contracts[&cid].outstanding);
            if owed <= 2.0 * c.st.params.dust {
                continue;
            }
            c.ok(repay_tx(&c.st, cid, owed - 0.01), &[key(d as usize), key(holder as usize)]);
        }
        clear_book(&mut c);
    }
}

/// The same, through a `Sale` that nets. Mutual obligations extinguish rather
/// than route, and `net_mutual` closes the row at dust on the same rule.
#[test]
fn netting_all_but_one_cent_never_breaks_conservation() {
    let mut c = unbonded(&[SEED], 2);
    let (buyer, seller) = (1, 2);
    c.back(0, seller, SEED);
    c.back(0, buyer, SEED);
    for amount in every_two_decimal_sale() {
        c.lend(buyer, seller, amount);
        c.ok(
            Tx::Sale {
                seller: Party::Member(seller),
                buyer: Party::Member(buyer),
                amount: amount - 0.01,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            &[key(seller as usize), key(buyer as usize)],
        );
        forget_closed(&mut c);
    }
}

/// And through a sale's proceeds, which pay down the SELLER's own row by the
/// payment and leave one cent of it owed: a part owed to the community is
/// never forgiven as dust, so the row stays open on the cent, and the balance
/// the buyer spent and the debt it paid have to agree on every two-decimal
/// amount.
#[test]
fn a_sale_whose_proceeds_clear_all_but_one_cent_never_breaks_conservation() {
    let mut c = unbonded(&[SEED], 3);
    let (creditor, seller, buyer) = (1, 2, 3);
    c.back(0, seller, SEED);
    c.back(0, buyer, SEED);
    for amount in every_two_decimal_sale() {
        c.lend(creditor, seller, amount);
        c.ok(
            Tx::Sale {
                seller: Party::Member(seller),
                buyer: Party::Member(buyer),
                amount: amount - 0.01,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            &[key(seller as usize), key(buyer as usize)],
        );
        // The cent and the buyer's purchase are this iteration's leftovers;
        // clear them so the next amount starts from the ledger this one found.
        clear_book(&mut c);
    }
}

// ------------------------------------------------------- re-denomination --

/// A ledger whose covered holds span two seed arcs, carry odd cents, and
/// include an amount with sub-minor dust in it. Returns the chain and the
/// contract ids in the order they were opened.
///
/// Two seed members at 10.00 and 10.01 back one debtor for the whole of each,
/// so a claim large enough to need both draws 1000 units through one and 1001
/// through the other — the shape where `Σ floor(arc·π)` and `floor(Σ arc·π)`
/// part company.
fn two_arc_ledger() -> (Chain, Vec<ContractId>) {
    // A community whose whole seed is a few units has a denomination to match,
    // and says so: `v_base` sets the bond unit and the establishment floor, so
    // leaving it at the genesis 1,000 would model members who cannot afford to
    // write in their own community.
    let mut c = Chain::founded_with(&[10.00, 10.01], 2);
    c.st.params.v_base = 10.0;
    let (d, cr) = (2, 3);
    c.back(0, d, 10.00);
    c.back(1, d, 10.01);
    let ids = vec![
        // Spanning both arcs, and an odd number of cents.
        c.lend(cr, d, 15.01),
        // Sub-minor dust: legal, since only `<= dust` is refused, and it
        // reserves 499 units while `outstanding` says 4.999.
        c.lend(cr, d, 4.999),
    ];
    (c, ids)
}

/// **A re-denomination may not halt the chain.** `Σ floor(arc·π)` against
/// `to_minor(outstanding·π)`, compared for exact equality: two arcs of 1000 and
/// 1001 at 2/3 gave 1333 committed against 1334 outstanding covered, and a
/// single arc holding 10.009 gave 666 against 667. A third of two-arc holds and
/// one in eight single-arc two-decimal amounts mismatched.
///
/// A covered obligation owes exactly what it holds, so the hold is
/// re-denominated first and the amount is read back off it.
#[test]
fn a_two_arc_ledger_survives_re_denomination() {
    for (num, den) in [(2u64, 3u64), (3, 2), (5, 7), (7, 5), (9, 8), (8, 9), (11, 10), (10, 11), (13, 8), (5, 8)] {
        let (mut c, ids) = two_arc_ledger();
        c.st.rescale(num as f64 / den as f64);
        audit(&c.st).unwrap_or_else(|v| panic!("re-denomination by {num}/{den} broke an invariant: {v:?}"));
        for cid in &ids {
            let x = &c.st.contracts[cid];
            if x.covered {
                assert_eq!(
                    x.outstanding,
                    x.holds(),
                    "contract {cid} owes {} while holding {} after {num}/{den}",
                    x.outstanding,
                    x.holds()
                );
            }
        }
    }
}

/// The same over the whole two-decimal grid, on a single-arc hold — one in
/// eight of these mismatched at 2/3. Built once and re-denominated per amount,
/// because the defect is in the amount rather than in the ledger around it.
#[test]
fn every_two_decimal_amount_survives_re_denomination() {
    for cents in 2..=2_000u64 {
        let amount = cents as f64 / 100.0;
        for (num, den) in [(2u64, 3u64), (3, 2)] {
            // A community whose whole seed is a few units has a denomination to match,
            // and says so: `v_base` sets the bond unit and the establishment floor, so
            // leaving it at the genesis 1,000 would model members who cannot afford to
            // write in their own community.
            let mut c = Chain::founded_with(&[20.00], 2);
            c.st.params.v_base = 20.0;
            let (d, cr) = (1, 2);
            c.back(0, d, 20.00);
            let cid = c.lend(cr, d, amount);
            c.st.rescale(num as f64 / den as f64);
            audit(&c.st).unwrap_or_else(|v| panic!("{amount} re-denominated by {num}/{den} broke an invariant: {v:?}"));
            let x = &c.st.contracts[&cid];
            if x.covered {
                assert_eq!(x.outstanding, x.holds(), "{amount} at {num}/{den}");
            }
        }
    }
}

/// **One seed member, two paths, one aggregated seed arc.** `flow::reserve`
/// records one seed entry per seed member however many paths the
/// augmentation took, so the seed side floors ONCE where the stake side
/// floors four times: two two-hop paths carrying 1000 and 1001 minor units
/// give a seed claim of 1334 at 2/3 against arcs that deliver 666+667 =
/// 1333. Invariant 1 reads the seed side against a cut computed on the
/// floored graph, and 1334 against 1333 is a halt.
///
/// This is the face of the re-denomination halt that flooring plus
/// "`outstanding` follows the hold" does NOT close, and the reason the shave
/// is read per debtor: it is the aggregate that has to stay a flow.
#[test]
fn a_hold_that_took_two_paths_through_one_seed_member_survives_re_denomination() {
    // 0 = seed member, 1 and 2 = the two hops, 3 = debtor, 4 = creditor.
    //
    // Amounts in the tens, so the arcs floor apart under a two-thirds rescale
    // — which is what this probe is about — and `v_base` to match, so the
    // write gate is proportionate to the community being modelled rather than
    // to the genesis denomination.
    let mut c = Chain::founded(1, 4);
    c.st.params.v_base = 20.0;
    let (a, b, d, cr) = (1, 2, 3, 4);
    c.back(0, a, 10.00);
    c.back(0, b, 10.01);
    c.back(a, d, 10.00);
    c.back(b, d, 10.01);
    let cid = c.lend(cr, d, 20.01);
    let held = &c.st.hold_of(&c.st.contracts[&cid]);
    assert_eq!(held.seed, vec![(0, 2001)], "one seed member, one seed entry, two paths under it");
    assert_eq!(held.edges.len(), 4, "and four stake arcs, which floor apart");
    c.st.rescale(2.0 / 3.0);
    audit(&c.st).unwrap_or_else(|v| panic!("two paths through one seed member broke an invariant: {v:?}"));
    let x = &c.st.contracts[&cid];
    assert_eq!(x.holds(), 1333, "the seed claim is shaved to what the arcs deliver");
    assert_eq!(x.outstanding, 1333, "and the debt says exactly that");
}

/// **The `rehold` fallback is unreachable after a re-denomination**, which is
/// the property the fallback's own comment claims and the one a re-denomination
/// would otherwise take away. `rehold` releases the whole hold and re-reserves what is
/// still owed; if the amount owed says more than the hold gave back, the
/// re-reservation comes up short and the claim silently stops being covered.
///
/// It cannot, once the amount is read off the hold: releasing `h` units and
/// asking for `to_minor(outstanding) == h` of them back is a question the arcs
/// just answered.
#[test]
fn a_partial_discharge_after_a_re_denomination_stays_covered() {
    for (num, den) in [(2u64, 3u64), (3, 2), (5, 7), (7, 5)] {
        let (mut c, ids) = two_arc_ledger();
        c.st.rescale(num as f64 / den as f64);
        for (n, cid) in ids.iter().enumerate() {
            // A repayment nets the pair's row due first, so each earlier row is
            // closed before the next one takes its partial.
            for earlier in &ids[..n] {
                let owed = c.st.contracts[earlier].outstanding;
                if owed > 0 && matches!(c.st.contracts[earlier].status, ContractStatus::Active) {
                    let x = c.st.contracts[earlier].clone();
                    c.ok(
                        Tx::repayment(x.debtor, x.creditor, State::from_minor(owed)),
                        &[key(x.debtor as usize), key(x.creditor as usize)],
                    );
                }
            }
            let x = c.st.contracts[cid].clone();
            // The smallest partial the floor admits — a 128th of the original,
            // rounded up — and never a payment that closes the row: a downward
            // re-denomination can take `dust` below one minor unit, and a
            // payment that rounds to nothing is refused rather than booked,
            // which is the point of the grid but would make this probe measure
            // the refusal instead of the re-hold.
            let pay = x.original.div_ceil(edet_kernel::constants::MAX_INSTALLMENTS).max(1);
            if !x.covered || x.outstanding <= pay + 2 {
                continue;
            }
            c.ok(
                Tx::repayment(x.debtor, x.creditor, State::from_minor(pay)),
                &[key(x.debtor as usize), key(x.creditor as usize)],
            );
            assert!(
                c.st.contracts[cid].covered,
                "contract {cid} lost its cover to a re-hold after {num}/{den} — the fallback fired"
            );
        }
    }
}

/// A re-denomination enacted the way one actually arrives: through
/// `Propose`/`Assent`, on a ledger with live covered credit on it. The audit
/// runs on the commit path inside `Chain::apply`, so the assent that enacts it
/// is the probe.
#[test]
fn a_governed_re_denomination_commits_on_a_live_ledger() {
    // A community whose whole seed is a few units has a denomination to match,
    // and says so: `v_base` sets the bond unit and the establishment floor, so
    // leaving it at the genesis 1,000 would model members who cannot afford to
    // write in their own community.
    let mut c = Chain::founded_with(&[10.00, 10.01, 10.00, 10.00], 2);
    c.st.params.v_base = 10.0;
    let (d, cr) = (4, 5);
    c.back(0, d, 10.00);
    c.back(1, d, 10.01);
    let cid = c.lend(cr, d, 15.01);
    assert!(c.st.contracts[&cid].covered);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 2, den: 3 } }, &[key(0)]);
    for founder in 0..4 {
        if c.st.proposals.get(&pid).is_none_or(|p| p.enacted) {
            break;
        }
        c.ok(Tx::Assent { member: founder, proposal: pid }, &[key(founder as usize)]);
    }
    assert_eq!(c.st.contracts[&cid].outstanding, c.st.contracts[&cid].holds());
    assert!(c.st.params.last_redenom_epoch.is_some(), "the fixture must actually re-denominate");
}

// ------------------------------------------------- the running cache --------

/// **A cached total maintained by arithmetic must equal the same total
/// recounted, exactly, however many times it is moved.**
///
/// §Verification's conservation check compares each account's `debt_out`
/// against a recount of the book, and it asks for equality rather than
/// closeness. That is only a claim anybody can keep if the two sides are
/// integers. With the amounts as `f64` the cache is `x - a_1 - a_2 - \dots`
/// and the recount is a left-to-right sum over the live rows, and those are
/// two different real numbers as soon as an amount is not representable —
/// which is every amount with a decimal fraction. Neither figure is wrong; the
/// two simply disagree, by more the more traffic passes, and the audit that
/// compares them halts every honest node at once on an account that has done
/// nothing but be busy.
///
/// Part one is the gate: real transitions, exact equality asserted after every
/// one. Part two is the PREMISE, measured rather than asserted — the same
/// arithmetic in `f64`, at the scale the argument is about.
#[test]
fn a_running_cache_never_drifts_from_the_book() {
    let mut c = unbonded(&[SEED], 2);
    let (cr, d) = (1, 2);
    c.back(0, d, SEED);
    // Amounts whose decimal expansion no binary fraction holds, cycled so the
    // error a float would accumulate does not cancel — each at least a 128th
    // of the 100.00 original, which is the floor a partial payment clears
    // (`MAX_INSTALLMENTS`).
    let steps = [0.79f64, 1.29, 3.33, 0.83, 1.11, 0.97];
    let mut opened = 0;
    for round in 0..40 {
        let cid = c.lend(cr, d, 100.00);
        for i in 0..125 {
            let amount = steps[(round + i) % steps.len()];
            if State::from_minor(c.st.contracts[&cid].outstanding) < amount {
                break;
            }
            c.ok(repay_tx(&c.st, cid, amount), &[key(d as usize), key(cr as usize)]);
            // The recount, computed the way the audit computes it and asserted
            // here as well, so the probe names the quantity rather than
            // relying on the audit to name it.
            let book: u64 =
                c.st.contracts
                    .values()
                    .filter(|x| x.debtor == d && matches!(x.status, ContractStatus::Active | ContractStatus::Expired))
                    .map(|x| x.outstanding)
                    .sum();
            assert_eq!(c.st.members[&d].debt_out, book, "round {round}, payment {i}");
        }
        // What the steps left is paid whole, or the next row's first payment
        // would net it first and meet that row's installment floor short.
        let rest = c.st.contracts[&cid].outstanding;
        if rest > 0 {
            c.ok(repay_tx(&c.st, cid, State::from_minor(rest)), &[key(d as usize), key(cr as usize)]);
        }
        opened += 1;
        forget_closed(&mut c);
    }
    assert_eq!(opened, 40, "the probe must actually have run its obligations");
}

/// **The premise under the type**: the same book kept in `f64` DOES drift past
/// a `1e-6` tolerance, on ordinary traffic at institutional size.
///
/// Two thousand live claims of a million, two hundred thousand partial
/// discharges: the cache moves by subtraction on each payment while the audit
/// recounts the rows, and the gap between them reaches **4e-5**, forty times
/// the tolerance that would be watching it. Smaller communities never get
/// there — fifty claims of ten thousand stay at 8e-9 over the same traffic —
/// which is exactly what makes this the kind of fault that ships.
///
/// No ledger state is touched here. It measures the arithmetic the minor grid
/// replaced, so that the reason for the grid is a figure in the suite rather
/// than a sentence in a comment, and so that a proposal to go back has
/// something to answer.
#[test]
fn the_float_book_this_replaces_does_cross_the_tolerance() {
    // A small deterministic generator: the drift is a property of the
    // arithmetic, so the sequence must be the same on every machine.
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };

    let measure = |rows: usize, principal: f64, payments: usize, next: &mut dyn FnMut() -> u64| -> f64 {
        let mut outstanding = vec![principal; rows];
        let mut cache = principal * rows as f64;
        let mut worst = 0.0f64;
        for _ in 0..payments {
            let k = (next() % rows as u64) as usize;
            let cents = 1 + next() % 50_000;
            let mut pay = (cents as f64 / 100.0).min(outstanding[k]);
            outstanding[k] -= pay;
            // A row closes at dust, and the cache follows the ROW — the same
            // rule `settle` runs on, which is what makes this the ledger's own
            // arithmetic and not a strawman.
            if outstanding[k] <= 0.01 {
                pay += outstanding[k];
                outstanding[k] = 0.0;
            }
            cache -= pay;
            if outstanding[k] == 0.0 {
                outstanding[k] = principal;
                cache += principal;
            }
            let book: f64 = outstanding.iter().sum();
            worst = worst.max((cache - book).abs());
        }
        worst
    };

    let small = measure(50, 10_000.0, 200_000, &mut next);
    assert!(small < 1e-6, "a small community stays inside the tolerance, which is why this fault ships: {small:e}");

    let large = measure(2_000, 1_000_000.0, 200_000, &mut next);
    assert!(large > 1e-6, "the drift must actually cross the tolerance at institutional size: {large:e}");
}

/// **A member's advisory velocity counters are part of the hashed leaf, so the
/// order of two receipts must not reach the root.** `Reputation.d_in` and
/// `d_out` are amounts, and an amount in state is a `u64` of minor units: a
/// running `f64` sum is not associative, so two replicas that paid the same
/// receipts in a different order within one epoch would hash two different
/// `Member` leaves. A debtor repays one claim in three installments; the twin
/// pays the last two the other way round. Every row, balance and stake is the
/// same at the end; only the order the debtor was paid in differs.
///
/// Mutation that bites: accumulate `d_out` as `f64` again
/// (`sale.rs`, the three `rep.d_out +=` lines); the roots differ in the last
/// bit of the sum.
#[test]
fn the_order_two_receipts_arrive_in_never_reaches_the_state_root() {
    let (creditor, debtor) = (0u64, 1u64);
    let mut a = Chain::founded(1, 1);
    a.goto(1);
    let claim = a.lend(creditor, debtor, 100.0);
    let mut b = a.clone_for_control();
    for (chain, order) in [(&mut a, [2.07, 1.48, 3.49]), (&mut b, [2.07, 3.49, 1.48])] {
        for amount in order {
            chain.repay(claim, amount);
        }
    }
    assert_eq!(
        a.st.contracts[&claim].outstanding, b.st.contracts[&claim].outstanding,
        "the twins owe the same: only the order of the receipts differs"
    );
    assert_eq!(
        edet_state::root::state_root(&a.st).expect("root"),
        edet_state::root::state_root(&b.st).expect("root"),
        "the order the debtor was paid in is not part of the state"
    );
}

/// **The velocity counters move with the unit and clear at the boundary.** A
/// lend books `d_in` for the debtor and a repayment `d_out`; a re-denomination
/// by `pi` floors each onto the grid like any amount; the next epoch boundary
/// clears both.
///
/// Mutation that bites: leave the counters out of `State::rescale` (the
/// debtor's counters stay in the old unit); clear only one in `begin_block`.
#[test]
fn the_velocity_counters_are_minor_units_that_rescale_and_clear() {
    let (creditor, debtor) = (0u64, 1u64);
    let mut c = Chain::founded(1, 1);
    c.goto(1);
    let claim = c.lend(creditor, debtor, 100.0);
    c.repay(claim, 40.0);
    let rep = &c.st.members[&debtor].rep;
    assert_eq!((rep.d_in_minor, rep.d_out_minor), (State::to_minor(100.0), State::to_minor(40.0)));
    c.st.rescale(3.0 / 2.0);
    let rep = &c.st.members[&debtor].rep;
    assert_eq!((rep.d_in_minor, rep.d_out_minor), (State::to_minor(150.0), State::to_minor(60.0)));
    c.goto(c.st.epoch + 1);
    let rep = &c.st.members[&debtor].rep;
    assert_eq!((rep.d_in_minor, rep.d_out_minor), (0, 0), "an epoch boundary clears both");
}

/// The two refusals the minor grid introduces, which an `f64` amount had to
/// approximate with an epsilon.
///
/// A payment below one minor unit buys nothing: it would burn a replay id,
/// write a stake and move no book, so it is refused rather than booked. And an
/// over-payment is refused with no slack at all — the `1e-12` an `f64`
/// comparison needed was a hole exactly as wide as it was, and the grid closes
/// it by making both sides the same kind of number.
#[test]
fn the_boundary_refuses_what_it_cannot_hold() {
    let mut c = unbonded(&[SEED], 3);
    let (cr, d) = (1, 2);
    c.back(0, d, SEED);
    let cid = c.lend(cr, d, 100.00);
    let signers = [key(d as usize), key(cr as usize)];

    c.err(repay_tx(&c.st, cid, 0.004), &signers, ET_CTR_BAD_AMOUNT);
    c.err(repay_tx(&c.st, cid, 100.02), &signers, ET_CTR_NO_TERM_BOOKS);
    assert_eq!(c.st.contracts[&cid].outstanding, State::to_minor(100.00), "and neither moved the book");

    // The smallest FREE partial payment is a 128th of the original, rounded up
    // to the grid: 0.79 on 100.00. Below it a partial is an ordinary sale that
    // pays its bond — a repayment is free, and its count is what the floor
    // bounds — and at it it is a repayment.
    let quote = |c: &Chain, amount: f64| edet_state::bond::bond_multiple(&c.st, &repay_tx(&c.st, cid, amount));
    assert_eq!(quote(&c, 0.78), 1.0);
    assert_eq!(quote(&c, 0.79), 0.0);
    c.ok(repay_tx(&c.st, cid, 0.79), &signers);
    assert_eq!(c.st.contracts[&cid].outstanding, State::to_minor(100.00) - 79);

    // The smallest payment is any amount the floor admits, dust included: on
    // a 1.00 row a partial of one cent is a hundredth of the original. What
    // the floor refuses is splitting a debt into dust, not small amounts, and
    // a cent owed to the community has to stay payable because it is never
    // forgiven. A debtor of its own, because a receipt pays a debtor's row due
    // earliest first, whoever it is owed to.
    let e = 3;
    c.back(0, e, SEED);
    let small = c.lend(0, e, 1.00);
    let signers = [key(e as usize), key(0)];
    assert_eq!(c.st.params.dust_minor(), 1, "fixture: dust is one minor unit");
    c.ok(repay_tx(&c.st, small, State::from_minor(1)), &signers);
    assert_eq!(c.st.contracts[&small].outstanding, 99);
    c.ok(repay_tx(&c.st, small, 0.99), &signers);
    assert_eq!(c.st.contracts[&small].status, ContractStatus::Settled);
}

// ------------------------------------------------------ the top of the grid --

/// The ceiling as a payload names it: the major-unit figure a wire amount of
/// exactly `MAX_AMOUNT_MINOR` carries.
fn ceiling() -> f64 {
    State::from_minor(k::MAX_AMOUNT_MINOR)
}

/// **A clamp is not a refusal, and `to_minor` clamps at BOTH ends.**
///
/// The bottom is already enforced — `to_minor(x) == 0` is a refusal, not a
/// rounding — and the top is the same defect one direction over. `to_minor`
/// ends in a float-to-integer `as` cast, and such a cast SATURATES: a finite,
/// non-negative `1e300` is `u64::MAX` minor units. Nothing about that value is
/// a rounding of what the signer wrote.
///
/// What it costs, unrefused: an obligation of eighteen quintillion sits on the
/// book, and the conservation sum in §Verification — which runs inside
/// `commit_block_unchecked`, on every honest node — adds it to the next live
/// contract and overflows. In a build with overflow checks that is a panic on
/// every validator at the same height; without them both sides of the sum wrap
/// together, consensus stays agreed, and the nonsense debt is hashed into a
/// state the audit can no longer see it in.
///
/// So the ceiling is asked at every ingress, BEFORE the conversion, and the
/// ceiling is where the boundary itself stops being exact rather than where the
/// cast gives out — see `MAX_AMOUNT_MINOR`.
#[test]
fn an_amount_above_the_representable_ceiling_is_refused_at_every_ingress() {
    assert_eq!(State::to_minor(1e300), u64::MAX, "the cast saturates; this is the number a payload would book");
    assert_eq!(
        State::to_minor(ceiling()),
        k::MAX_AMOUNT_MINOR,
        "the ceiling names itself on the wire, so it is an amount somebody can actually send"
    );

    let mut c = unbonded(&[SEED], 4);
    let (cr, d) = (1u64, 2u64);
    let signers = [key(cr as usize), key(d as usize)];

    // Two figures at every door: the saturating one, and the first minor unit
    // past the ceiling — because a bound tested only against `1e300` is a
    // bound on `is_finite` wearing a different name.
    for bad in [1e300, State::from_minor(k::MAX_AMOUNT_MINOR + 1)] {
        c.err(
            Tx::Sale {
                seller: Party::Member(cr),
                buyer: Party::Member(d),
                amount: bad,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            &signers,
            ET_CTR_BAD_AMOUNT,
        );
        c.err(
            Tx::Sale {
                seller: Party::Member(cr),
                buyer: Party::Member(d),
                amount: bad,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            &signers,
            ET_CTR_BAD_AMOUNT,
        );
        // A ceremony can mis-type a number too, and genesis is the one door
        // that seats a seed without a signature to check it against.
        assert_eq!(State::default().add_seed_member(vec![key(9)], bad), Err(Error(ET_CTR_BAD_AMOUNT)), "genesis seed");
        // The static half of a seed amendment, refused at proposal as well as
        // at enactment: an amount nothing can ever admit should not occupy a
        // row while the community votes on it.
        c.err(
            Tx::Propose { author: 0, kind: ProposalKind::SeedAmendment { amount: bad } },
            &[key(0)],
            ET_CTR_BAD_AMOUNT,
        );
    }

    // **The cheapest door is arbitration.** `ArbAttest` is a free class, so an
    // arbiter names a figure without paying a bond for it, and the sweep — not
    // the arbiter — is what mints against it.
    let panel = ArbTermsWire { arbiters: [3, 4].into(), quorum: 2, window_epochs: MATURITY - 10, award_cap: 100.0 };
    let cid = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(cr),
            buyer: Party::Member(d),
            amount: 100.0,
            maturity_epochs: MATURITY,
            arb: Some(panel),
            offline: None,
        },
        &signers,
    );
    for bad in [1e300, State::from_minor(k::MAX_AMOUNT_MINOR + 1)] {
        c.err(Tx::ArbAttest { contract: cid, arbiter: 3, amount: bad }, &[key(3)], ET_CTR_BAD_AMOUNT);
        // The consented ceiling is an amount as well, converted at acceptance
        // and compared against every attestation for the rest of the window.
        // Refused as a malformed TERM, beside the negative cap it sits next to.
        c.err(
            Tx::Sale {
                seller: Party::Member(cr),
                buyer: Party::Member(d),
                amount: 100.0,
                maturity_epochs: MATURITY,
                arb: Some(ArbTermsWire { arbiters: [3, 4].into(), quorum: 2, window_epochs: 10, award_cap: bad }),
                offline: None,
            },
            &signers,
            ET_ARB_BAD_TERMS,
        );
    }

    // **The ceiling is a bound, not a dust threshold: the amount AT it books.**
    // A community of 2,500 covers none of it, so the claim is uncovered —
    // which is what §Recourse says any claim past the cut is, and not a second
    // refusal wearing a different name.
    let big = c.lend(cr, d, ceiling());
    assert_eq!(c.st.contracts[&big].outstanding, k::MAX_AMOUNT_MINOR, "the ceiling itself is bookable");
    assert!(!c.st.contracts[&big].covered, "and uncovered, because the community covers 2,500 of it");
    audit(&c.st).expect("a ceiling-sized book is a legal book");
}

/// **The panel is the one place the ledger mints against a figure nobody
/// bonded for.** An attestation is free, the sweep runs `arb_award` inside
/// `begin_block` on every node, and an even panel's median adds the middle
/// pair — so two arbiters naming `u64::MAX` overflow that add on every
/// validator at once, in a transition neither party to the contract signed.
///
/// With the ingress ceiling in force the largest pair the panel can name sums
/// well inside a `u64`, and the median is computed in `u128` regardless, so
/// what is left is the ordinary arithmetic: the median of two ceilings is the
/// ceiling, and the award is what the three consented bounds leave of it.
#[test]
fn an_even_panel_attesting_the_ceiling_mints_an_award_without_overflowing() {
    let mut c = unbonded(&[SEED], 4);
    let (cr, d) = (1u64, 2u64);
    let terms = ArbTermsWire { arbiters: [3, 4].into(), quorum: 2, window_epochs: MATURITY - 10, award_cap: ceiling() };
    let cid = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(cr),
            buyer: Party::Member(d),
            amount: ceiling(),
            maturity_epochs: MATURITY,
            arb: Some(terms),
            offline: None,
        },
        &[key(cr as usize), key(d as usize)],
    );
    let minted = c.st.next_contract;
    c.ok(Tx::ArbAttest { contract: cid, arbiter: 3, amount: ceiling() }, &[key(3)]);
    c.ok(Tx::ArbAttest { contract: cid, arbiter: 4, amount: ceiling() }, &[key(4)]);

    // The window closes ten epochs before maturity, so the award mints while
    // the original claim is still Active — the sweep does this, not a caller.
    c.goto(MATURITY - 9);

    let award = &c.st.contracts[&minted];
    assert_eq!((award.debtor, award.creditor), (cr, d), "an award runs from the seller to the buyer");
    assert_eq!(award.original, k::MAX_AMOUNT_MINOR, "the median of two ceilings, under a ceiling-sized cap");
    assert_eq!(c.st.members[&cr].debt_out, k::MAX_AMOUNT_MINOR, "and the loser's cached debt says the same");
    audit(&c.st).expect("both sides of the book are ceiling-sized and the audit must still agree");
}

/// Fill `debtor`'s book with live claims until their cached debt is exactly
/// `target`, written straight into state. What the probes below are about is
/// the arithmetic over a book the alphabet can reach, not the sixteen thousand
/// bonded acceptances that would reach it.
fn fill_book(c: &mut Chain, debtor: MemberId, creditor: MemberId, target: u64) {
    let mut owed = c.st.members[&debtor].debt_out;
    while owed < target {
        let amount = k::MAX_AMOUNT_MINOR.min(target - owed);
        let id = c.st.next_contract;
        c.st.next_contract += 1;
        c.st.contracts.insert(
            id,
            Contract {
                id,
                debtor,
                creditor,
                outstanding: amount,
                original: amount,
                maturity_epoch: u64::MAX,
                status: ContractStatus::Active,
                created_epoch: 0,
                accepted_epoch: 0,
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
                owed: Owed::Creditor,
                lent: 0,
                send: None,
            },
        );
        owed += amount;
    }
    c.st.members.get_mut(&debtor).unwrap().debt_out = owed;
}

/// **The ingress bound is per amount and the conservation sum is over a SET.**
/// The ceiling bounds one obligation; nothing bounds how many of them a debtor
/// may accept, so a book of sixteen thousand ceiling-sized claims across two
/// debtors carries more minor units than a `u64` holds while every single row
/// is legal. Summed in `u64` that is a panic inside `commit_block_unchecked`
/// on a ledger with nothing wrong with it; summed in `u128` it is arithmetic,
/// and an overflow anywhere under it can only ever be a `Violation` — the
/// fail-stop the engine already ends its loop on, with the reason named.
///
/// The other half is what happens at the top of one debtor's own book, which
/// IS a `u64`: a claim arriving on a full debtor is refused rather than
/// wrapping, and refused before the write that would otherwise stand alone —
/// the reservation a purchase takes.
#[test]
fn a_book_too_large_for_a_u64_sum_is_still_audited() {
    let mut c = unbonded(&[SEED], 4);
    let (cr, d1, d2) = (1u64, 2u64, 3u64);
    // Backed first, and settled, so the acceptance at the end of this probe is
    // one the community can find a reservation for.
    c.back(0, d1, SEED);
    // One debtor a hundred units short of the top, the other filled with whole
    // ceiling-sized rows. Together they carry more than a `u64` counts.
    fill_book(&mut c, d1, cr, u64::MAX - 99);
    fill_book(&mut c, d2, cr, u64::MAX - (u64::MAX % k::MAX_AMOUNT_MINOR));
    let total = c.st.contracts.values().map(|x| x.outstanding as u128).sum::<u128>();
    assert!(total > u64::MAX as u128, "the fixture's own arithmetic: {total} against {}", u64::MAX);
    audit(&c.st).expect("a book larger than a u64 is legal, and the audit must say so rather than die");

    // A hundred units of room left, and a real acceptance of more than that.
    // The debtor is backed, so the reservation this would take is one the
    // community can find — which is what makes the ORDER matter: the refusal
    // has to come before it, or the ledger holds flow for an obligation that
    // does not exist.
    assert!(c.cap(d1) > 100.0, "the reservation this acceptance asks for is available: {}", c.cap(d1));
    let reserved = c.st.reserved.clone();
    c.err(
        Tx::Sale {
            seller: Party::Member(cr),
            buyer: Party::Member(d1),
            amount: 100.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(cr as usize), key(d1 as usize)],
        ET_CTR_BAD_AMOUNT,
    );
    assert_eq!(c.st.reserved, reserved, "a refused obligation reserves nothing");
    assert_eq!(c.st.members[&d1].debt_out, u64::MAX - 99, "and the book did not move");
}

/// **A re-denomination keeps every hold a flow.** Two routes merging on one
/// arc, a seed member's own seed and an inflow through it, floor to one unit
/// less together than apart on a third of pairs; floored arc by arc the hold
/// then sends a unit out of a node it never took in, the pool it is unpinned
/// into is a unit nobody draws, and invariant 2 halts every validator on a
/// lawful ceremony. Scaled route by route the hold stays a flow exactly. The
/// scene is the fuzz's seed 30 reduced by hand: honest traffic, a factor
/// inside the band.
///
/// Mutation that bites: floor the hold arc by arc in `rescale_held`; the
/// enacting assent fails the audit with the pool not conserved at member 1.
#[test]
fn a_re_denomination_keeps_every_hold_a_flow() {
    let mut c = Chain::founded_with(&[2500.0, 1000.0], 2);
    c.back(0, 1, 2500.0);
    c.back(1, 2, 1000.0);
    c.back(1, 3, 1000.0);
    c.lend(0, 3, 655.5);
    c.lend(0, 2, 2000.0);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 5, den: 4 } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert!(c.st.proposals[&pid].enacted, "the fixture must actually re-denominate");
    audit(&c.st).expect("every hold is still a flow and the pool is conserved");
}

/// **A factor the book cannot carry is refused at both doors.** The ceiling
/// bounds one amount and nothing bounds how many a debtor carries, so a book a
/// hundred units short of a `u64` is legal (the probe above); scaled by three
/// halves it is not a `u64` any more, and `rescale` recounts each debtor's
/// cached debt from its rows into one. So the factor is refused where the unit
/// guard is: at the proposal, and at the assent that would enact it, before
/// that assent is recorded. A downward factor over the same book is admitted.
///
/// Mutation that bites: drop `book_survives` from both doors and recount
/// `rescale`'s sum in `u64`; the enacting assent panics on the overflow.
#[test]
fn a_re_denomination_the_book_cannot_carry_is_refused_at_both_doors() {
    // Bonded: the unit guard refuses every re-denomination of a community
    // whose bond fraction is zero, and this probe is about the other guard.
    let mut c = Chain::founded_with(&[SEED], 4).cold_audit_only();
    let (cr, d) = (1u64, 2u64);
    // Proposed over a book the factor can carry; the book grows before the
    // assent that would enact it.
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 3, den: 2 } }, &[key(0)]);
    fill_book(&mut c, d, cr, u64::MAX - 99);
    audit(&c.st).expect("a book at the top of a u64 is legal");
    c.err(Tx::Assent { member: 0, proposal: pid }, &[key(0)], ET_GOV_BAND);
    assert!(!c.st.proposals[&pid].assents.contains(&0), "a refused assent is not recorded");
    assert!(c.st.params.last_redenom_epoch.is_none(), "and nothing was re-denominated");
    // The same factor proposed over the book is refused at the door.
    c.err(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 3, den: 2 } }, &[key(0)], ET_GOV_BAND);
    // Down, the recount shrinks, and the re-denomination enacts.
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 2, den: 3 } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert!(c.st.proposals[&pid].enacted, "the fixture must actually re-denominate");
    audit(&c.st).expect("the book scaled down is still audited");
}

/// **Past both doors the recount saturates and the audit names it; nothing
/// panics.** A book written straight into state, as no proposal admits, and
/// scaled up by `rescale` itself: with `overflow-checks` on, a `u64` recount is
/// a panic under every validator at the same height; counted in `u128` the
/// cache saturates, and the audit's own `u128` recount refuses the state with
/// the debtor named — the fail-stop the engine ends its loop on, with a reason.
///
/// Mutation that bites: recount `rescale`'s sum in `u64`; this probe panics
/// instead of reading a `Violation`.
#[test]
fn a_recount_past_a_u64_is_a_violation_and_not_a_panic() {
    let mut c = Chain::founded_with(&[SEED], 4).cold_audit_only();
    let (cr, d) = (1u64, 2u64);
    fill_book(&mut c, d, cr, u64::MAX - 99);
    audit(&c.st).expect("legal before");
    assert!(!c.st.book_survives(1.5), "the fixture's own arithmetic: three halves of it is not a u64");
    c.st.rescale(1.5);
    let v = audit(&c.st).expect_err("a cache that cannot hold the book is a violation");
    assert!(format!("{v:?}").contains(&format!("member {d}")), "the violation names the debtor: {v:?}");
}

/// **A seed is an accepted liability, and the roll is a sum of them.** The
/// per-amendment rate bound says how fast the roll may grow; it says nothing
/// about where it stops, and compounding at β reaches any figure given epochs.
/// So the ceiling is asked of the ROLL, not only of the amendment: an
/// amendment the rate would admit is refused when the seed it lands on could
/// no longer be named.
#[test]
fn a_seed_amendment_that_would_carry_the_roll_past_the_ceiling_is_refused() {
    // Two founders holding the ceiling between them, and an author with
    // nothing — the arrival §Governance is written for.
    let half = State::from_minor(k::MAX_AMOUNT_MINOR / 2);
    let mut c = Chain::founded_with(&[half, half], 1);
    let want = edet_state::seed::headroom(&c.st);
    assert!(want > 0.0, "the rate alone would admit {want}, so the refusal below is the ceiling's");

    // Refused where it is proposed: the sum only grows, so no epoch could
    // admit it, and nobody is asked to assent to it.
    let next = c.st.next_proposal;
    c.err(
        Tx::Propose { author: 2, kind: ProposalKind::SeedAmendment { amount: want } },
        &[key(2), key(0)],
        ET_SEED_RATE,
    );
    assert_eq!(c.st.next_proposal, next, "and no row is left to assent to");
    assert_eq!(c.st.seed_members[&0], k::MAX_AMOUNT_MINOR / 2, "and the roll did not move");

    // The counterfactual: the same shape of amendment on a roll with room
    // under the ceiling enacts, so what refused above was the ceiling and not
    // the machinery.
    let quarter = State::from_minor(k::MAX_AMOUNT_MINOR / 4);
    let mut c = Chain::founded_with(&[quarter, quarter], 1);
    let want = edet_state::seed::headroom(&c.st);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 2, kind: ProposalKind::SeedAmendment { amount: want } }, &[key(2), key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
    assert!(c.st.proposals[&pid].enacted, "an amendment inside the ceiling carries");
    assert_eq!(c.st.seed_members[&2], State::to_minor(want), "and the author's seed is what it endorsed");
}

/// **A panel's terms move with the unit, all three bounds of them.** An award
/// is the median of the attestations, capped by the ceiling and by the amount
/// the panel was consented for; the ceiling and the attestations were rescaled
/// and the amount was not, so after a re-denomination by 3/2 the third bound
/// sat in the old unit and capped every award at two thirds of what the panel
/// was agreed for.
///
/// Mutation that bites: drop `a.amount` from `State::rescale`.
#[test]
fn a_redenomination_moves_every_bound_an_award_is_held_to() {
    let mut c = Chain::founded(1, 3);
    let (d, cr, arbiter) = (1, 2, 3);
    c.back(0, cr, SEED);
    let cid = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(cr),
            buyer: Party::Member(d),
            amount: 300.0,
            maturity_epochs: MATURITY,
            arb: Some(ArbTermsWire {
                arbiters: [arbiter].into_iter().collect(),
                quorum: 1,
                window_epochs: 60,
                award_cap: 300.0,
            }),
            offline: None,
        },
        &[key(d as usize), key(cr as usize)],
    );
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 3, den: 2 } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert!(c.st.proposals[&pid].enacted);
    let terms = c.st.contracts[&cid].arb.clone().expect("the panel");
    assert_eq!(terms.award_cap, State::to_minor(450.0));
    assert_eq!(terms.amount, State::to_minor(450.0), "the amount the panel binds is in the new unit too");

    // An arbiter attesting the whole original, in the new unit, is awarded it.
    c.ok(Tx::ArbAttest { contract: cid, arbiter, amount: 450.0 }, &[key(arbiter as usize)]);
    c.goto(c.st.contracts[&cid].created_epoch + 61);
    let award =
        c.st.contracts
            .values()
            .find(|x| x.debtor == cr && x.creditor == d)
            .expect("the award, seller to buyer");
    assert_eq!(award.original, State::to_minor(450.0));
}

/// **A minted award moves with the unit, as its terms do.** The ceiling and
/// the amount on the terms floor by the factor (above), and so does the award
/// the panel minted under them: it stays within both, and the views serve it
/// in the unit in force, beside the award row the factor scaled too.
///
/// Mutation that bites: leave `arb_award` out of `State::rescale`; the audit's
/// bound in `invariants::amounts_row` halts the enacting assent (300.00
/// against a ceiling of 200.00), and the upward factor's figure is 300.00.
#[test]
fn a_redenomination_moves_a_minted_award_with_its_terms() {
    for (num, den, want) in [(2u64, 3u64, 200.0), (3, 2, 450.0)] {
        let mut c = Chain::founded(1, 3);
        let (d, cr, arbiter) = (1, 2, 3);
        c.back(0, cr, SEED);
        let cid = c.st.next_contract;
        c.ok(
            Tx::Sale {
                seller: Party::Member(cr),
                buyer: Party::Member(d),
                amount: 300.0,
                maturity_epochs: MATURITY,
                arb: Some(ArbTermsWire {
                    arbiters: [arbiter].into_iter().collect(),
                    quorum: 1,
                    window_epochs: 60,
                    award_cap: 300.0,
                }),
                offline: None,
            },
            &[key(d as usize), key(cr as usize)],
        );
        c.ok(Tx::ArbAttest { contract: cid, arbiter, amount: 300.0 }, &[key(arbiter as usize)]);
        c.goto(c.st.contracts[&cid].created_epoch + 61);
        assert_eq!(c.st.contracts[&cid].arb_award, State::to_minor(300.0), "the panel awarded the whole");

        let pid = c.st.next_proposal;
        c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num, den } }, &[key(0)]);
        c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
        assert!(c.st.proposals[&pid].enacted);
        let row = &c.st.contracts[&cid];
        assert_eq!(row.arb.as_ref().expect("the panel").award_cap, State::to_minor(want));
        assert_eq!(row.arb_award, State::to_minor(want), "the award in the new unit, at {num}/{den}");
        audit(&c.st).expect("the ledger is legal after the factor");
    }
}

/// **A forfeit the factor floors to nothing leaves no entry**, and the row it
/// pinned retires like any empty row. The entry is what keeps a forfeited row
/// on the ledger (`apply::retire_empty_rows`): one worth nothing kept the row
/// for good while withholding nothing from its headroom.
///
/// Mutation that bites: drop the `retain` after the forfeits are scaled in
/// `State::rescale`; the audit's "forfeit reserve of nothing" halts the
/// enacting assent, and with the audit clause gone too the row is never
/// retired.
#[test]
fn a_forfeit_floored_to_nothing_leaves_no_entry_and_its_row_retires() {
    let mut c = Chain::founded(1, 3);
    let (gone, kept) = (2, 3);
    c.st.forfeit_reserve.insert(gone, 1);
    c.st.forfeit_reserve.insert(kept, 3);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 2, den: 3 } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert!(c.st.proposals[&pid].enacted);
    assert!(
        !c.st.forfeit_reserve.contains_key(&gone),
        "two thirds of a minor unit floor to nothing, and the entry goes"
    );
    assert_eq!(c.st.forfeit_reserve.get(&kept), Some(&2), "a forfeit that survives the floor stays");
    c.goto(c.st.members[&gone].joined_epoch + k::ROW_RETENTION_EPOCHS + 1);
    let found = c.st.members[&gone]
        .empty_since
        .expect("nothing pins the row, and it is found empty");
    c.goto(found + edet_state::count::EXIT_DELAY_EPOCHS);
    assert!(!c.st.members.contains_key(&gone), "nothing pins the row, and it retires");
    assert!(c.st.members.contains_key(&kept), "the forfeit that stands still pins its own");
}

/// **An open seed amendment's rise moves with the unit**, as an open rate
/// vote's does: the seed members assented to a figure in the unit in force,
/// and left as it was it would enact the same number in another one. On the
/// grid and floored, like the seeds it would join.
///
/// Mutation that bites: leave `SeedAmendment` out of the open votes `State::rescale`
/// scales; the amendment still asks 100.01.
#[test]
fn a_redenomination_moves_an_open_seed_amendment_with_the_unit() {
    let mut c = Chain::founded(3, 2);
    let amendment = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::SeedAmendment { amount: 100.01 } }, &[key(0)]);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 1, kind: ProposalKind::Redenominate { num: 2, den: 3 } }, &[key(1)]);
    c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
    c.ok(Tx::Assent { member: 2, proposal: pid }, &[key(2)]);
    assert!(c.st.proposals[&pid].enacted);
    assert!(!c.st.proposals[&amendment].enacted, "the amendment is still open");
    match c.st.proposals[&amendment].kind {
        ProposalKind::SeedAmendment { amount } => {
            assert_eq!(State::to_minor(amount), 6_667, "10,001 minor units at two thirds floor to 6,667")
        }
        ref other => panic!("the amendment became {other:?}"),
    }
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

/// Enact a re-denomination by `num / den` with the sole founder's assent.
fn redenominate(c: &mut Chain, num: u64, den: u64) {
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num, den } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert!(c.st.proposals[&pid].enacted, "the fixture must actually re-denominate");
}

/// D defaults on 0.02 covered over two routes of one minor unit, and the levy
/// is on. Returns the chain, D and the piece.
fn a_cent_default_over_two_routes() -> (Chain, MemberId, ContractId) {
    let (u, a, b, d, x) = (0u64, 1u64, 2u64, 3u64, 4u64);
    let mut c = Chain::founded(1, 4);
    c.st.params.lapse = true;
    c.back(u, a, 1000.0);
    c.back(u, b, 1000.0);
    c.back(u, x, 100.0);
    c.back(a, d, 0.02);
    c.back(b, d, 0.02);
    c.goto(1);
    assert_eq!(c.st.edges.get(&(a as usize, d as usize)).copied(), Some(1), "one epoch of decay leaves a unit");
    assert_eq!(c.st.edges.get(&(b as usize, d as usize)).copied(), Some(1));
    let row = sell(&mut c, x, d, 0.02, MATURITY);
    assert!(c.st.contracts[&row].covered && c.st.contracts[&row].covered_part() == 2, "two routes of a unit");
    c.goto(MATURITY + 2);
    assert_eq!(c.st.contracts[&row].status, ContractStatus::Expired);
    assert_eq!(c.st.contracts[&row].creditor, u, "subrogated to the seed member");
    (c, d, row)
}

/// **A levy after a re-denomination lends the leg beside a piece that holds
/// nothing.** A cent-sized default covered over two routes of one minor unit;
/// a lawful downward re-denomination inside the leg's term floors both routes
/// away, so the piece holds nothing and is uncovered, its leg of a unit
/// standing beside it. When the leg falls due the levy lends it: the leg is
/// the seed member's own, owed back to the levy and in default, uncovered and
/// holding nothing as a leg always is, so no row owed back to the levy is ever
/// asked to hold what the unit cannot carry; the piece stays the seed member's
/// claim on the defaulter, uncovered, paired with the leg. The audit agrees at
/// that boundary and the one after.
///
/// Mutation that bites: close the leg at the levy (`pay_down` and
/// `close_if_paid` in place of the flip to `Owed::Levy` in
/// `sale::levy_legs`); the seed member owes the levy nothing.
#[test]
fn a_levy_after_a_re_denomination_lends_the_leg_beside_a_piece_that_holds_nothing() {
    let (mut c, d, row) = a_cent_default_over_two_routes();
    let u = 0u64;
    redenominate(&mut c, 61, 100);
    let piece = c.st.contracts[&row].clone();
    assert!(!piece.covered && piece.outstanding == 1 && piece.uncovered == 1, "floored to nothing held: {piece:?}");
    assert!(c.st.members[&u].legs.iter().any(|&(_, p)| p == row), "the piece keeps its leg pair");
    let leg = c.st.members[&u].legs[0].0;
    let due = c.st.contracts[&leg].maturity_epoch;
    c.goto(due + 1);
    let l = c.st.contracts[&leg].clone();
    assert_eq!(
        (l.owed, l.status, l.outstanding, l.covered, l.holds()),
        (Owed::Levy, ContractStatus::Expired, 1, false, 0),
        "the levy lent the leg, which the seed member owes back: {l:?}"
    );
    assert_eq!(c.st.members[&u].rep.open_default, 1, "in default on its own record");
    let piece = c.st.contracts[&row].clone();
    assert_eq!(
        (piece.status, piece.owed, piece.creditor, piece.outstanding),
        (ContractStatus::Expired, Owed::Creditor, u, 1),
        "the piece is the seed member's claim on the defaulter still: {piece:?}"
    );
    c.goto(due + 2);
    assert_eq!(c.st.members[&u].legs, vec![(leg, row)], "the pair stands while the leg owes");
    assert_eq!(c.st.members[&d].rep.open_default, 1, "and the defaulter's book is what its rows say");
    audit(&c.st).expect("and the audit agrees");
}

/// **A leg keeps its pair when a re-denomination floors its piece below it.**
/// D defaults on 1,000 covered over four routes of 250; a re-denomination by
/// two thirds inside the leg's term floors each route by its fraction, so the
/// piece owes 666.64 and its leg 666.66. D pays the piece whole by selling:
/// the piece closes, its payment pays the leg as much, and the leg owes the
/// two units the flooring left. The pair stands while the leg owes, its closed
/// piece kept on the book for it; the levy lends the two units, one a boundary,
/// once the leg falls due, a leg owed back to the levy that is still the leg of its pair;
/// and once the seed member pays it the boundary forgets the pair. Forgotten
/// when the piece closed instead, the levy would lend a leg no pair names, and
/// the audit, which holds every leg owed back to the levy to its pair, would
/// halt every validator at that boundary.
///
/// Mutation that bites: forget a pair once either row closes in
/// `apply::drop_settled_legs`; the audit refuses the boundary of the levy.
#[test]
fn a_leg_keeps_its_pair_when_a_re_denomination_floors_its_piece_below_it() {
    let (u, d, x) = (0u64, 5u64, 6u64);
    let mut c = Chain::founded(1, 6);
    c.st.params.lapse = true;
    for m in 1..=4u64 {
        c.back(u, m, 1000.0);
    }
    for m in 1..=4u64 {
        c.back(m, d, 250.0);
    }
    let row = sell(&mut c, x, d, 1000.0, MATURITY);
    let r = c.st.contracts[&row].clone();
    assert!(r.covered && r.uncovered == 0, "covered whole: {r:?}");
    c.default_on(row);
    let held = &c.st.contracts[&row].held;
    assert_eq!(held.edges.len(), 8, "pinned at the default over four routes of 250: {held:?}");
    let leg = c.st.members[&u].legs[0].0;
    assert_eq!(c.st.contracts[&leg].outstanding, State::to_minor(1000.0), "the seed member owes the whole leg");
    redenominate(&mut c, 2, 3);
    let (piece_owed, leg_owed) = (c.st.contracts[&row].outstanding, c.st.contracts[&leg].outstanding);
    assert_eq!((piece_owed, leg_owed), (66_664, 66_666), "the piece floored below its leg");

    sell(&mut c, d, x, State::from_minor(piece_owed), 0);
    assert_eq!(c.st.contracts[&row].status, ContractStatus::Cured, "D paid its piece whole");
    assert_eq!(c.st.contracts[&leg].outstanding, 2, "which paid the leg as much, and left what the flooring left");
    c.goto(c.st.epoch + 1);
    assert_eq!(c.st.members[&u].legs, vec![(leg, row)], "the pair stands while the leg owes");
    assert!(c.st.contracts.contains_key(&row), "and its closed piece is kept for it");

    let due = c.st.contracts[&leg].maturity_epoch;
    c.goto(due + 1);
    let l = c.st.contracts[&leg].clone();
    assert_eq!((l.owed, l.lent), (Owed::Community, 1), "a unit a boundary, the leg being under a term's units");
    audit(&c.st).expect("a leg the levy has lent in part is the leg of its pair too");
    c.goto(due + 2);
    let l = c.st.contracts[&leg].clone();
    assert_eq!((l.owed, l.status, l.outstanding), (Owed::Levy, ContractStatus::Expired, 2), "the levy lent it");
    assert_eq!(c.st.members[&u].legs, vec![(leg, row)], "still the leg of its pair");
    audit(&c.st).expect("which the audit asks of every leg owed back to the levy");

    // The seed member sells to a member it backs, on the member's cover.
    sell(&mut c, u, 1, State::from_minor(2), MATURITY);
    assert_eq!(c.st.contracts[&leg].status, ContractStatus::Cured, "the seed member paid it back");
    c.goto(c.st.epoch + 1);
    assert!(c.st.members[&u].legs.is_empty(), "and the boundary forgot the pair");
    assert_eq!((c.st.members[&u].rep.open_default, c.st.members[&d].rep.open_default), (0, 0));
}

/// **What a debtor has in default is counted from its rows at every
/// re-denomination.** Two defaulted IOUs of 0.03 each: at 0.61 each floors to a
/// unit, two in all, while the figure scaled on its own floors 3.66 units to
/// three — a unit of default left behind on a book that has none.
/// Repaid in kind, the rows close, the residue would stay, and `Exit` would
/// refuse the debtor for a default it no longer has. Counted from the rows,
/// the audit holds the figure to them exactly and the debtor leaves.
///
/// Mutation that bites: scale `open_default` in `State::rescale` instead of
/// counting it; the audit refuses the re-denomination.
#[test]
fn what_a_debtor_has_in_default_is_counted_from_its_rows_at_a_re_denomination() {
    let (d, x, y) = (1u64, 2u64, 3u64);
    let mut c = Chain::founded(1, 3);
    c.back(0, x, 100.0);
    c.back(0, y, 100.0);
    sell(&mut c, x, d, 0.03, MATURITY);
    sell(&mut c, y, d, 0.03, MATURITY);
    c.goto(MATURITY + 2);
    assert_eq!(c.st.members[&d].rep.open_default, 6, "two IOUs in default");
    redenominate(&mut c, 61, 100);
    assert_eq!(c.st.members[&d].rep.open_default, 2, "each row floors to a unit, and the figure is their sum");
    c.ok(Tx::repayment(d, x, 0.01), &[key(d as usize), key(x as usize)]);
    c.ok(Tx::repayment(d, y, 0.01), &[key(d as usize), key(y as usize)]);
    assert_eq!(c.st.members[&d].rep.open_default, 0, "repaid in kind, nothing is left in default");
    c.goto(c.st.epoch + 2);
    c.ask_to_leave(d, &[key(d as usize)]);
    c.ok(Tx::Exit { member: d }, &[key(d as usize)]);
    assert_eq!(c.st.members[&d].status, MemberStatus::Exited, "and the debtor leaves");
}

/// **A factor the seeds cannot carry is refused at both doors.** One founder
/// declaring half a `u64` of minor units — a roll only upward re-denominations
/// reach — and two re-denominations by three halves proposed together: each
/// carries the seed on its own, and the first enacts. Three halves again would
/// take the declaration past a `u64`, where `rescale` saturates it in place
/// and the next vote's sum of the roll overflows under every validator, so the
/// second is refused at the assent that would enact it, before the assent is
/// recorded, and the same factor is refused where it is proposed. Down, it
/// enacts.
///
/// Mutation that bites: drop `seeds_survive` from both doors; the second
/// assent enacts and saturates the declaration in place at the top of a
/// `u64`, where a second seed member would overflow the roll's sum at the
/// next vote.
#[test]
fn a_re_denomination_the_seeds_cannot_carry_is_refused_at_both_doors() {
    let mut st = State::default();
    st.add_seed_member(vec![key(0)], SEED).expect("founder");
    st.new_account(vec![key(1)]);
    st.seed_members.insert(0, u64::MAX / 2);
    st.params.lapse = false;
    let mut c = Chain(common::Driver::new(st));
    let first = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 3, den: 2 } }, &[key(0)]);
    let second = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 3, den: 2 } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: first }, &[key(0)]);
    assert!(c.st.proposals[&first].enacted, "three halves of half a u64 is a u64");
    c.goto(c.st.epoch + c.st.params.gov_cooldown_epochs + 1);
    c.err(Tx::Assent { member: 0, proposal: second }, &[key(0)], ET_GOV_BAND);
    assert!(!c.st.proposals[&second].assents.contains(&0), "a refused assent is not recorded");
    c.err(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 3, den: 2 } }, &[key(0)], ET_GOV_BAND);
    assert!(c.st.seed_members[&0] < u64::MAX, "and the declaration never saturated");
    redenominate(&mut c, 2, 3);
    assert_eq!(c.st.external_seed(), State::from_minor(c.st.seed_members[&0]), "down, the roll is summed as before");
}

/// **Holds summing past a `u64` are a violation the audit names, never a
/// panic before it reports.** Two covered claims on two debtors, each holding
/// the whole of a `u64` on one seed member's arc: each row is consistent on
/// its own, and what invariant 2 sums for that seed arc is twice a `u64`. The
/// definition counts in `u128`, so the state is refused with the clause
/// named; summed in `u64` under `overflow-checks`, the audit itself panics,
/// on every validator, before saying why.
///
/// Mutation that bites: sum invariant 2's holds in `u64`; this panics.
#[test]
fn holds_summing_past_a_u64_are_a_violation_and_not_a_panic() {
    let mut c = Chain::founded(1, 3);
    for (id, debtor) in [(0u64, 1u64), (1, 2)] {
        let row = Contract {
            id,
            debtor,
            creditor: 3,
            outstanding: u64::MAX,
            original: u64::MAX,
            maturity_epoch: 30,
            status: ContractStatus::Active,
            created_epoch: 0,
            accepted_epoch: 0,
            owed: Owed::Creditor,
            covered: true,
            uncovered: 0,
            held: edet_kernel::flow::Held { edges: Vec::new(), seed: vec![(0, u64::MAX)] },
            pooled: 0,
            sources: Vec::new(),
            guarantor: None,
            arb: None,
            arb_attestations: Default::default(),
            arb_awarded: false,
            arb_award: 0,
            lent: 0,
            send: None,
        };
        c.st.contracts.insert(id, row);
        c.st.members.get_mut(&debtor).expect("debtor").debt_out = u64::MAX;
    }
    c.st.next_contract = 2;
    c.st.committed.insert(0, u64::MAX);
    let v = audit(&c.st).expect_err("a book no u64 holds is a violation");
    assert!(format!("{v:?}").contains("invariant 2"), "named by the clause that sums it: {v:?}");
}

/// **The chain's term is held to its floor wherever a state is audited**, so
/// a genesis written by hand below `MIN_TERM_EPOCHS` is refused where the store
/// opens rather than at the first merged part. At a term of nothing the bound
/// on a holder's parts is one, and the first credit that merges a part past
/// its stamp halts every validator.
///
/// Mutation that bites: drop the term clause from `invariants::audit_inner`;
/// the state under the floor audits clean.
#[test]
fn a_term_under_the_floor_is_refused_where_the_state_is_audited() {
    let mut c = Chain::founded(1, 1);
    c.st.params.min_maturity_epochs = k::MIN_TERM_EPOCHS;
    audit(&c.st).expect("the floor itself is a term");
    for term in [0, k::MIN_TERM_EPOCHS - 1] {
        c.st.params.min_maturity_epochs = term;
        let v = audit(&c.st).expect_err("under the floor");
        assert!(format!("{v:?}").contains("term"), "the term is named: {v:?}");
    }
}

/// **A pooled claim the pool does not deliver keeps what it says it draws.**
/// D's covered purchase draws 100.00 on the pool; the pool is then emptied by
/// hand, so it no longer carries D's draw, and D pays half down. The
/// withdrawal finds nothing, so nothing moves: the row still says it draws
/// 100.00, the pool still holds nothing, and the audit names the row that no
/// longer agrees with its own debt. Shrunk anyway, the row would agree with
/// its debt and hide a pool that is no flow behind it.
///
/// Mutation that bites: ignore `withdraw_pooled`'s `None` in `apply::rehold`;
/// the row says it draws 50.00 the pool never gave back.
#[test]
fn a_pooled_claim_the_pool_does_not_deliver_keeps_what_it_says_it_draws() {
    let (d, s) = (1u64, 2u64);
    let mut c = Chain::founded(1, 2);
    c.back(0, d, 500.0);
    let row = sell(&mut c, s, d, 100.0, MATURITY);
    assert_eq!(c.st.contracts[&row].pooled, State::to_minor(100.0), "drawn on the pool");
    c.st.pool_reserved.clear();
    c.st.pool_committed.clear();
    let pay = Tx::Sale {
        seller: Party::Member(d),
        buyer: Party::Member(s),
        amount: 50.0,
        maturity_epochs: 0,
        arb: None,
        offline: None,
    };
    let epoch = c.st.epoch;
    edet_state::apply(
        &mut c.st,
        pay,
        [0xAB; 32],
        epoch + 5,
        &[key(d as usize), key(s as usize)],
        k::epoch_start(epoch),
    )
    .expect("the payment applies");
    let r = c.st.contracts[&row].clone();
    assert_eq!((r.outstanding, r.pooled), (State::to_minor(50.0), State::to_minor(100.0)), "nothing withdrawn: {r:?}");
    let v = audit(&c.st).expect_err("a row that disagrees with its own debt");
    assert!(format!("{v:?}").contains(&format!("contract {row}")), "the row is named: {v:?}");
}

/// A factor inside the band and as far down as it goes: `e^-0.5` is 0.60653,
/// so a unit times this floors to nothing and two units to one.
const DOWN: (u64, u64) = (6_066, 10_000);

/// **A row a re-denomination floors to nothing closes, as a paid one does,
/// and the parties it named retire.** An IOU of two minor units, due well past
/// two cooldowns; two downward steps at the band's edge floor it to one and
/// then to nothing. Closed at the second (Settled, owing and holding nothing),
/// it is pruned with every closed row once its retention has run, and then
/// nothing names either party: the debtor retires, and so does the creditor
/// once its own backing is under the establishment floor. Left live at nothing, the sweep would
/// never mark it (it owes no more than dust) nor prune it (it is not closed),
/// so it would be hashed into every root and name both parties for ever.
///
/// Mutation that bites: drop the close in `State::rescale`; the row stays
/// Active at nothing past its retention, and neither party ever retires.
#[test]
fn a_row_a_re_denomination_floors_to_nothing_closes_and_its_parties_retire() {
    let (x, d) = (1u64, 2u64);
    let mut c = Chain::founded(1, 2);
    // A fast fade, so the creditor's own backing falls under the
    // establishment floor inside the scene and the row is the one thing that
    // could still name it.
    c.st.params.stake_decay = 977.0;
    c.back(0, x, 500.0);
    let row = sell(&mut c, x, d, 0.02, 300);
    let r = c.st.contracts[&row].clone();
    assert_eq!((r.status, r.outstanding, r.covered), (ContractStatus::Active, 2, false), "an IOU of two units");
    redenominate(&mut c, DOWN.0, DOWN.1);
    assert_eq!(c.st.contracts[&row].outstanding, 1, "the first step floors it to one");
    c.goto(c.st.epoch + c.st.params.gov_cooldown_epochs + 1);
    redenominate(&mut c, DOWN.0, DOWN.1);
    let r = c.st.contracts[&row].clone();
    assert_eq!(
        (r.status, r.outstanding, r.uncovered, r.holds()),
        (ContractStatus::Settled, 0, 0, 0),
        "the second floors it to nothing, and it closes: {r:?}"
    );
    assert_eq!(c.st.members[&d].debt_out, 0, "and the debtor owes nothing");

    c.goto(r.created_epoch + k::CLOSED_RETENTION_EPOCHS + 1);
    assert!(!c.st.contracts.contains_key(&row), "pruned with every closed row");
    c.goto(c.st.epoch + 200);
    assert!(!c.st.members.contains_key(&d), "nothing names the debtor, and it is retired");
    assert!(!c.st.members.contains_key(&x), "nor the creditor, whose backing is under the floor");
    audit(&c.st).expect("and the audit agrees");
}

/// **A leg a re-denomination floors to nothing closes, and its pair is
/// forgotten.** A cent-sized default over two routes of one minor unit: a
/// first downward step leaves its leg at a unit, which the levy lends when it
/// falls due, so it is in default and owed back to the levy; the second floors
/// the leg and its piece to nothing. Both close as paid rows in default do,
/// Cured, nothing is left in default on either record, and the next boundary
/// forgets the pair, its leg paid.
///
/// Mutation that bites: drop the close in `State::rescale`; the leg stays
/// owed back to the levy at nothing, in default for ever.
#[test]
fn a_leg_a_re_denomination_floors_to_nothing_closes_and_its_pair_is_forgotten() {
    let (mut c, d, row) = a_cent_default_over_two_routes();
    let u = 0u64;
    redenominate(&mut c, 61, 100);
    let leg = c.st.members[&u].legs[0].0;
    assert_eq!(c.st.contracts[&leg].outstanding, 1, "a leg of a unit");
    let due = c.st.contracts[&leg].maturity_epoch;
    let next = c.st.epoch + c.st.params.gov_cooldown_epochs + 1;
    c.goto(next.max(due + 1));
    assert_eq!(c.st.contracts[&leg].owed, Owed::Levy, "lent by the levy, and in default");
    redenominate(&mut c, DOWN.0, DOWN.1);
    let (l, p) = (c.st.contracts[&leg].clone(), c.st.contracts[&row].clone());
    assert_eq!((l.status, l.outstanding), (ContractStatus::Cured, 0), "the leg closes: {l:?}");
    assert_eq!((p.status, p.outstanding), (ContractStatus::Cured, 0), "and so does its piece: {p:?}");
    assert_eq!((c.st.members[&u].rep.open_default, c.st.members[&d].rep.open_default), (0, 0));
    c.goto(c.st.epoch + 1);
    assert!(c.st.members[&u].legs.is_empty(), "the boundary forgets the pair, its leg paid");
    audit(&c.st).expect("and the audit agrees");
}

/// **A stake of 1.00 halves in a year through the ledger, and its part below a
/// unit scales with it.** U backs D for 1.00. A hundred boundaries at the
/// genesis 0.998 leave 0.81 and the part below it (100 x 0.998^100 = 81.86
/// units); a re-denomination by three halves scales the two as one, 122.79,
/// so the stake reads 1.22 where flooring the reading alone gave 1.21; and at
/// the year the stake still reads more than half of what it was, every
/// boundary audited. Floored to whole units an epoch, the stake of 1.00 was
/// gone at epoch 100.
///
/// Mutation that bites: drop the part in `State::rescale` (scale the reading
/// alone); the stake reads 1.21.
#[test]
fn a_stake_of_one_unit_halves_in_a_year_and_its_part_scales_with_it() {
    let (u, d) = (0usize, 1usize);
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, 1.0);
    assert_eq!(c.st.edges.get(&(u, d)).copied(), Some(100));
    let e0 = c.st.epoch;
    c.goto(e0 + 100);
    assert_eq!(c.st.edges.get(&(u, d)).copied(), Some(81), "a hundred boundaries: 81.86 units, read as 81");
    assert!(c.st.edges.parts().get(&(u, d)).is_some_and(|&p| p > 850_000), "and the part below it carried");
    redenominate(&mut c, 3, 2);
    assert_eq!(c.st.edges.get(&(u, d)).copied(), Some(122), "scaled as one quantity: 122.79");
    c.goto(e0 + 346);
    let w = c.st.edges.get(&(u, d)).copied().unwrap_or(0);
    assert!(w * 2 >= 150, "at the year it still reads half of its 1.50 or more: {w}");
    audit(&c.st).expect("and the audit agrees");
}

// ------------------------------------- a re-denomination meets a mixed row --

/// A community of four founders, each declaring 25.60 with the unit at 25.60,
/// and a debtor backed by the first for 25.60 that then buys `covered +
/// uncovered` from the last: one row, its covered part on the hold and the rest
/// an IOU on the debtor's own signature.
fn a_mixed_row(covered: u64, uncovered: u64) -> (Chain, ContractId) {
    let mut c = Chain::founded_with(&[25.60, 25.60, 25.60, 25.60], 2);
    c.st.params.v_base = 25.6;
    let (d, cr) = (4, 5);
    c.back(0, d, State::from_minor(covered));
    let cid = c.lend(cr, d, State::from_minor(covered + uncovered));
    let x = &c.st.contracts[&cid];
    assert_eq!((x.original, x.outstanding), (covered + uncovered, covered + uncovered), "booked whole");
    assert_eq!(x.uncovered, uncovered, "its IOU part is what capacity did not reach");
    assert_eq!(x.holds(), covered, "and its hold is the rest");
    (c, cid)
}

/// Enact a re-denomination by `num / den` with the four founders' assents.
fn redenominate_by_vote(c: &mut Chain, num: u64, den: u64) {
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num, den } }, &[key(0)]);
    for founder in 0..4u64 {
        if c.st.proposals[&pid].enacted {
            break;
        }
        c.ok(Tx::Assent { member: founder, proposal: pid }, &[key(founder as usize)]);
    }
    assert!(c.st.proposals[&pid].enacted, "the fixture must actually re-denominate");
}

/// **A claim owes no more than it was booked at, through a re-denomination
/// that floors the whole and the parts apart.** A covered row of 25.60 with
/// 2.90 uncovered is booked at 28.50; by 7/10 the whole floors to 19.94 where
/// the hold (17.92) and the IOU (2.03) floor to a sum of 19.95. The audit's
/// `outstanding <= original` met the row as it was left, and the enacting
/// assent of a legal vote halted every replica.
///
/// Mutation that bites: drop the `original` raise in `State::rescale`; the
/// enacting assent panics on `1995 owed of 1994 booked`.
#[test]
fn a_governed_re_denomination_by_seven_tenths_meets_a_mixed_row() {
    let (mut c, cid) = a_mixed_row(2560, 290);
    redenominate_by_vote(&mut c, 7, 10);
    let x = &c.st.contracts[&cid];
    assert_eq!((x.holds(), x.uncovered), (1792, 203), "the parts floor apart");
    assert_eq!(x.outstanding, 1995, "and the row owes their sum");
    assert!(x.original >= x.outstanding, "booked at no less than it owes: {}", x.original);
    audit(&c.st).expect("the ledger a legal vote left audits clean");
}

/// **The same over the grid**: covered and uncovered amounts of every size
/// that matters, against the factors a vote names, audited after each.
#[test]
fn a_mixed_row_audits_clean_after_every_factor_in_the_grid() {
    let amounts: Vec<u64> = (1..=60u64).map(|i| 400 + i * 35).chain([2560, 2480, 99, 41]).collect();
    let uncovered: Vec<u64> = (1..=40u64).map(|i| i * 13 + 1).chain([290, 1, 2, 3]).collect();
    let factors = [(7u64, 10u64), (2, 3), (3, 2), (9, 8), (1, 2), (2, 1)];
    let mut rows = 0u64;
    for &(num, den) in &factors {
        for &cov in &amounts {
            for &unc in &uncovered {
                let (mut c, cid) = a_mixed_row(cov, unc);
                c.st.rescale(num as f64 / den as f64);
                audit(&c.st).unwrap_or_else(|v| {
                    panic!("{cov} covered and {unc} uncovered by {num}/{den} broke an invariant: {v:?}")
                });
                let x = &c.st.contracts[&cid];
                assert!(x.outstanding <= x.original, "{cov}+{unc} at {num}/{den}");
                rows += 1;
            }
        }
    }
    assert!(rows > 10_000, "the grid is the grid: {rows}");
}

/// A ledger holding a legal instance of every stored fact the audit asks about
/// beside the amounts: a mixed row, a two-arc covered row, bonds still held, a
/// relief kept for a beneficiary that left, a minted award, an assent that
/// outlived its seed, and two validators with a consensus key and a power each.
fn a_ledger_holding_every_fact_the_audit_asks_after() -> Chain {
    let mut c = Chain::founded(4, 8);
    c.st.params.lapse = true;
    c.st.params.fade_terms = 4.0;
    let end = 4 * k::MIN_MATURITY_EPOCHS;
    // A relief the holder keeps for a beneficiary that left: S's part ran down
    // into B's debt, then B exited.
    let (s, b) = (5u64, 6u64);
    c.back(0, b, 500.0);
    c.back(0, s, 100.0);
    c.ok(Tx::ListBeneficiaries { supporter: s, entries: vec![(b, 1.0)] }, &[key(s as usize)]);
    let made = c.st.epoch;
    c.ok(
        Tx::Sale {
            seller: Party::Member(s),
            buyer: Party::Member(b),
            amount: 100.0,
            maturity_epochs: end + 30,
            arb: None,
            offline: None,
        },
        &[key(s as usize), key(b as usize)],
    );
    c.goto(made + end);
    c.ask_to_leave(b, &[key(b as usize)]);
    c.ok(Tx::Exit { member: b }, &[key(b as usize)]);
    assert!(c.st.members[&s].relieved.contains_key(&b), "a relief kept for a member that left");
    // A minted award.
    let (d, cr, arbiter) = (7u64, 8u64, 9u64);
    c.back(0, cr, 2000.0);
    let cid = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(cr),
            buyer: Party::Member(d),
            amount: 300.0,
            maturity_epochs: MATURITY,
            arb: Some(ArbTermsWire {
                arbiters: [arbiter].into_iter().collect(),
                quorum: 1,
                window_epochs: 60,
                award_cap: 300.0,
            }),
            offline: None,
        },
        &[key(d as usize), key(cr as usize)],
    );
    c.ok(Tx::ArbAttest { contract: cid, arbiter, amount: 300.0 }, &[key(arbiter as usize)]);
    c.goto(c.st.contracts[&cid].created_epoch + 61);
    assert!(c.st.contracts[&cid].arb_award > 0, "a minted award");
    // An assent that outlived its seed.
    let leaver = 3u64;
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } }, &[key(0)]);
    c.ok(Tx::Assent { member: leaver, proposal: pid }, &[key(leaver as usize)]);
    c.ok(Tx::DeclareSeed { member: leaver, seed: 0.0 }, &[key(leaver as usize)]);
    // Two validators.
    c.validator(1).validator(2);
    // A mixed row, and a two-arc covered row, both live and both with a term
    // that ends inside the scene, so the default follows the re-denomination.
    let (m, n) = (10u64, 11u64);
    c.back(1, m, 700.0);
    c.lend(n, m, 713.37);
    c.back(2, d, 333.33);
    c.back(1, d, 111.11);
    c.lend(cr, d, 401.01);
    assert!(c.st.contracts.values().any(|x| x.uncovered > 0 && x.covered), "a mixed row is live");
    // Bonds still held, on release epochs past the one the ledger stands at.
    let now = c.st.epoch;
    c.st.members.get_mut(&m).expect("the buyer").bonds = [(now + 3, 777), (now + 9, 1_001)].into();
    c
}

/// **Every stored fact the audit was taught to ask after survives a
/// re-denomination.** The ten clauses that compare a stored fact with nothing
/// else (`invariants::tallies_row`, `amounts_row`, `proposals_hold`,
/// `seed_roll_fits`, `validator_power`, the consensus key's owner) are each
/// met by a legal instance and every factor a vote may name, and the ledger
/// is then run through its default and a fade under the audit.
#[test]
fn every_stored_fact_the_audit_asks_after_survives_every_factor() {
    let base = a_ledger_holding_every_fact_the_audit_asks_after();
    audit(&base.st).expect("the scene is legal before any factor");
    let factors = [(7u64, 10u64), (2, 3), (3, 2), (9, 8), (1, 2), (2, 1), (1, 3), (3, 1), (99, 100), (101, 100)];
    for (num, den) in factors {
        let mut c = base.clone_for_control();
        c.st.rescale(num as f64 / den as f64);
        audit(&c.st).unwrap_or_else(|v| panic!("by {num}/{den}: {v:?}"));
        let at = c.st.epoch;
        c.goto(at + 2 * k::MIN_MATURITY_EPOCHS + MATURITY);
        audit(&c.st).unwrap_or_else(|v| panic!("by {num}/{den}, a default and a fade later: {v:?}"));
        assert!(
            c.st.contracts.values().any(|x| x.status == ContractStatus::Expired),
            "by {num}/{den}: the mixed row fell due after the factor"
        );
    }
}

/// **A row in default, and the pieces and legs it wrote, meet every factor.**
/// A covered row over two arcs with an IOU part falls due, the seed members
/// step in (a piece each, a leg each, the creditor's remnant), and the ledger
/// is then re-denominated and run through the levy under the audit: the pieces
/// are covered rows booked at the amount they hold, which the rescale reads off
/// their floored holds.
#[test]
fn a_defaulted_mixed_row_meets_every_factor() {
    let factors = [(7u64, 10u64), (2, 3), (3, 2), (9, 8), (1, 2), (2, 1), (1, 3), (99, 100)];
    let mut rows = 0u64;
    for (a, b, over) in [(2560u64, 0u64, 290u64), (1999, 2001, 7), (1000, 1001, 1500), (3333, 777, 1234), (500, 499, 3)]
    {
        for &(num, den) in &factors {
            for first_default in [true, false] {
                let mut c = Chain::founded_with(&[40.0, 40.0], 3);
                c.st.params.v_base = 40.0;
                c.st.params.lapse = true;
                let (d, cr) = (2u64, 3u64);
                c.back(0, d, State::from_minor(a.min(3_900)));
                if b > 0 {
                    c.back(1, d, State::from_minor(b));
                }
                let reach = a.min(3_900) + b;
                let cid = c.lend(cr, d, State::from_minor(reach + over));
                assert!(c.st.contracts[&cid].uncovered > 0 && c.st.contracts[&cid].covered);
                if first_default {
                    c.default_on(cid);
                }
                c.st.rescale(num as f64 / den as f64);
                audit(&c.st).unwrap_or_else(|v| panic!("{a}+{b}+{over} by {num}/{den} ({first_default}): {v:?}"));
                if !first_default {
                    c.default_on(cid);
                }
                let at = c.st.epoch;
                c.goto(at + 3 * k::MIN_MATURITY_EPOCHS);
                audit(&c.st)
                    .unwrap_or_else(|v| panic!("{a}+{b}+{over} by {num}/{den}, the levy ({first_default}): {v:?}"));
                rows += 1;
            }
        }
    }
    assert_eq!(rows, 80);
}
