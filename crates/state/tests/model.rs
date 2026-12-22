//! The model, driven through the transition function.
//!
//! `crates/kernel` proves the arithmetic. What is proved here is that the
//! state layer DRIVES it correctly: that acceptance reserves, that settlement
//! is the exact inverse, that a default holds its flow, that the two floors
//! bind, and that §Verification's invariants hold over sets after every transition.
//!
//! Every test ends by auditing the whole state. A property that holds in the
//! scene it was written for and breaks the ledger elsewhere is not a property.

mod common;

use common::{key, repay_tx, Chain, MATURITY, SEED};
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

// ------------------------------------------------------------- the model --

/// A fresh key is worth exactly zero, and needs no rule to say so. Account
/// creation grants nothing, so there is nothing to approve.
#[test]
fn a_fresh_key_is_worth_nothing() {
    let c = Chain::founded(6, 2);
    assert_eq!(c.cap(6), 0.0);
    assert_eq!(c.st.capacity_of_set(&[6, 7]), 0.0);
}

/// The bootstrap, end to end: the first trade is UNCOVERED (nobody has been
/// backed yet, so there is no flow to reserve), it settles, and the settlement
/// is what creates capacity. Capacity is the residue of trade, never its
/// precondition — which is why a community whose accounts all start at zero
/// does not deadlock.
#[test]
fn the_first_trade_is_uncovered_and_creates_the_standing_for_the_second() {
    let mut c = Chain::founded(1, 1);
    let (u, m) = (0, 1);
    let first = c.lend(u, m, 400.0);
    assert!(!c.st.contracts[&first].covered, "nothing backs the newcomer yet, so nothing is reserved");
    assert_eq!(c.st.committed_total(), 0.0);

    c.repay(first, 400.0);
    assert_eq!(c.cap(m), 400.0, "the settlement is what conferred standing");

    // And now the same trade is covered, because there is flow to reserve.
    let second = c.lend(u, m, 400.0);
    assert!(c.st.contracts[&second].covered);
    assert_eq!(c.st.committed_total(), 400.0, "covered credit is the flow drawn through the seed members");
    assert_eq!(c.cap(m), 0.0, "and it is held: a unit of standing backs one obligation at a time");
}

/// Standing runs creditor → debtor, so it is evidence of having OWED and paid.
/// A member who only ever delivers accumulates none of it, however much they
/// deliver and to however many people who have it.
#[test]
fn selling_confers_nothing_on_the_seller() {
    let mut c = Chain::founded(1, 3);
    let (u, buyer, seller) = (0, 1, 2);
    // Give the buyer real standing first.
    let bootstrap = c.lend(u, buyer, SEED);
    c.repay(bootstrap, SEED);
    assert_eq!(c.cap(buyer), SEED);

    // Now the seller delivers, over and over, to somebody well backed.
    for _ in 0..20 {
        let sale = c.lend(seller, buyer, 100.0);
        c.repay(sale, 100.0);
    }
    assert_eq!(c.cap(seller), 0.0, "2000 of settled sales are worth nothing to the seller");

    // One honoured purchase, and the picture changes at once.
    let purchase = c.lend(buyer, seller, 100.0);
    c.repay(purchase, 100.0);
    assert!(c.cap(seller) > 0.0, "one honoured debt confers standing immediately");
}

/// Wash trading confers nothing, and there is nothing to detect: an edge is
/// capped by what the creditor may confer, so between two accounts that may
/// confer nothing every settlement stakes exactly zero.
#[test]
fn wash_trading_creates_nothing() {
    let mut c = Chain::founded(1, 2);
    let (u, a, b) = (0, 1, 2);
    for who in [a, b] {
        let boot = c.lend(u, who, SEED);
        c.repay(boot, SEED);
    }
    let before = c.st.gross_capacity_of_set(&[a, b]);
    assert_eq!(before, SEED, "both are fully backed, by one seed");

    // Now trade between themselves, as hard as they can, forever.
    for _ in 0..20 {
        let x = c.lend(a, b, 1000.0);
        c.repay(x, 1000.0);
        let y = c.lend(b, a, 1000.0);
        c.repay(y, 1000.0);
    }
    assert!(c.st.edges.contains_key(&(a as usize, b as usize)), "the internal edges are real");
    assert_eq!(
        c.st.gross_capacity_of_set(&[a, b]),
        before,
        "and worth exactly nothing: internal edges never cross the set's own boundary"
    );
    // Individually too — the peak rule means repeating a cycle raises nothing.
    assert_eq!(c.cap(a), SEED);
    assert_eq!(c.cap(b), SEED);
}

/// **The set form, which is the security statement.** One seed member backing
/// k debtors lends ONE seed in total, however many of them there are — and
/// this is the exact scene a per-account check passes in every time.
#[test]
fn one_seed_is_lent_once_however_many_debtors_share_it() {
    for k in [2usize, 5, 20] {
        let mut c = Chain::founded(1, k);
        let debtors: Vec<MemberId> = (1..=k as MemberId).collect();
        // Back each of them to the hilt, through a settled first trade.
        for &d in &debtors {
            let boot = c.lend(0, d, SEED);
            c.repay(boot, SEED);
            assert_eq!(c.cap(d), SEED, "each of them individually looks fully backed");
        }
        assert_eq!(c.st.capacity_of_set(&debtors), SEED, "k={k}: but together, one seed");

        // Now draw. The total covered must be one seed, not k of them.
        for &d in &debtors {
            c.lend(0, d, SEED);
        }
        assert_eq!(c.st.committed_total(), SEED, "k={k}: one seed, lent once");
    }
}

/// Settlement gives back exactly what acceptance took — including the upstream
/// half of a multi-hop path. Crediting only the arcs incident to the debtor
/// stranded those forever, so settling an obligation destroyed capacity that
/// nothing was behind.
#[test]
fn settling_a_multi_hop_obligation_gives_the_whole_path_back() {
    let mut c = Chain::founded(1, 2);
    let (u, m1, m2) = (0, 1, 2);
    let a = c.lend(u, m1, SEED);
    c.repay(a, SEED);
    let b = c.lend(m1, m2, SEED);
    c.repay(b, SEED);
    assert_eq!(c.cap(m2), SEED, "standing propagates undiminished");

    let deep = c.lend(u, m2, SEED);
    assert!(c.st.contracts[&deep].covered);
    assert_eq!(c.st.hold_of(&c.st.contracts[&deep]).edges.len(), 2, "both hops are held");
    assert_eq!(c.cap(m2), 0.0);

    c.repay(deep, SEED);
    assert_eq!(c.st.reserved_total(), 0.0, "and both hops come back");
    assert_eq!(c.st.committed_total(), 0.0);
    assert_eq!(c.cap(m2), SEED, "settling must not destroy capacity");
}

/// Partial settlement re-holds exactly what is still owed. The old obligation
/// is released whole and a fresh one taken for the remainder, so `Σ committed`
/// tracks the book exactly rather than approximately.
#[test]
fn partial_settlement_holds_exactly_what_is_still_owed() {
    let mut c = Chain::founded(1, 1);
    let (u, m) = (0, 1);
    let boot = c.lend(u, m, SEED);
    c.repay(boot, SEED);

    let live = c.lend(u, m, 2000.0);
    assert_eq!(c.st.committed_total(), 2000.0);
    c.repay(live, 500.0);
    assert_eq!(c.st.committed_total(), 1500.0, "exactly the remainder, not a share of the original");
    assert_eq!(c.cap(m), 1000.0);
    c.repay(live, 1500.0);
    assert_eq!(c.st.committed_total(), 0.0);
    assert_eq!(c.cap(m), SEED);
}

/// **A default does not release the flow it committed.** That one line is the
/// whole sanction: the defaulter's standing stays consumed by the debt they
/// did not pay, so stealing costs the thief exactly what they hold, once, and
/// cannot be repeated.
#[test]
fn a_default_does_not_give_the_flow_back() {
    let mut c = Chain::founded(1, 1);
    let (u, m) = (0, 1);
    let boot = c.lend(u, m, SEED);
    c.repay(boot, SEED);
    let bad = c.lend(u, m, SEED);
    assert_eq!(c.st.committed_total(), SEED);

    c.default_on(bad);
    assert_eq!(c.st.contracts[&bad].status, ContractStatus::Expired);
    assert_eq!(c.st.committed_total(), SEED, "the flow a defaulter took stays taken");
    assert_eq!(c.cap(m), 0.0, "so their capacity does not come back, and they cannot do it again");

    // Curing is the only way out, and it releases in step with what is paid.
    c.ok(repay_tx(&c.st, bad, SEED), &[key(u as usize), key(m as usize)]);
    assert_eq!(c.st.committed_total(), 0.0);
    assert_eq!(c.cap(m), SEED);
}

// ------------------------------------------------------------ the floors --

/// **A declaration cannot be raised at all**, whatever the declarer's own
/// capacity. A seed is seated by a ceremony — genesis, or a §Governance
/// amendment — and this transition may only lower one.
///
/// Capping it by the declarer's CAPACITY has the argument that the
/// cap is what keeps a declared seed from being a free signature: an account
/// nobody backs has capacity zero and may declare exactly zero. True, and not
/// enough. Capacity is what the community conferred, so a declaration against
/// it is a promise made on the strength of another promise — and the
/// what a coalition does with a chain of them is 204,800 of ledger-labelled
/// COVERED credit issued to sybils it controls, against an external seed of
/// 100. So the cap is a refusal instead.
#[test]
fn a_declaration_cannot_be_raised_by_any_amount_of_capacity() {
    let mut c = Chain::founded(1, 1);
    let (u, m) = (0, 1);
    // Refused TWICE over, and the outer refusal is the older one: a
    // seed raise is bonded, so a key nobody backs cannot even pay to ask.
    assert_eq!(
        c.apply(Tx::DeclareSeed { member: m, seed: 1.0 }, &[key(m as usize)]),
        Err(Error(ET_BOND_EXHAUSTED)),
        "zero is absorbing: a key nobody backs cannot even afford to declare"
    );

    // And on its own merits, once it can afford to ask: backed above the
    // establishment floor, so the write gate admits the question and the
    // declaration itself is what refuses it.
    let seed = c.lend(u, m, c.st.params.v_base * 0.1);
    let amount = c.outstanding(seed);
    c.repay(seed, amount);
    assert_eq!(
        c.apply(Tx::DeclareSeed { member: m, seed: 1000.0 }, &[key(m as usize)]),
        Err(Error(ET_SED_ABOVE_CAPACITY)),
        "a declaration above what the community has put behind you is refused on its merits"
    );

    // And with the capacity in hand, which is the half that changed: the
    // community has put 1000 behind them, and it buys not one unit of seed.
    let boot = c.lend(u, m, 1000.0);
    c.repay(boot, 1000.0);
    assert_eq!(c.cap(m), 1000.0);
    for want in [1000.01, 1000.0, 1.0] {
        assert_eq!(
            c.apply(Tx::DeclareSeed { member: m, seed: want }, &[key(m as usize)]),
            Err(Error(ET_SED_ABOVE_CAPACITY)),
            "a raise to {want} against a capacity of 1000 is still a raise"
        );
    }
    assert_eq!(c.st.seed_members.get(&m), None, "and they are not a seed member");
    assert_eq!(c.st.conferrable(m), 1000.0, "what they may confer is their capacity, which is not a seed");
    // The founder, who IS one, confers the seed the ceremony seated rather
    // than the capacity nobody has given them.
    assert_eq!(c.cap(u), 0.0);
    assert_eq!(c.st.conferrable(u), SEED, "a seed member confers their seed, not their capacity");
}

/// A withdrawal is floored at the flow committed through it (§Stability). Without the
/// floor, one of six seed members leaving a fully drawn community left
/// capacity 12,500 against 15,000 outstanding — the cut bound broken outright.
#[test]
fn a_seed_cannot_be_withdrawn_under_live_credit() {
    let mut c = Chain::founded(1, 1);
    let (u, m) = (0, 1);
    let boot = c.lend(u, m, SEED);
    c.repay(boot, SEED);
    c.lend(u, m, 2000.0);
    assert_eq!(c.st.seed_floor(u), 200_000, "2000 stands on this seed member");

    assert_eq!(
        c.apply(Tx::DeclareSeed { member: u, seed: 1999.0 }, &[key(u as usize)]),
        Err(Error(ET_SED_BELOW_COMMITTED)),
        "the debt did not shrink because the seed member changed their mind"
    );
    // Down to the floor is legal, and the bound survives it.
    c.ok(Tx::DeclareSeed { member: u, seed: 2000.0 }, &[key(u as usize)]);
    assert_eq!(c.st.committed_total(), 2000.0);
    assert!(c.st.committed_total() <= c.st.capacity_of_set(&[m]) + 2000.0);
}

/// Decay never releases live collateral: the debt did not shrink because the
/// evidence aged, so the collateral behind it may not either.
#[test]
fn decay_cannot_release_live_collateral() {
    let mut c = Chain::founded(1, 1);
    let (u, m) = (0, 1);
    let boot = c.lend(u, m, SEED);
    c.repay(boot, SEED);
    c.lend(u, m, 2000.0);

    // Past the 112 epochs an unrenewed 2,500 takes to fall to 2,000 at the
    // genesis ratio.
    for e in 1..=120 {
        c.goto(e);
        assert_eq!(c.st.committed_total(), 2000.0, "an outstanding obligation keeps its collateral");
    }
    assert_eq!(c.st.edges[&(u as usize, m as usize)], 200_000, "the stake is floored at its reservation");
}

/// **One ledger already hosts many communities, and needs nothing to do it.**
///
/// There is no `Community` object anywhere in the state — only seed members,
/// stakes and accounts. A "community" is a region of the graph, and the
/// boundary between two of them is simply the absence of a path. So two
/// co-ops sharing one chain stay separate by arithmetic: no stake edge joins
/// them, so no flow crosses, so neither seeds the other.
///
/// This is why §Model's boundary is about the TOTAL ORDER and not about the graph,
/// and it is worth stating as a measurement because it decides how much
/// machinery the boundary question actually needs: two communities that expect
/// to trade can simply share a chain, and then there is nothing to bridge and
/// nothing to merge.
#[test]
fn one_chain_hosts_many_communities_with_no_machinery_at_all() {
    let mut c = Chain::founded(2, 6);
    // Seed member 0 backs one co-op, seed member 1 backs the other. Nobody
    // trades across, so no edge ever joins them.
    let bakers: Vec<MemberId> = vec![2, 3, 4];
    let library: Vec<MemberId> = vec![5, 6, 7];
    for &m in &bakers {
        let boot = c.lend(0, m, SEED);
        c.repay(boot, SEED);
    }
    for &m in &library {
        let boot = c.lend(1, m, SEED);
        c.repay(boot, SEED);
    }

    // Each draws on its own seed member and on nobody else's — not by a rule,
    // but because there is no path to the other one.
    assert_eq!(c.st.gross_capacity_of_set(&bakers), SEED);
    assert_eq!(c.st.gross_capacity_of_set(&library), SEED);

    // And the two together are bounded by the two seeds. A coalition
    // spanning BOTH is measured as one set on one chain, which is strictly
    // stronger than what two separate chains can say about each other — a cut
    // over one chain's accounts cannot see a coalition spanning two.
    let both: Vec<MemberId> = bakers.iter().chain(library.iter()).copied().collect();
    assert_eq!(c.st.gross_capacity_of_set(&both), 2.0 * SEED);

    // The moment somebody trades across, the graph joins them — which is what
    // "an economy is emergent" means, and it needs no transition of its own.
    let bridge = c.lend(bakers[0], library[0], 400.0);
    c.repay(bridge, 400.0);
    assert!(
        c.st.gross_capacity_of_set(&library) > SEED,
        "the bakers' seed member now reaches the library, because a path exists"
    );
}

// ------------------------------------------------------------- the spam --

/// **The spam floor is zero.** A ring of free keys trading only with each
/// other writes nothing: no signer has anything to lose, so the bond gate
/// refuses. A per-key free allowance would be the free-signature bound's own
/// defect one layer down — keys are free, so N keys would carry N allowances.
#[test]
fn a_ring_of_free_keys_cannot_write() {
    let mut c = Chain::founded(1, 2);
    let (a, b) = (1, 2);
    assert_eq!(
        c.apply(
            Tx::Sale {
                seller: Party::Member(b),
                buyer: Party::Member(a),
                amount: 10.0,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            &[key(1), key(2)],
        ),
        Err(Error(ET_BOND_EXHAUSTED)),
        "two accounts nobody has backed may not fill the ledger for free"
    );
    assert!(c.st.contracts.is_empty());
}

/// But the newcomer's genuine first trade still goes through, billed to the
/// established counterparty who chose to trade with them — the same cost §Recourse
/// already names, priced at one refundable bond instead of nothing.
#[test]
fn an_established_member_carries_a_newcomer() {
    let mut c = Chain::founded(1, 1);
    let first = c.lend(0, 1, 400.0);
    assert!(!c.st.contracts[&first].covered, "uncovered, as it must be");
    c.repay(first, 400.0);
    assert_eq!(c.cap(1), 400.0);
}

/// **The audit's own probe: invariant 1 must FIRE, and only the set catches
/// it.**
///
/// Every other test in this tree asserts that `audit` PASSES. That is a claim
/// about legal states and says nothing about what the audit detects — an
/// invariant that always returned `Ok` would keep every one of them green. This
/// is the other direction, and it is built by hand because the transition
/// function cannot reach it: `reserve_capacity` is what makes the honest states
/// honest, so a violation has to be written directly into stored state, the way
/// a defect in the transition function would write it.
///
/// The scene is the one §Verification says the family exists for. One seed member's
/// seed funnels through a single intermediary, and two obligations each claim
/// a private final arc while both actually draw on the shared one:
///
/// ```text
///   source --1000--> u --500--> x --500--> d1     each holding 300 of u
///                                --500--> d2
/// ```
///
/// Every singleton passes: the cut into `d1` alone is 500 against 300 drawn.
/// So do invariants 2, 4 and 5 — each reservation is inside its own edge, the
/// committed total is inside the seed, and the book agrees with the cache.
/// The union is what fails: 600 drawn against a cut of 500, because the two
/// obligations were sized against the same 500 twice.
///
/// This also pins the two clauses of `drawn` that are load-bearing. Only seed
/// reaching the set from OUTSIDE counts, and the sum is over every obligation
/// of every account inside — which is the part that indexes
/// the book once instead of re-scanning it per set, and a rewrite whose only
/// gate was "the legal states still pass" would not have been gated at all.
#[test]
fn the_cut_bound_fires_over_a_set_that_every_singleton_clears() {
    use edet_kernel::flow;
    use edet_state::invariants::audit;
    use edet_state::state::State;

    let mut st = State::default();
    let u = st.add_seed_member(vec![key(0)], 10.0).expect("the seed member");
    let x = st.new_account(vec![key(1)]);
    let d1 = st.new_account(vec![key(2)]);
    let d2 = st.new_account(vec![key(3)]);
    let creditor = st.new_account(vec![key(4)]);

    // 10.00 of seed, funnelled through `x` by a 5.00 arc.
    st.edges.insert((u as usize, x as usize), 500);
    st.edges.insert((x as usize, d1 as usize), 500);
    st.edges.insert((x as usize, d2 as usize), 500);

    // Two obligations of 3.00, each recording only its own final arc — so
    // nothing in stored state says the 5.00 into `x` was spent twice.
    let mut book = |debtor: MemberId, last: (usize, usize)| {
        let id = st.next_contract;
        st.next_contract += 1;
        let held = flow::Held { edges: vec![(last, 300)], seed: vec![(u as usize, 300)] };
        st.contracts.insert(
            id,
            Contract {
                id,
                debtor,
                creditor,
                outstanding: State::to_minor(3.0),
                original: State::to_minor(3.0),
                maturity_epoch: st.epoch + MATURITY,
                status: ContractStatus::Active,
                created_epoch: st.epoch,
                accepted_epoch: st.epoch,
                covered: true,
                uncovered: 0,
                held,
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
        st.members.get_mut(&debtor).expect("debtor").debt_out += State::to_minor(3.0);
        *st.reserved.entry(last).or_insert(0) += 300;
        *st.committed.entry(u as usize).or_insert(0) += 300;
    };
    book(d1, (x as usize, d1 as usize));
    book(d2, (x as usize, d2 as usize));

    // Each debtor on its own is comfortably inside its cut, which is why a
    // per-account check passes here and why this scene exists.
    for d in [d1, d2] {
        assert_eq!(st.gross_capacity_of_set(&[d]), 5.0, "the cut into one debtor is the whole funnel");
        assert!(3.0 <= st.gross_capacity_of_set(&[d]), "and 3.00 fits inside it");
    }
    // And the funnel is what the pair share.
    assert_eq!(st.gross_capacity_of_set(&[d1, d2]), 5.0, "two debtors behind one 5.00 arc still share 5.00");

    let v = audit(&st).expect_err("the audit must reject a set drawing 6.00 through a cut of 5.00");
    assert!(v.0.starts_with("invariant 1:"), "it must fail as the CUT BOUND, not as something upstream: {}", v.0);
    assert!(v.0.contains("holds 600 against a cut of 500"), "and it must report both quantities: {}", v.0);

    // Repaying one of them to 2.00 brings the pair back inside the funnel, so
    // the audit is measuring the quantity and not merely refusing the shape.
    let id = *st.contracts.keys().next().expect("a contract");
    let c = st.contracts.get_mut(&id).expect("a contract");
    c.outstanding = State::to_minor(2.0);
    c.held = flow::Held { edges: vec![(c.held.edges[0].0, 200)], seed: vec![(u as usize, 200)] };
    let last = st.contracts[&id].held.edges[0].0;
    st.reserved.insert(last, 200);
    st.committed.insert(u as usize, 500);
    st.members.get_mut(&st.contracts[&id].debtor.clone()).expect("debtor").debt_out = State::to_minor(2.0);
    audit(&st).expect("5.00 drawn through a cut of 5.00 is legal, and the bound is not strict");
}

/// **And the other load-bearing clause of invariant 1, which nothing checked.**
///
/// §Verification names two details as load-bearing and says each was got wrong once. The
/// pristine residual has a probe (`denomination.rs`, the fully drawn community).
/// The second — *only seed reaching the set from OUTSIDE it counts on the
/// left* — had none: deleting the clause outright leaves every test in this
/// workspace green, because in every other scene the seed members are not
/// themselves debtors, so there is never any inside seed to wrongly count.
/// A clause that cannot fail in any fixture is not gated by any of them.
///
/// Here `u2` is both. It seeds `d1` and owes 3.00 of its own to `u1`, so
/// the set of live debtors carrying covered credit contains a seed member:
///
/// ```text
///   source --10.00--> u1 --5.00--> u2 --5.00--> d1
///   source --10.00--> u2  (excluded: u2 is inside the measured set)
/// ```
///
/// A cut over `{u2, d1}` does not measure `u2`'s own seed — `Network::build`
/// drops the source arc of any seed member inside the target set, which is the
/// same clause on the other side, and is what stops a coalition seeding
/// itself. So the left-hand side must drop it too: 3.00 reaching the set from
/// `u1`, against a funnel of 5.00. Counting `u2`'s own 3.00 as well reads 6.00
/// against that same 5.00 and halts a ledger with nothing wrong with it —
/// comparing two different quantities and failing by accident, which is the
/// mirror of §Verification's warning that it would otherwise PASS by accident.
#[test]
fn a_cut_does_not_count_the_seed_of_a_seed_member_inside_the_set() {
    use edet_kernel::flow;
    use edet_state::invariants::audit;
    use edet_state::state::State;

    let mut st = State::default();
    let u1 = st.add_seed_member(vec![key(0)], 10.0).expect("the outside seed member");
    let u2 = st.add_seed_member(vec![key(1)], 10.0).expect("the seed member who also owes");
    let d1 = st.new_account(vec![key(2)]);
    let creditor = st.new_account(vec![key(3)]);

    st.edges.insert((u1 as usize, u2 as usize), 500);
    st.edges.insert((u2 as usize, d1 as usize), 500);

    let mut book = |debtor: MemberId, through: MemberId, arc: (usize, usize)| {
        let id = st.next_contract;
        st.next_contract += 1;
        st.contracts.insert(
            id,
            Contract {
                id,
                debtor,
                creditor,
                outstanding: State::to_minor(3.0),
                original: State::to_minor(3.0),
                maturity_epoch: st.epoch + MATURITY,
                status: ContractStatus::Active,
                created_epoch: st.epoch,
                accepted_epoch: st.epoch,
                covered: true,
                uncovered: 0,
                held: flow::Held { edges: vec![(arc, 300)], seed: vec![(through as usize, 300)] },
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
        st.members.get_mut(&debtor).expect("debtor").debt_out += State::to_minor(3.0);
        *st.reserved.entry(arc).or_insert(0) += 300;
        *st.committed.entry(through as usize).or_insert(0) += 300;
    };
    // `u2` owes through `u1`; `d1` owes through `u2`.
    book(u2, u1, (u1 as usize, u2 as usize));
    book(d1, u2, (u2 as usize, d1 as usize));

    // The set of live debtors carrying covered credit is {u2, d1}, and its cut is the 5.00
    // funnel from `u1` — `u2`'s own 10.00 does not seed a set it is in.
    assert_eq!(
        st.gross_capacity_of_set(&[u2, d1]),
        5.0,
        "a seed member inside the set must not seed it, or the coalition seeds itself"
    );

    // 3.00 reaches that set from outside it. The other 3.00 comes from within,
    // and counting it would read 6.00 against 5.00 and halt this ledger.
    audit(&st).expect("a legal ledger where a seed member is also a debtor must audit clean");
}

// ------------------------------------------------ the audit's own cost --

/// The scene `the_cut_bound_fires_over_a_set_that_every_singleton_clears`
/// builds, stopped one step short of illegal: one 10.00 seed funnelled
/// through `x` by a 5.00 arc, two debtors behind it drawing 2.50 each. Drawn
/// 500 against a cut of 500 — legal, and exactly at the bound, which is where
/// a cached lower bound is worth testing.
fn funnelled_at_the_bound() -> (edet_state::state::State, MemberId, MemberId, MemberId) {
    use edet_kernel::flow;
    use edet_state::state::State;

    let mut st = State::default();
    let u = st.add_seed_member(vec![key(0)], 10.0).expect("the seed member");
    let x = st.new_account(vec![key(1)]);
    let d1 = st.new_account(vec![key(2)]);
    let d2 = st.new_account(vec![key(3)]);
    let creditor = st.new_account(vec![key(4)]);

    st.edges.insert((u as usize, x as usize), 500);
    st.edges.insert((x as usize, d1 as usize), 500);
    st.edges.insert((x as usize, d2 as usize), 500);

    for (debtor, last) in [(d1, (x as usize, d1 as usize)), (d2, (x as usize, d2 as usize))] {
        let id = st.next_contract;
        st.next_contract += 1;
        let held = flow::Held { edges: vec![(last, 250)], seed: vec![(u as usize, 250)] };
        st.contracts.insert(
            id,
            Contract {
                id,
                debtor,
                creditor,
                outstanding: State::to_minor(2.5),
                original: State::to_minor(2.5),
                maturity_epoch: st.epoch + MATURITY,
                status: ContractStatus::Active,
                created_epoch: st.epoch,
                accepted_epoch: st.epoch,
                covered: true,
                uncovered: 0,
                held,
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
        st.members.get_mut(&debtor).expect("debtor").debt_out += State::to_minor(2.5);
        *st.reserved.entry(last).or_insert(0) += 250;
        *st.committed.entry(u as usize).or_insert(0) += 250;
    }
    assert_eq!(st.gross_capacity_of_set(&[d1, d2]), 5.0);
    (st, u, x, d1)
}

/// A small ledger with every kind of row the audit reads two-sidedly: covered
/// and uncovered obligations, a beneficiary listing, a seated newcomer, a
/// consensus key.
fn a_ledger_with_every_row_kind() -> Chain {
    let mut c = Chain::founded(2, 5);
    c.back(0, 2, 1000.0);
    c.back(1, 3, 1000.0);
    // Member 6 has no standing and never sells, so what it buys stays its
    // seller's IOU: a member paid in balance would pay it off at once.
    let (a, b, d) = (c.lend(4, 2, 10.0), c.lend(5, 3, 10.0), c.lend(3, 6, 5.0));
    assert!(c.st.contracts[&a].covered && c.st.contracts[&b].covered && !c.st.contracts[&d].covered);
    // A seed member's own debt, which is a fixed hold beside the pool.
    c.back(0, 1, 1000.0);
    let f = c.lend(4, 1, 10.0);
    assert!(c.st.contracts[&f].covered && c.st.contracts[&f].pooled == 0, "a fixed hold");
    c.ok(Tx::ListBeneficiaries { supporter: 2, entries: vec![(3, 0.5)] }, &[key(2)]);
    let k = common::stranger_key(1);
    c.ok(
        Tx::Sale {
            seller: Party::Member(2),
            buyer: Party::Key(k),
            amount: 1.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[k, key(2)],
    );
    assert!(!c.st.seat_reserved.is_empty(), "the scene must seat a row through a stake");
    // A seat drawn on a buyer: 5 only sells, and 3 owes it.
    let k = common::stranger_key(2);
    c.ok(
        Tx::Sale {
            seller: Party::Member(5),
            buyer: Party::Key(k),
            amount: 1.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[k, key(5)],
    );
    assert_eq!(c.st.members[&3].drawn.len(), 1, "the scene must draw a seat on a buyer");
    // A claim past its debtor's capacity: covered as far as it reaches, the
    // rest its creditor's.
    let p = c.lend(4, 2, 1200.0);
    assert!(c.st.contracts[&p].covered && c.st.contracts[&p].uncovered > 0, "a partly covered row");
    c.validator(1);
    c
}

/// **A block that changed nothing reads nothing**: no cut, no whole audit, no
/// row. What the cache exists for, on a legal ledger.
#[test]
fn a_repeated_audit_over_unchanged_state_reads_nothing() {
    use edet_state::invariants::{audit_with_cache, AuditCache};

    let mut st = a_ledger_with_every_row_kind().st.clone();
    let mut cache = AuditCache::default();
    audit_with_cache(&mut st, &mut cache).expect("the scene is legal");
    let (q, full, rows) = (cache.queries(), cache.full_audits(), cache.rows_examined());
    assert_eq!(full, 1, "the first audit has nothing to lean on and reads the whole state");

    for _ in 0..16 {
        audit_with_cache(&mut st, &mut cache).expect("still legal, and still the same state");
    }
    assert_eq!(cache.queries(), q, "sixteen audits of an unchanged state compute no cut");
    assert_eq!(cache.full_audits(), full, "and read no whole state");
    assert_eq!(cache.rows_examined(), rows, "and examine no row");
}

/// **An ordinary block is audited by the rows it wrote, not by the ledger it
/// wrote them in.** The same covered trade on a ledger of 1,000 accounts and
/// one of 20,000: the commit-path audit examines the same number of rows in
/// both, and runs no whole audit. Before the delta the audit walked every
/// member, edge, obligation and key on every block — 5.6 s at a million
/// accounts, of which the trade itself wrote a dozen rows.
///
/// Mutation that bites: send `audit_with_cache` to the whole audit always;
/// `full_audits` then rises with every block.
#[test]
fn an_ordinary_block_is_audited_by_the_rows_it_wrote() {
    use edet_state::invariants::{audit_with_cache, AuditCache};

    let mut examined = Vec::new();
    for n in [1_000usize, 20_000] {
        let mut st = State::default();
        let u = n / 100;
        for i in 0..u {
            st.add_seed_member(vec![key(i)], 10_000.0).expect("seed_member");
        }
        for i in u..n {
            st.new_account(vec![key(i)]);
        }
        for i in 0..u {
            st.edges.insert((i, u + i), 50_000);
        }
        for c in u..n {
            for j in 1..=4 {
                let d = u + (c - u + j * 7) % (n - u);
                if d != c {
                    st.edges.insert((c, d), 10_000);
                }
            }
        }
        st.begin_block(1_000);
        let mut cache = AuditCache::default();
        audit_with_cache(&mut st, &mut cache).expect("legal");
        let (full, rows) = (cache.full_audits(), cache.rows_examined());

        let debtor = u as u64;
        let mut gate = edet_state::bond::GateCache::default();
        let not_after = st.epoch + 5;
        edet_state::apply_with_cache(
            &mut st,
            Tx::Sale {
                seller: Party::Member(0),
                buyer: Party::Member(debtor),
                amount: 1.0,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            [7u8; 32],
            not_after,
            &[key(0), key(debtor as usize)],
            1_000,
            &mut gate,
        )
        .expect("a covered trade");
        assert!(st.contracts.values().any(|c| c.covered), "the trade must draw covered credit");
        audit_with_cache(&mut st, &mut cache).expect("legal");
        assert_eq!(cache.full_audits(), full, "an ordinary block must not read the whole state ({n} accounts)");
        examined.push(cache.rows_examined() - rows);
    }
    assert_eq!(examined[0], examined[1], "the rows examined must not grow with the ledger: {examined:?}");
    assert!(examined[0] > 0 && examined[0] < 64, "and they are the block's own: {examined:?}");
}

/// **The whole audit refuses a stake whose end has no row**, however the
/// members are read. Four accounts, the third retired as the sweep retires
/// one (its row and its keys gone, its id never reused): a stake naming it,
/// from either end, and a stake naming an id past every row are each refused
/// with the clause and the end named, and a stake between two members is not.
/// Over a dense id space the members are read as a bit per id; with a fifth
/// row seated past a million ids, as their ids in order, and the verdicts are
/// the same.
///
/// Mutations that bite: count every id below the last member as a member
/// (`Known::of` setting every bit up to the span), or take the ids' last
/// entry for a bound (`Known::holds` answering `id <= last`).
#[test]
fn the_whole_audit_refuses_a_stake_whose_end_has_no_row() {
    use edet_state::invariants::audit;
    for sparse in [false, true] {
        let mut st = State::default();
        for i in 0..4 {
            st.new_account(vec![key(i)]);
        }
        let retired = st.members.remove(&2).expect("row 2");
        for k in &retired.keys {
            st.key_index.remove(k);
        }
        if sparse {
            st.next_member = 1 << 20;
            st.new_account(vec![key(4)]);
        }
        st.edges.insert((0, 1), 5);
        audit(&st).expect("a stake between two members");
        for (edge, end) in [((1usize, 2usize), 2usize), ((2, 3), 2), ((3, 999), 999)] {
            let mut bad = st.clone();
            bad.edges.insert(edge, 5);
            let v = audit(&bad).expect_err("a stake naming no row");
            assert_eq!(
                v.0,
                format!("invariant 3: stake edge {}->{} names unknown account {end}", edge.0, edge.1),
                "sparse {sparse}"
            );
        }
    }
}

/// **A row owed to the community is a leg some member keeps, or a purchase's
/// cover with its reservation.** The audit names the third thing, negative
/// debt whose debt nothing reserves and no default of a seed member answers
/// for, as a leg nobody keeps: a purchase that paid its seller cover it could
/// not reserve once booked such a row to its buyer, and the levy lent none of
/// it. The leg of a default whose holder forgets its pair, behind a warm
/// cache, is refused by the cold audit and by the delta alike.
///
/// Mutation that bites: drop `Owed::Community` from the pair clause of
/// `cover_row`.
#[test]
fn a_row_owed_to_the_community_that_no_member_keeps_as_a_leg_is_refused() {
    use edet_state::invariants::{audit, audit_with_cache, AuditCache};

    let (base, _) = a_ledger_with_two_defaults_and_a_guarantee();
    let mut st = base.st.clone();
    let mut cache = AuditCache::default();
    audit_with_cache(&mut st, &mut cache).expect("the scene is legal");
    audit_with_cache(&mut st, &mut cache).expect("and stays legal");
    let (leg, _) = st.members[&0].legs[0];
    let row = &st.contracts[&leg];
    assert!(row.owed == Owed::Community && row.outstanding > 0, "a live leg owed to the community");

    st.members.get_mut(&0).unwrap().legs.retain(|&(l, _)| l != leg);
    let cold = audit(&st).expect_err("a leg nobody keeps");
    assert!(cold.0.contains("is no leg member"), "{}", cold.0);
    let full = cache.full_audits();
    let warm = audit_with_cache(&mut st, &mut cache).expect_err("and the cached audit sees it too");
    assert!(warm.0.contains("is no leg member"), "{}", warm.0);
    assert_eq!(cache.full_audits(), full, "by the delta, not the whole audit");
}

/// **A corrupted row is caught by the delta as by the definition.** One row
/// corrupted at a time, through the journals as any transition writes, behind
/// a warm cache: the cold audit must refuse (or the corruption is not one),
/// the cached audit must refuse too, and — unless the corruption is one the
/// delta hands to the whole audit by design — it must refuse WITHOUT reading
/// the whole state, so what caught it was the delta.
///
/// Mutations that bite, each tried by hand: drop the before-image loops of the
/// listing check (the supporter and the listing removed one side at a time
/// pass), drop the key-side pass of the key index (a removed entry passes),
/// drop the old debtor from the conservation set (a moved debtor passes), drop
/// the arcs a written hold names (a reservation left behind passes).
#[test]
fn a_corrupted_row_is_caught_by_the_delta_as_by_the_definition() {
    use edet_state::invariants::{audit, audit_with_cache, AuditCache};

    let base = a_ledger_with_every_row_kind();
    let mut warm_st = base.st.clone();
    let mut warm = AuditCache::default();
    audit_with_cache(&mut warm_st, &mut warm).expect("the scene is legal");
    audit_with_cache(&mut warm_st, &mut warm).expect("and stays legal");

    let open = |c: &Contract| c.status == ContractStatus::Active && c.outstanding > 0;
    let covered = *warm_st
        .contracts
        .iter()
        .find(|(_, c)| open(c) && c.covered && c.pooled == 0)
        .map(|(id, _)| id)
        .expect("a covered row holding arcs of its own");
    let pooled = *warm_st
        .contracts
        .iter()
        .find(|(_, c)| open(c) && c.pooled > 0)
        .map(|(id, _)| id)
        .expect("a row drawing on the pool");
    let pool_arc = *warm_st.pool_reserved.keys().next().expect("a pooled arc");
    let pool_seed = *warm_st.pool_committed.keys().next().expect("a pooled seed");
    let pooled_debtor = warm_st.contracts[&pooled].debtor;
    let plain = *warm_st
        .contracts
        .iter()
        .find(|(_, c)| open(c) && !c.covered)
        .map(|(id, _)| id)
        .expect("an uncovered row");
    let arc = *warm_st.reserved.keys().next().expect("a reserved arc");
    let partly = *warm_st
        .contracts
        .iter()
        .find(|(_, c)| open(c) && c.covered && c.uncovered > 0)
        .map(|(id, _)| id)
        .expect("a partly covered row");
    let seated = *warm_st
        .members
        .iter()
        .find(|(_, m)| m.seat.is_some())
        .map(|(id, _)| id)
        .expect("a seated row");
    let seat_arc = *warm_st.seat_reserved.keys().next().expect("a seat arc");
    let (drawn_seller, drawn_row) = warm_st.members[&3]
        .drawn
        .iter()
        .next()
        .map(|(&s, &r)| (s, r))
        .expect("a drawn seat");

    let holder = warm_st
        .members
        .values()
        .find(|m| m.pos > 0)
        .map(|m| m.id)
        .expect("a member holding a balance");
    let debtor_row = warm_st.contracts[&plain].debtor;

    type Corruption = (&'static str, bool, Box<dyn Fn(&mut State)>);
    let cases: Vec<Corruption> = vec![
        ("outstanding raised", true, Box::new(move |s| s.contracts.get_mut(&plain).unwrap().outstanding += 1)),
        (
            "debtor is creditor",
            true,
            Box::new(move |s| {
                let c = s.contracts.get_mut(&plain).unwrap();
                c.debtor = c.creditor;
            }),
        ),
        (
            "closed with outstanding",
            true,
            Box::new(move |s| s.contracts.get_mut(&plain).unwrap().status = ContractStatus::Settled),
        ),
        ("debtor moved", true, Box::new(move |s| s.contracts.get_mut(&plain).unwrap().debtor = 5)),
        ("creditor's part raised", true, Box::new(move |s| s.contracts.get_mut(&partly).unwrap().uncovered += 1)),
        ("creditor's part lowered", true, Box::new(move |s| s.contracts.get_mut(&partly).unwrap().uncovered -= 1)),
        ("an uncovered row claims cover", true, Box::new(move |s| s.contracts.get_mut(&plain).unwrap().uncovered -= 1)),
        (
            "a pooled row's own part raised",
            true,
            Box::new(move |s| s.contracts.get_mut(&pooled).unwrap().uncovered += 1),
        ),
        (
            "uncovered past what is owed",
            true,
            Box::new(move |s| {
                let c = s.contracts.get_mut(&plain).unwrap();
                c.uncovered = c.outstanding + 1;
            }),
        ),
        (
            "attestation without terms",
            true,
            Box::new(move |s| {
                s.contracts.get_mut(&plain).unwrap().arb_attestations.insert(1, 1);
            }),
        ),
        (
            "contract removed",
            true,
            Box::new(move |s| {
                s.contracts.remove(&plain);
            }),
        ),
        (
            "covered hold inflated",
            false,
            Box::new(move |s| s.contracts.get_mut(&covered).unwrap().held.edges[0].1 += 1),
        ),
        (
            "covered row closed",
            true,
            Box::new(move |s| {
                let c = s.contracts.get_mut(&covered).unwrap();
                c.status = ContractStatus::Settled;
                c.outstanding = 0;
            }),
        ),
        (
            "cover dropped, seed lowered to match",
            true,
            Box::new(move |s| {
                let c = s.contracts.get_mut(&covered).unwrap();
                c.covered = false;
                let seed = std::mem::take(&mut c.held).seed;
                for (u, a) in seed {
                    *s.committed.get_mut(&u).unwrap() -= a;
                }
                s.committed.retain(|_, v| *v > 0);
            }),
        ),
        ("lent on a row that is no leg", true, Box::new(move |s| s.contracts.get_mut(&plain).unwrap().lent = 1)),
        ("the reserve minted", true, Box::new(move |s| s.recovered += 1)),
        ("pooled draw raised", true, Box::new(move |s| s.contracts.get_mut(&pooled).unwrap().pooled += 1)),
        (
            "pooled draw and debt raised together",
            true,
            Box::new(move |s| {
                let c = s.contracts.get_mut(&pooled).unwrap();
                c.pooled += 1;
                c.outstanding += 1;
                s.members.get_mut(&pooled_debtor).unwrap().debt_out += 1;
            }),
        ),
        (
            "pooled row holds arcs too",
            true,
            Box::new(move |s| {
                s.contracts.get_mut(&pooled).unwrap().held.edges.push((pool_arc, 1));
            }),
        ),
        (
            "pool arc moved with the total",
            true,
            Box::new(move |s| {
                *s.pool_reserved.get_mut(&pool_arc).unwrap() += 1;
                *s.reserved.get_mut(&pool_arc).unwrap() += 1;
            }),
        ),
        (
            "pool arc moved out of the total",
            true,
            Box::new(move |s| {
                *s.pool_reserved.get_mut(&pool_arc).unwrap() -= 1;
            }),
        ),
        (
            "pool seed moved with the total",
            true,
            Box::new(move |s| {
                *s.pool_committed.get_mut(&pool_seed).unwrap() += 1;
                *s.committed.get_mut(&pool_seed).unwrap() += 1;
            }),
        ),
        (
            "a seed member draws on the pool",
            true,
            Box::new(move |s| {
                s.seed_members.insert(pooled_debtor, 1);
            }),
        ),
        (
            "drawn record dropped",
            true,
            Box::new(move |s| {
                s.members.get_mut(&3).unwrap().drawn.clear();
            }),
        ),
        (
            "drawn record names another row",
            true,
            Box::new(move |s| {
                s.members.get_mut(&3).unwrap().drawn.insert(drawn_seller, seated);
            }),
        ),
        (
            "drawn seat loses its seller",
            true,
            Box::new(move |s| {
                s.members.get_mut(&drawn_row).unwrap().seat.as_mut().unwrap().drawn_for = None;
            }),
        ),
        ("cached debt raised", true, Box::new(|s| s.members.get_mut(&4).unwrap().debt_out += 1)),
        (
            "a balance raised with its part",
            true,
            Box::new(move |s| {
                let m = s.members.get_mut(&holder).unwrap();
                m.pos += 1;
                m.pos_parts.last_mut().unwrap().1 += 1;
            }),
        ),
        ("a balance raised without its part", true, Box::new(move |s| s.members.get_mut(&holder).unwrap().pos += 1)),
        (
            "an empty balance part",
            true,
            Box::new(move |s| {
                s.members.get_mut(&holder).unwrap().pos_parts.insert(0, (0, 0));
            }),
        ),
        (
            "a balance beside a debt",
            true,
            Box::new(move |s| {
                let m = s.members.get_mut(&holder).unwrap();
                m.pos -= 1;
                m.pos_parts.last_mut().unwrap().1 -= 1;
                let d = s.members.get_mut(&debtor_row).unwrap();
                d.pos += 1;
                d.pos_parts.push((u64::MAX, 1));
            }),
        ),
        (
            "listing without reverse",
            true,
            Box::new(|s| {
                s.members.get_mut(&4).unwrap().beneficiaries.insert(5, 1.0);
            }),
        ),
        (
            "supporter dropped",
            true,
            Box::new(|s| {
                s.members.get_mut(&3).unwrap().supporters_of.remove(&2);
            }),
        ),
        (
            "listing dropped",
            true,
            Box::new(|s| {
                s.members.get_mut(&2).unwrap().beneficiaries.remove(&3);
            }),
        ),
        ("key not indexed", true, Box::new(|s| s.members.get_mut(&3).unwrap().keys.push([0xAB; 32]))),
        ("keys cleared", true, Box::new(|s| s.members.get_mut(&3).unwrap().keys.clear())),
        (
            "consensus key is a member key",
            true,
            Box::new(|s| s.members.get_mut(&1).unwrap().consensus_key = Some(key(2))),
        ),
        (
            "index entry removed",
            true,
            Box::new(|s| {
                s.key_index.remove(&key(3));
            }),
        ),
        (
            "index misdirected",
            true,
            Box::new(|s| {
                s.key_index.insert(key(3), 4);
            }),
        ),
        (
            "index names a stranger key",
            true,
            Box::new(|s| {
                s.key_index.insert([0xCD; 32], 3);
            }),
        ),
        (
            "index names a consensus key",
            true,
            Box::new(|s| {
                let ck = s.members[&1].consensus_key.unwrap();
                s.key_index.insert(ck, 1);
            }),
        ),
        (
            "empty edge",
            true,
            Box::new(|s| {
                s.edges.insert((4, 5), 0);
            }),
        ),
        (
            "self edge",
            true,
            Box::new(|s| {
                s.edges.insert((4, 4), 1);
            }),
        ),
        (
            "edge names nobody",
            true,
            Box::new(|s| {
                s.edges.insert((4, 999), 1);
            }),
        ),
        (
            "stake below its reservation",
            true,
            Box::new(move |s| {
                let r = s.reserved[&arc];
                s.edges.insert(arc, r - 1);
            }),
        ),
        (
            "reservation nobody holds",
            true,
            Box::new(|s| {
                s.reserved.insert((4, 5), 1);
            }),
        ),
        ("seat arc moved", true, Box::new(move |s| *s.seat_reserved.get_mut(&seat_arc).unwrap() += 1)),
        (
            "seat names nobody",
            true,
            Box::new(move |s| s.members.get_mut(&seated).unwrap().seat.as_mut().unwrap().sponsor = 999),
        ),
        (
            "seat hold not a flow",
            true,
            Box::new(move |s| s.members.get_mut(&seated).unwrap().seat.as_mut().unwrap().held.seed.clear()),
        ),
        (
            "seed member withdrawn",
            true,
            Box::new(|s| {
                s.seed_members.remove(&0);
            }),
        ),
        ("committed raised", true, Box::new(|s| *s.committed.values_mut().next().unwrap() += 1)),
        ("seat committed raised", true, Box::new(|s| *s.seat_committed.values_mut().next().unwrap() += 1)),
        (
            "forfeit for nobody",
            true,
            Box::new(|s| {
                s.forfeit_reserve.insert(999, 1);
            }),
        ),
        (
            "validator without a key",
            true,
            Box::new(|s| {
                s.validators.insert(4, 1);
            }),
        ),
        (
            "member removed",
            false,
            Box::new(|s| {
                s.members.remove(&5);
            }),
        ),
    ];

    for (what, by_delta, corrupt) in cases {
        let mut st = warm_st.clone();
        let mut cache = warm.clone();
        corrupt(&mut st);
        assert!(audit(&st).is_err(), "{what}: the definition must refuse it, or it is not a corruption");
        let full = cache.full_audits();
        assert!(audit_with_cache(&mut st, &mut cache).is_err(), "{what}: the cached audit HID it");
        if by_delta {
            assert_eq!(cache.full_audits(), full, "{what}: caught, but by the whole audit rather than the delta");
        }
    }
}

/// **And the guard that makes that sound: a cut input that FALLS throws the
/// cached value away.**
///
/// This is the probe the whole design rests on. The cached number is a lower
/// bound only while nothing it was measured on has decreased; drop the guard
/// and the memo answers from a graph that no longer exists. Here the funnel is
/// narrowed from 5.00 to 4.00 behind the audit's back — which is exactly the
/// defective transition an audit exists to catch — while the 5.00 already
/// drawn through it stands. Invariants 2, 4 and 5 stay clean, so nothing
/// upstream of the cut bound can catch it either.
#[test]
fn a_lowered_edge_is_not_answered_from_the_memo() {
    use edet_state::invariants::{audit, audit_with_cache, AuditCache};

    let (mut st, u, x, _) = funnelled_at_the_bound();
    let mut cache = AuditCache::default();
    audit_with_cache(&mut st, &mut cache).expect("legal at the bound");
    let before = cache.queries();

    // The funnel narrows. Nothing else moves: the obligations still hold
    // 250 each on their own final arcs, so 2, 4 and 5 are untouched.
    st.edges.insert((u as usize, x as usize), 400);
    assert_eq!(st.gross_capacity_of_set(&[2, 3]), 4.0, "the cut has fallen to 4.00 under 5.00 of drawn credit");

    let cold = audit(&st).expect_err("the cold audit must reject 500 drawn against a cut of 400");
    assert!(cold.0.starts_with("invariant 1:"), "as the cut bound: {}", cold.0);

    let warm = audit_with_cache(&mut st, &mut cache).expect_err("and the cached audit must reject it too");
    assert!(warm.0.starts_with("invariant 1:"), "as the same thing: {}", warm.0);
    assert!(cache.queries() > before, "it must have RECOMPUTED rather than answered from a stale bound");
}

/// The other direction, and the cheap half working as intended: nothing
/// decreased, so the memo stands — but what is drawn has risen past it, and a
/// bound that no longer covers the draw is not a proof. It costs a real query
/// and the audit fires.
#[test]
fn a_risen_draw_past_a_standing_bound_still_costs_a_query() {
    use edet_kernel::flow;
    use edet_state::invariants::{audit_with_cache, AuditCache};

    let (mut st, u, _, d1) = funnelled_at_the_bound();
    let mut cache = AuditCache::default();
    audit_with_cache(&mut st, &mut cache).expect("legal at the bound");
    let before = cache.queries();

    // One debtor draws 0.50 more. No edge and no seed moved, so the guard
    // is satisfied and every cached cut is still valid — and still 500.
    let id = *st
        .contracts
        .iter()
        .find(|(_, c)| c.debtor == d1)
        .map(|(id, _)| id)
        .expect("the first debtor's obligation");
    let c = st.contracts.get_mut(&id).expect("a contract");
    let last = c.held.edges[0].0;
    c.outstanding = State::to_minor(3.0);
    c.original = State::to_minor(3.0);
    c.held = flow::Held { edges: vec![(last, 300)], seed: vec![(u as usize, 300)] };
    st.members.get_mut(&d1).expect("debtor").debt_out = State::to_minor(3.0);
    *st.reserved.get_mut(&last).expect("the arc") = 300;
    *st.committed.get_mut(&(u as usize)).expect("the seed arc") = 550;

    let warm = audit_with_cache(&mut st, &mut cache).expect_err("550 drawn against a cut of 500");
    assert!(warm.0.starts_with("invariant 1:"), "as the cut bound: {}", warm.0);
    assert!(cache.queries() > before, "the bound did not cover the draw, so it had to be measured");
}

/// **A block that draws covered credit computes no cut on the commit path.**
///
/// The draw is covered by the memo or banked by the witness, so the cut bound
/// computes nothing; what used to run anyway was a determinism pair that
/// queried the same map twice — a `BTreeMap` rebuilt in reverse is the same
/// map — at two full maximum flows per block that moved a reservation, 1.7 s
/// of a 5.6 s audit at a million accounts. Determinism across replicas is the
/// state root's: every voter checks a proposal's `app_hash` against its own,
/// and a replica whose query took another path holds another root and stops.
#[test]
fn a_covered_draw_computes_no_cut_on_the_commit_path() {
    let mut c = Chain::founded(1, 3);
    let (u, m, buyer) = (0, 1, 2);
    c.back(u, m, 1000.0);
    let first = c.lend(u, m, 10.0);
    assert!(c.st.contracts[&first].covered);
    let before = c.cache.queries();
    let id = c.lend(buyer, m, 5.0);
    assert!(c.st.contracts[&id].covered, "the draw must be covered to move a reservation");
    assert_eq!(c.cache.queries(), before, "an ordinary covered draw must compute no cut on the commit path");
}

// ------------------------------------- the two modelling questions, closed --

/// **Priority under a binding ceiling: first-come-first-served is the rule,
/// and what it actually rations is measured here rather than described.**
///
/// The open question was who should be covered when utilisation is pinned.
/// The decision is that nothing is added, and this probe is why: what a
/// binding ceiling rations is not credit but COVER, and it rations it by
/// amount: a row is covered as far as the residual reaches and the rest is
/// its creditor's. So with 2.00 of a seed arc left, one row of 3.00 covers
/// 2.00, exactly what three rows of 1.00 cover — first-come, and how a trade
/// is cut into rows decides nothing.
///
/// Order still decides WHO is covered, and that is recorded rather than
/// fixed. A priority
/// rule would be a second answer to "how much may this member owe", which is
/// the shape §Standing's macroprudential brake is refused for; and the three ways to
/// build one all cost more than the artefact: a queue cannot hold a place
/// (an unreserved pledge is exactly what the loss pool was retired for), a
/// reservation that depends on who is asking stops capacity being one number
/// per account and forces the free-signature bound to be restated per class, and a
/// ranking key has to be forge-resistant precisely where a forged one pays.
/// The one key the model already makes expensive is standing, and
/// priority-by-standing serves the best-backed member first.
#[test]
fn a_binding_ceiling_seeds_a_row_as_far_as_it_reaches() {
    // One seed member of 10.00, one member backed to the ceiling.
    //
    // A community whose whole seed is 10.00 has a denomination to match, and
    // says so: `v_base` sets the bond unit and the establishment floor, so a
    // fixture that left it at the genesis 1,000 would be modelling members who
    // cannot afford to write in their own community.
    let mut c = Chain::founded_with(&[10.0], 3);
    c.st.params.v_base = 10.0;
    let (u, m, buyer) = (0, 1, 2);
    c.back(u, m, 10.0);
    assert_eq!(c.cap(m), 10.0);

    // Draw 8.00 of it, leaving 2.00 of headroom.
    let drawn = c.lend(u, m, 8.0);
    assert!(c.st.contracts[&drawn].covered);
    assert_eq!(c.cap(m), 2.0, "2.00 of the arc is left");

    // One row of 3.00 does not fit, and the remaining 2.00 covers 2.00 of it:
    // the ceiling rations the seed's cover, never whole rows.
    let mut big = Chain::founded_with(&[10.0], 3);
    big.st.params.v_base = 10.0;
    big.back(u, m, 10.0);
    big.lend(u, m, 8.0);
    let one = big.lend(buyer, m, 3.0);
    assert_eq!(big.st.contracts[&one].covered_part(), State::to_minor(2.0), "the row takes what is left");
    assert_eq!(big.st.contracts[&one].uncovered, State::to_minor(1.0), "and its creditor risks the rest");
    assert_eq!(big.st.committed_total(), 10.0, "so no part of the arc goes unused");

    // The same 3.00 of trade, split into three rows, draws exactly as much:
    // how a trade is cut into rows no longer decides how much of it is covered.
    let mut split = Chain::founded_with(&[10.0], 3);
    split.st.params.v_base = 10.0;
    split.back(u, m, 10.0);
    split.lend(u, m, 8.0);
    let rows: Vec<ContractId> = (0..3).map(|_| split.lend(buyer, m, 1.0)).collect();
    let covered: usize = rows.iter().filter(|id| split.st.contracts[id].covered).count();
    assert_eq!(covered, 2, "two of the three fit, first-come");
    assert_eq!(split.st.committed_total(), 10.0, "and the arc is fully drawn, as by the one row");
}

/// **An uncovered loss does not touch the creditor's own standing, and that is
/// a decision rather than an omission.**
///
/// The other open question was whether an uncovered loss should touch the creditor's own standing. The answer is no, and the reason is the
/// free-signature bound one layer down: a debtor needs no standing to accept
/// credit, so if defaulting lowered the CREDITOR's capacity, then any key —
/// costing nothing, worth nothing — could destroy a real member's standing by
/// borrowing uncovered and walking away. The sanction would be a weapon handed
/// to the party with nothing to lose, priced at zero, and repeatable.
///
/// The second reason is that it would tax the one act that grows the graph.
/// Settlement is the only writer of a stake, so a creditor's willingness to
/// take a first uncovered risk on a stranger is precisely what confers
/// standing on newcomers; charging them for the ones that fail chills exactly
/// the trade the bootstrap depends on. And the third is evidential: capacity
/// asks whether the community will carry YOUR debt, and losing what one lent to
/// somebody else's default is not evidence about that.
#[test]
fn an_uncovered_default_leaves_the_creditors_standing_alone() {
    // Measured against the COUNTERFACTUAL, because standing decays on its own
    // and a bare before/after would credit the default with the decay. Two
    // identical communities, the same number of epochs walked in each, and the
    // only difference is whether the uncovered claim was ever made.
    let (u, creditor, fresh) = (0, 1, 3);
    let scene = || {
        let mut c = Chain::founded(1, 3);
        c.back(u, creditor, 400.0);
        assert_eq!(c.cap(creditor), 400.0);
        c
    };

    let mut lost = scene();
    // A key that has done nothing borrows beyond any capacity it has — which
    // is zero — so the claim is uncovered and the creditor bears it alone.
    assert_eq!(lost.cap(fresh), 0.0, "it has done nothing, so it is worth nothing");
    let bad = lost.lend(creditor, fresh, 250.0);
    assert!(!lost.st.contracts[&bad].covered, "nothing backs the fresh key, so nothing is reserved");
    lost.default_on(bad);
    assert_eq!(lost.st.contracts[&bad].status, ContractStatus::Expired);

    let mut quiet = scene();
    quiet.goto(lost.st.epoch);

    assert_eq!(
        lost.cap(creditor),
        quiet.cap(creditor),
        "the creditor's standing is what OTHERS put behind them, and nobody withdrew anything"
    );
    // And the free key gained nothing by it either: the attack is refused by
    // costing nothing rather than by being detected.
    assert_eq!(lost.cap(fresh), 0.0);
}

/// **A settlement's stake is capped by what the creditor may confer once the
/// payment has released its reservation**, not by the residual that still
/// holds the obligation being paid.
///
/// One seed member backs A for 100; A backs X and Y for 100 each; Y backs S
/// for 100. X lends S 100, covered: the reservation runs U→A→Y→S and
/// saturates U→A, which is X's only backing. S pays. Read before the release,
/// X's conferrable is the shadow of its own loan — 0.00 — and X earns nothing
/// for a loan it made and was repaid; read after, it is 100.00.
///
/// Mutation that bites: write the stake before `rehold` in `settle`, and the
/// edge X→S is absent.
#[test]
fn a_settlement_stakes_against_the_residual_the_payment_leaves() {
    let mut c = Chain::founded(1, 4);
    let (u, a, x, y, s) = (0, 1, 2, 3, 4);
    c.back(u, a, 100.0);
    c.back(a, x, 100.0);
    c.back(a, y, 100.0);
    c.back(y, s, 100.0);
    assert_eq!(c.cap(s), 100.0, "S is reachable through Y alone");
    assert_eq!(c.cap(x), 100.0, "and X through A alone");

    let loan = c.lend(x, s, 100.0);
    assert!(c.st.contracts[&loan].covered, "S has the capacity, so the loan holds a reservation");
    assert_eq!(c.cap(x), 0.0, "which took U→A, X's only backing");

    c.repay(loan, 100.0);
    assert_eq!(
        c.st.edges.get(&(x as usize, s as usize)).copied(),
        Some(State::to_minor(100.0)),
        "X conferred the full loan on S: the reservation was released before the stake was capped"
    );
    assert_eq!(c.cap(x), 100.0, "and X's own backing is back");
}

// ------------------------------------------------------- the review's probes --

mod final_review_model {
    use super::*;

    /// **Standing is the peak over an obligation's cumulative repayment.** Read
    /// per installment, a member who honoured 1,000 in two halves held a stake
    /// of 500 beside one who paid at once and held 1,000, for the same
    /// evidence; the paper's definition is stated over the obligation.
    ///
    /// Mutation that bites: pass the installment to `discharge_credit`; the
    /// two chains disagree.
    #[test]
    fn standing_is_the_peak_over_an_obligations_cumulative_repayment() {
        let mut c = Chain::founded(1, 2);
        c.back(0, 1, 2_500.0);
        let mut b = c.clone_for_control();
        let ca = c.lend(1, 2, 1_000.0);
        c.repay(ca, 1_000.0);
        let cb = b.lend(1, 2, 1_000.0);
        b.repay(cb, 500.0);
        assert_eq!(b.st.edges.get(&(1, 2)).copied(), Some(State::to_minor(500.0)), "half repaid is half the standing");
        b.repay(cb, 500.0);
        assert_eq!(c.st.edges.get(&(1, 2)), b.st.edges.get(&(1, 2)), "and the whole is the whole");
        assert_eq!((c.cap(2), b.cap(2)), (1_000.0, 1_000.0));
        // The wash bound is untouched: the same obligation again raises nothing.
        for _ in 0..3 {
            let x = c.lend(1, 2, 1_000.0);
            c.repay(x, 1_000.0);
        }
        assert_eq!(c.cap(2), 1_000.0);
    }

    /// **A partial settlement shrinks the hold where it is.** Re-solving it
    /// cost every validator a network build per payment and, on this shape,
    /// moved the hold onto a seed member the solver preferred: D covered by
    /// U_b alone, U_a reaching D since, a payment of 100 — a re-solve answers
    /// `{U_a: 200}`, a shrink `{U_b: 200}`.
    ///
    /// Mutation that bites: release and re-reserve in `rehold` for a live row.
    #[test]
    fn a_partial_settlement_leaves_the_hold_where_it_was() {
        let mut c = Chain::founded(2, 2);
        c.back(1, 2, 300.0);
        let cid = c.lend(3, 2, 300.0);
        assert_eq!(c.st.hold_of(&c.st.contracts[&cid]).seed, vec![(1, 30_000)], "covered by U_b alone");
        c.back(0, 2, 300.0);
        c.repay(cid, 100.0);
        let h = &c.st.hold_of(&c.st.contracts[&cid]);
        assert_eq!(h.seed, vec![(1, 20_000)], "shrunk where it was, never re-solved onto U_a");
        assert_eq!(h.amount(), c.st.contracts[&cid].outstanding, "a covered obligation owes what it holds");
        assert_eq!(c.st.seed_floor(0), 0, "U_a is untouched");
    }
}

/// **The total a region draws does not depend on the order; only who draws
/// it does.** Same gross cut of 200.00 into {X, Y}, X reached through A only
/// and Y through A and B. Y borrowing first takes U→A→Y, the shortest route;
/// X then finds A full, and the pool moves Y's flow onto U→B→Y to make room
/// (`flow::reserve_pooled`). Before the pool a hold was never moved, and Y
/// first left the region at 100.00 of its 200.00.
///
/// Mutation that bites: drop the second phase of `Network::flow_all`.
#[test]
fn the_total_a_region_draws_does_not_depend_on_the_order() {
    // U=0 seeds 1,000; A=1 and B=2 relay; X=3 is reached through A only,
    // Y=4 through A and through B; L=5 lends.
    let mut base = Chain::founded_with(&[1_000.0], 5);
    base.back(0, 1, 100.0);
    base.back(0, 2, 100.0);
    base.back(1, 3, 100.0);
    base.back(1, 4, 100.0);
    base.back(2, 4, 100.0);
    assert_eq!(base.st.gross_capacity_of_set(&[3, 4]), 200.0);

    let drawn = |order: [MemberId; 2]| {
        let mut c = base.clone_for_control();
        order
            .iter()
            .map(|&who| {
                let id = c.lend(5, who, 100.0);
                if c.st.contracts[&id].covered {
                    100.0
                } else {
                    0.0
                }
            })
            .sum::<f64>()
    };
    assert_eq!(drawn([3, 4]), 200.0, "X first: both covered");
    assert_eq!(drawn([4, 3]), 200.0, "Y first: its flow is moved onto U→B→Y, and X fits");
}

/// **The advisory score reads backing, never the residual capacity.** The
/// residual has a member's own covered debt taken off already, so comparing
/// debt against it counted that debt twice: a member who had drawn 40% of
/// their covered capacity scored past the wallet's decline threshold and was
/// declined automatically, and at half they scored the maximum.
///
/// Mutation that bites: make `State::backing_minor` return `capacity_of_minor`.
#[test]
fn the_score_reads_backing_so_a_drawn_member_is_not_scored_twice() {
    use edet_kernel::constants::{RISK_K, WALLET_REJECT};
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, 1_000.0);
    let id = c.lend(2, 1, 400.0);
    assert!(c.st.contracts[&id].covered);
    let m = &c.st.members[&1];
    let debt = State::from_minor(m.debt_out);
    let score = |figure: f64| {
        edet_kernel::risk::member_risk(
            figure,
            debt,
            State::from_minor(m.rep.d_in_minor),
            State::from_minor(m.rep.d_out_minor),
            RISK_K,
            c.st.params.v_base,
        )
    };
    assert_eq!(c.cap(1), 600.0, "the residual: 400 of 1,000 drawn");
    assert_eq!(c.st.backing(1), 1_000.0, "what the community stands behind them");
    assert!(score(c.st.backing(1)) < WALLET_REJECT, "on backing: {:.3}", score(c.st.backing(1)));
    assert!(score(c.cap(1)) >= WALLET_REJECT, "the residual reading declines them: {:.3}", score(c.cap(1)));
}

/// The advisory score on `id`'s backing as the state reads it, to two places.
fn score_of(st: &State, id: MemberId) -> f64 {
    let m = &st.members[&id];
    let r = edet_kernel::risk::member_risk(
        st.backing(id),
        State::from_minor(m.debt_out),
        State::from_minor(m.rep.d_in_minor),
        State::from_minor(m.rep.d_out_minor),
        st.params.risk_k,
        st.params.v_base,
    );
    (r * 100.0).round() / 100.0
}

/// **Backing leaves out the covered credit the seed no longer stands
/// behind.** A defaulted piece whose leg is paid keeps its hold, so the
/// defaulter's standing stays consumed, but the hold is then the defaulter's
/// debt to the seed member: covered credit leaves it out, and backing does
/// too, by what a payment on the leg has lifted. Three states:
///
/// * a seed member of 1,000 sells 600 on its own arc; the buyer defaults and
///   the seed member's balance pays its share at once: backing 600 before,
///   0 after, the score 1.00 either way;
/// * the defaulter holds 400 of standing on a second seed member besides:
///   backing 975.92 the day it defaults, the leg owed, the score 0.78;
/// * the seed member sells 250, which pays its leg to 350: backing 725.92,
///   the score 0.91, past the wallet's decline line, where counting the
///   lifted 250 read 0.78.
///
/// Only the defaulter's backing moves, and the sum of what is lifted is what
/// the drawn flow holds past the covered credit.
///
/// Mutation that bites: `carried_minor` without the lift; the defaulter reads
/// 600, then 975.92 after the sale.
#[test]
fn backing_leaves_out_what_a_paid_leg_lifted() {
    use edet_kernel::constants::WALLET_REJECT;
    let lifted_is_the_gap = |st: &State| {
        let lifted: u64 = st.lifted_by_debtor().values().sum();
        assert_eq!(lifted, State::to_minor(st.committed_total()) - st.covered_minor());
        let carried = st.carried_by_debtor();
        for &id in st.members.keys() {
            assert_eq!(carried.get(&id).copied().unwrap_or(0), st.carried_minor(id), "member {id}");
        }
    };
    let sale = |seller: MemberId, buyer: MemberId, amount: f64| Tx::Sale {
        seller: Party::Member(seller),
        buyer: Party::Member(buyer),
        amount,
        maturity_epochs: MATURITY,
        arb: None,
        offline: None,
    };

    // The share paid at once.
    let mut c = Chain::founded_with(&[1_000.0], 2);
    let (founder, buyer) = (0, 2);
    c.st.place_stake(founder, buyer, 600.0);
    c.st.begin_block(60);
    c.ok(sale(founder, buyer, 600.0), &[key(0), key(2)]);
    assert_eq!(c.st.backing_minor(buyer), 60_000, "covered whole");
    c.goto(31);
    let (leg, piece) = c.st.members[&founder].legs[0];
    assert_eq!(c.st.contracts[&leg].status, ContractStatus::Settled, "the balance paid the share at once");
    assert_eq!(c.st.contracts[&piece].status, ContractStatus::Expired, "and the piece holds, in default");
    assert_eq!(c.st.lifted_by_debtor().get(&buyer), Some(&60_000));
    assert_eq!(c.st.backing_minor(buyer), 0, "the seed stands behind none of it");
    assert_eq!(score_of(&c.st, buyer), 1.0);
    lifted_is_the_gap(&c.st);

    // The leg owed, then paid in part by the seed member's sales; standing
    // elsewhere besides.
    let mut c = Chain::founded_with(&[1_000.0, 1_000.0], 3);
    let (founder, other, seller, buyer, customer) = (0, 1, 2, 3, 4);
    c.st.place_stake(founder, buyer, 600.0);
    c.st.place_stake(other, buyer, 400.0);
    c.st.begin_block(60);
    c.ok(sale(seller, buyer, 600.0), &[key(2), key(3)]);
    assert_eq!((c.st.backing_minor(buyer), score_of(&c.st, buyer)), (100_000, 0.89), "before the default");
    c.goto(31);
    let before = |c: &Chain, id: MemberId| c.st.backing_minor(id);
    assert_eq!(c.st.lifted_by_debtor().get(&buyer), None, "nothing is lifted while the leg is owed");
    assert_eq!((before(&c, buyer), score_of(&c.st, buyer)), (97_592, 0.78), "the day it defaults");
    lifted_is_the_gap(&c.st);
    let others: Vec<(MemberId, u64)> = [founder, other, seller]
        .iter()
        .map(|&id| (id, c.st.backing_minor(id)))
        .collect();
    c.st.place_stake(founder, customer, 300.0);
    c.ok(sale(founder, customer, 250.0), &[key(0), key(4)]);
    let (leg, _) = c.st.members[&founder].legs[0];
    assert_eq!(c.st.contracts[&leg].outstanding, 35_000, "the sale paid the leg first");
    assert_eq!(c.st.lifted_by_debtor().get(&buyer), Some(&25_000));
    assert_eq!((c.st.backing_minor(buyer), score_of(&c.st, buyer)), (72_592, 0.91), "after the seed member sold 250");
    assert!(score_of(&c.st, buyer) >= WALLET_REJECT, "past the decline line");
    for (id, was) in others {
        assert_eq!(c.st.backing_minor(id), was, "member {id}'s backing does not move");
    }
    assert_eq!(c.st.backing_minor(customer), 30_000, "nor does the customer's covered purchase");
    lifted_is_the_gap(&c.st);
}

/// **The maturity floor dates a claim; it does not ration the seed.** A debt
/// may be settled before it falls due, and settlement releases its hold at
/// once, so the same seed covers again the moment it is repaid — three
/// times inside one epoch here, on thirty-epoch terms. The seed table is full
/// utilisation for claims held to term, not a ceiling on turnover.
#[test]
fn a_debt_repaid_early_frees_the_seed_at_once() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, SEED);
    let epoch = c.st.epoch;
    let mut covered = 0.0;
    for round in 0..3 {
        let id = c.lend(2, 1, SEED);
        assert!(c.st.contracts[&id].covered, "round {round}: the whole seed covers again");
        assert_eq!(c.st.contracts[&id].maturity_epoch, epoch + MATURITY, "dated thirty epochs out");
        covered += SEED;
        c.repay(id, SEED);
        assert_eq!(c.st.committed_total(), 0.0, "repaid before it fell due, and the hold is back");
    }
    assert_eq!(c.st.epoch, epoch, "all inside one epoch");
    assert_eq!(covered, 3.0 * SEED, "three times the seed covered on thirty-epoch terms");
}

/// Two defaults subrogated to the seed member, each beside its leg, a
/// newcomer's purchase standing on its inviter's guarantee, and a purchase
/// nothing covered: the rows the leg-pair, default and guarantee clauses read.
fn a_ledger_with_two_defaults_and_a_guarantee() -> (Chain, [ContractId; 2]) {
    let mut c = Chain::founded(1, 5);
    c.back(0, 1, 1000.0);
    c.back(0, 2, 1000.0);
    let first = c.lend(3, 1, 500.0);
    c.lend(3, 2, 300.0);
    c.default_on(first);
    assert_eq!(c.st.members[&0].legs.len(), 2, "each default writes a leg pair");
    c.back(0, 5, 500.0);
    let k = common::stranger_key(1);
    let guaranteed = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(5),
            buyer: Party::Key(k),
            amount: 100.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[k, key(5)],
    );
    assert_eq!(c.st.contracts[&guaranteed].guarantor, Some(5), "the invitation names its guarantor");
    let plain = c.lend(5, 4, 5.0);
    assert!(!c.st.contracts[&plain].covered, "a purchase nothing covered");
    (c, [guaranteed, plain])
}

/// **A corrupted leg pair, default or guarantee is caught by the delta as by
/// the definition.** What a member has in default is the book's expired rows
/// exactly; a leg pair names a distinct leg of the member's own owed to the
/// community and a distinct piece it holds on somebody else, both on the
/// book; a guarantee stands only on a live covered purchase. One corruption at
/// a time behind a warm cache, each refused by the cold audit and by the
/// cached one without reading the whole state.
///
/// Mutations that bite: drop the default clause from either audit path ("open
/// default raised" passes); drop a pair's piece uniqueness or its shape from
/// `invariants::legs_row` ("a piece paired twice", "a pair naming its leg as
/// the piece" pass), or read a row off the book as no row ("a pair naming a
/// leg off the book" passes); drop the live-and-covered half of
/// `invariants::guarantee_row` ("a guarantee on an uncovered purchase"
/// passes).
#[test]
fn a_corrupted_leg_pair_default_or_guarantee_is_caught_by_the_delta_as_by_the_definition() {
    use edet_state::invariants::{audit, audit_with_cache, AuditCache};

    let (base, [guaranteed, plain]) = a_ledger_with_two_defaults_and_a_guarantee();
    let mut warm_st = base.st.clone();
    let mut warm = AuditCache::default();
    audit_with_cache(&mut warm_st, &mut warm).expect("the scene is legal");
    audit_with_cache(&mut warm_st, &mut warm).expect("and stays legal");
    let (leg, piece) = warm_st.members[&0].legs[0];

    type Corruption = (&'static str, Box<dyn Fn(&mut State)>);
    fn pairs(s: &mut State) -> &mut Vec<(ContractId, ContractId)> {
        &mut s.members.get_mut(&0).unwrap().legs
    }
    let cases: Vec<Corruption> = vec![
        ("open default raised", Box::new(|s| s.members.get_mut(&1).unwrap().rep.open_default += 1)),
        ("open default lowered", Box::new(|s| s.members.get_mut(&1).unwrap().rep.open_default -= 1)),
        ("open default on a member with none", Box::new(|s| s.members.get_mut(&4).unwrap().rep.open_default = 1)),
        ("a leg paired twice", Box::new(move |s| pairs(s)[1].0 = leg)),
        ("a piece paired twice", Box::new(move |s| pairs(s)[1].1 = piece)),
        ("a pair naming its leg as the piece", Box::new(move |s| pairs(s)[0].1 = leg)),
        ("a pair naming a leg off the book", Box::new(move |s| pairs(s)[0].0 = 9_999)),
        ("a pair naming a piece off the book", Box::new(move |s| pairs(s)[0].1 = 9_999)),
        ("a pair naming somebody else's purchase", Box::new(move |s| pairs(s)[0].1 = guaranteed)),
        ("a pair naming a purchase as its leg", Box::new(move |s| pairs(s)[0].0 = plain)),
        (
            "a guarantee on an uncovered purchase",
            Box::new(move |s| s.contracts.get_mut(&plain).unwrap().guarantor = Some(5)),
        ),
        (
            "a guarantee naming the debtor",
            Box::new(move |s| {
                let c = s.contracts.get_mut(&guaranteed).unwrap();
                c.guarantor = Some(c.debtor);
            }),
        ),
    ];
    for (what, corrupt) in cases {
        let mut st = warm_st.clone();
        let mut cache = warm.clone();
        corrupt(&mut st);
        assert!(audit(&st).is_err(), "{what}: the definition must refuse it, or it is not a corruption");
        let full = cache.full_audits();
        assert!(audit_with_cache(&mut st, &mut cache).is_err(), "{what}: the cached audit HID it");
        assert_eq!(cache.full_audits(), full, "{what}: caught, but by the whole audit rather than the delta");
    }
}

/// **A tally nothing else compares is caught by the delta as by the
/// definition.** Ten stored facts the audit asked only whether the
/// row they sit on exists, or nothing at all: two members holding one
/// consensus key, a relief kept for somebody the listing does not name, a
/// bond that fell due and was not released, an encumbrance no `u64` holds, a
/// validator past the power one may hold, a signature stamped in the future,
/// a seed roll no `u64` sums, a claim owing more than it was booked at, an
/// award recorded where no panel closed, an assent from a member the ledger
/// does not know. One corruption at a time
/// behind a warm cache, each refused by the cold audit and by the cached one
/// for the clause it names, and by the delta without reading the whole state.
///
/// Every case is collected before any is asserted, so a clause that goes
/// missing is named with the rest of them and not alone.
///
/// Mutations that bite, each tried: let either path's consensus-key clause
/// pass a duplicate ("two members hold one consensus key" passes the
/// definition, or the cached audit); ask the delta inside the member loop
/// rather than once every written row has moved the aggregate (the swap at the
/// end is refused); take a line of `invariants::tallies_row` out, or move its
/// bound by one ("a relief kept", "a bond that fell due", "an encumbrance", "a
/// signature from the future" pass); the same for `amounts_row` ("a claim
/// owing more", "an award nobody minted", "an award above its terms"), the
/// forfeit of nothing, the power ceiling, the roll's sum
/// and `proposals_hold`'s assent line; and take any of these calls out of
/// either path (the other path still refuses, and this reports which).
#[test]
fn a_corrupted_tally_is_caught_by_the_delta_as_by_the_definition() {
    use edet_state::invariants::{audit, audit_with_cache, AuditCache};

    let base = a_ledger_with_every_row_kind();
    let mut warm_st = base.st.clone();
    let mut warm = AuditCache::default();
    audit_with_cache(&mut warm_st, &mut warm).expect("the scene is legal");
    audit_with_cache(&mut warm_st, &mut warm).expect("and stays legal");

    let plain = *warm_st
        .contracts
        .iter()
        .find(|(_, c)| c.status == ContractStatus::Active && c.outstanding > 0 && !c.covered)
        .map(|(id, _)| id)
        .expect("an uncovered row");
    let ceiling = edet_kernel::constants::MAX_VALIDATOR_POWER;

    // (what, the fragment of the clause that must refuse it, the corruption)
    type Corruption = (&'static str, &'static str, Box<dyn Fn(&mut State)>);
    let cases: Vec<Corruption> = vec![
        (
            "two members hold one consensus key",
            "the same consensus key",
            Box::new(|s| {
                let ck = s.members[&1].consensus_key.expect("the validator's key");
                s.members.get_mut(&2).unwrap().consensus_key = Some(ck);
            }),
        ),
        (
            "a relief kept for a member the listing does not name",
            "relief kept for",
            Box::new(|s| {
                s.members.get_mut(&4).unwrap().relieved.insert(5, 1);
            }),
        ),
        (
            "a bond that fell due and was kept",
            "a bond due at epoch",
            Box::new(|s| {
                let due = s.epoch;
                s.members.get_mut(&4).unwrap().bonds.insert(due, 1);
            }),
        ),
        (
            "an encumbrance no u64 holds",
            "encumbrance",
            Box::new(|s| {
                let next = s.epoch + 1;
                let m = s.members.get_mut(&4).unwrap();
                m.bonds.insert(next, u64::MAX);
                m.bonds.insert(next + 1, 1);
            }),
        ),
        (
            "a validator past the power one may hold",
            "voting power",
            Box::new(move |s| {
                s.validators.insert(1, ceiling + 1);
            }),
        ),
        (
            "a signature from the future",
            "last signed at epoch",
            Box::new(|s| {
                let ahead = s.epoch + 1;
                s.members.get_mut(&4).unwrap().last_signed_epoch = ahead;
            }),
        ),
        (
            "a seed roll no u64 sums",
            "declarations sum",
            Box::new(|s| {
                s.seed_members.insert(6, u64::MAX);
            }),
        ),
        (
            "a claim owing more than it was booked at",
            "owed of",
            Box::new(move |s| {
                let c = s.contracts.get_mut(&plain).unwrap();
                c.original = c.outstanding - 1;
            }),
        ),
        (
            "an award recorded where no panel closed",
            "award",
            Box::new(move |s| s.contracts.get_mut(&plain).unwrap().arb_award = 1),
        ),
        (
            "an award above what its terms bound it to",
            "its terms bound it to",
            Box::new(move |s| {
                let c = s.contracts.get_mut(&plain).unwrap();
                c.arb_awarded = true;
                c.arb_award = 1;
            }),
        ),
        (
            "a forfeit of nothing kept",
            "forfeit reserve of nothing",
            Box::new(|s| {
                s.forfeit_reserve.insert(4, 0);
            }),
        ),
        (
            "an assent from a member the ledger does not know",
            "assent of member",
            Box::new(|s| {
                let opened = s.epoch;
                s.proposals.insert(
                    0,
                    Proposal {
                        id: 0,
                        kind: ProposalKind::Suspend { member: 3 },
                        author: 0,
                        assents: [999u64].into_iter().collect(),
                        enacted: false,
                        opened_epoch: opened,
                        waits_from: None,
                    },
                );
            }),
        ),
    ];

    let mut missed: Vec<String> = Vec::new();
    for (what, clause, corrupt) in cases {
        let mut st = warm_st.clone();
        let mut cache = warm.clone();
        corrupt(&mut st);
        match audit(&st) {
            Ok(()) => missed.push(format!("{what}: the definition passed it")),
            Err(v) if !v.0.contains(clause) => {
                missed.push(format!("{what}: the definition refused it for another reason: {}", v.0))
            }
            Err(_) => {}
        }
        let full = cache.full_audits();
        match audit_with_cache(&mut st, &mut cache) {
            Ok(()) => missed.push(format!("{what}: the cached audit HID it")),
            Err(v) if !v.0.contains(clause) => {
                missed.push(format!("{what}: the cached audit refused it for another reason: {}", v.0))
            }
            Err(_) if cache.full_audits() != full => {
                missed.push(format!("{what}: caught, but by the whole audit rather than the delta"))
            }
            Err(_) => {}
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");

    // And a legal block that swaps the consensus keys of two rows passes: the
    // two stand on one key between the writes and on one each after them, and
    // the aggregate is asked once every written row has moved it.
    let mut st = warm_st.clone();
    let mut cache = warm.clone();
    let spare = [0xE1u8; 32];
    st.members.get_mut(&2).unwrap().consensus_key = Some(spare);
    audit_with_cache(&mut st, &mut cache).expect("a second key on a second row is a legal state");
    let first = st.members[&1].consensus_key;
    st.members.get_mut(&1).unwrap().consensus_key = Some(spare);
    st.members.get_mut(&2).unwrap().consensus_key = first;
    audit_with_cache(&mut st, &mut cache).expect("a swap of two keys is one block's work");
    audit(&st).expect("and the definition agrees");
}

/// **A payment that cannot raise an edge names no backer.** Two islands, each
/// a seed member backing a shop that owes the community: S1 behind U1 with a
/// buyer B, S2 behind U2. K holds negative debt it was paid for a sale, and
/// stands behind nobody, so it may confer nothing; it spends a cent at each
/// shop, and each receipt pays the shop's debt down, a stake from K capped at
/// nothing. Nothing is written, so nothing is indexed: S1's only backer is U1
/// and S2's is U2. The index answers nothing (`flow::Graph`), so what a
/// phantom backer cost was the price: K upstream of every shop it paid a cent,
/// and every covered trade into one walking K's side of the ledger until a
/// rebuild dropped it.
///
/// Mutation that bites: let `State::record_stake` take the key before it
/// knows the write raises the edge (`raw_mut_at` first); K is indexed as a
/// backer of both shops.
#[test]
fn a_payment_that_cannot_raise_an_edge_names_no_backer_and_joins_no_regions() {
    let mut c = Chain::founded(2, 5);
    let (u1, u2, s1, s2, b, k, seller) = (0u64, 1u64, 2u64, 3u64, 4u64, 5u64, 6u64);
    c.back(u1, s1, 500.0);
    c.back(u2, s2, 500.0);
    c.back(u1, b, 500.0);
    c.lend(seller, s1, 100.0);
    c.lend(seller, s2, 100.0);
    c.lend(k, b, 50.0);
    assert!(c.st.members[&k].pos > 0 && c.st.conferrable_minor(k) == 0, "K holds negative debt and backs nothing");
    for shop in [s1, s2] {
        let owed = c.st.members[&shop].debt_out;
        c.ok(
            Tx::Sale {
                seller: Party::Member(shop),
                buyer: Party::Member(k),
                amount: 0.02,
                maturity_epochs: 0,
                arb: None,
                offline: None,
            },
            &[key(shop as usize), key(k as usize)],
        );
        assert_eq!(c.st.members[&shop].debt_out, owed - 2, "the cent paid the shop's debt down");
    }
    assert_eq!(c.st.edges.get(&(k as usize, s1 as usize)), None, "no stake was written");
    assert_eq!(c.st.edges.backers_of(s1 as usize), &[u1 as usize], "S1's backer is U1 alone");
    assert_eq!(c.st.edges.backers_of(s2 as usize), &[u2 as usize], "S2's backer is U2 alone");
}
