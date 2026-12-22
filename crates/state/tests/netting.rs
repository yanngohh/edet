//! **Rings of defaults, netted by their minimum, with no signature.**
//!
//! A ring is A owing B owing C owing A. Netting the smallest of the three
//! relieves each party of exactly as much debt as claim, so nobody loses — and
//! §Recourse already states that rule for the bilateral case a sale runs. This
//! is the same act over a longer cycle, and the same code
//! (`sale::net_hop`).
//!
//! **Substitution breaks a ring of COVERED defaults, and that is not a
//! defect.** `mark_expired` moves a covered claim onto the seed members, so
//! its creditor becomes a seed member and the cycle it was part of is a cycle
//! no longer — what is left is a star into the seed members plus their
//! substitution legs, which are live rather than in default. So what the sweep
//! finds in practice is rings of UNCOVERED defaults, which is exactly where
//! nothing else was going to help: no seed member stands behind them, and the
//! creditors were bearing them alone.
//!
//! Every probe runs on the shared harness, so every transition and every epoch
//! crank here is audited over all six invariants, both audits are driven, and
//! the stored holds are re-checked as a conserved flow.

mod common;
use common::*;

use edet_state::types::ContractStatus;

/// The three-member community every ring below is built in: three founders
/// with a seed each, so all three can trade, and standing earned by trading.
fn ring_of(n: usize) -> Chain {
    Chain::founded(n, 0)
}

/// Book `amount` from `creditor` to `debtor` and let it fall due, so the row
/// is `Expired` and its holder cannot collect. Returns the contract.
fn defaulted(c: &mut Chain, creditor: MemberId, debtor: MemberId, amount: f64) -> ContractId {
    c.lend(creditor, debtor, amount)
}

/// Advance past every open maturity, which expires them all at once.
fn expire_all(c: &mut Chain) {
    let due = c.st.contracts.values().map(|k| k.maturity_epoch).max().unwrap_or(0);
    c.goto(due + 1);
}

fn outstanding_of(c: &Chain, id: ContractId) -> f64 {
    State::from_minor(c.st.contracts[&id].outstanding)
}

use edet_state::state::State;
use edet_state::types::{ContractId, MemberId};

/// **A ring of three defaults is netted by its minimum.**
///
/// Exact amounts on every hop: the smallest claim closes and the other two
/// fall by exactly that much. Nobody is relieved of more debt than claim, or
/// of less.
///
/// Mutation that bites: net the MAXIMUM instead. A hop then discharges more
/// than it holds, `net_hop` clamps to the outstanding, and the ring is
/// no longer netted by one figure — the two larger claims close while the
/// smallest debtor is relieved of a debt nobody's claim paid for, which the
/// conservation clause of the audit refuses on the spot.
#[test]
fn a_ring_of_three_defaults_is_netted_by_its_minimum() {
    let mut c = ring_of(3);
    // 0 lends to 1, 1 to 2, 2 to 0 — so the DEBT runs 1 -> 0, 2 -> 1, 0 -> 2,
    // which is the ring.
    let a = defaulted(&mut c, 0, 1, 100.0);
    let b = defaulted(&mut c, 1, 2, 60.0);
    let d = defaulted(&mut c, 2, 0, 80.0);
    expire_all(&mut c);

    // The minimum is 60: it closes, and the other two fall by 60.
    assert_eq!(outstanding_of(&c, b), 0.0);
    assert_eq!(c.st.contracts[&b].status, ContractStatus::Cured);
    assert_eq!(outstanding_of(&c, a), 40.0);
    assert_eq!(outstanding_of(&c, d), 20.0);
}

/// **Netting a ring stakes nobody**: nobody on the ring signed it, and a stake
/// is only placed by a transition its payer signed. Standing does not fall
/// through it either — the claims it closes held nothing.
///
/// Mutation that bites: net each hop with a stake (`discharge_hop_inner` with
/// `stake: true` in `sale::net_hop`); an edge appears on every hop.
#[test]
fn netting_a_ring_stakes_nobody() {
    let mut c = ring_of(3);
    defaulted(&mut c, 0, 1, 100.0);
    defaulted(&mut c, 1, 2, 60.0);
    defaulted(&mut c, 2, 0, 80.0);
    let before: Vec<f64> = (0..3).map(|i| c.cap(i)).collect();
    let edges_before: Vec<u64> = [(0usize, 1usize), (1, 2), (2, 0)]
        .iter()
        .map(|k| c.st.edges.get(k).copied().unwrap_or(0))
        .collect();
    expire_all(&mut c);
    for id in 0..3u64 {
        assert!(
            c.cap(id) >= before[id as usize],
            "member {id}'s standing must not fall through a netting: {} against {}",
            c.cap(id),
            before[id as usize]
        );
    }
    for (i, &(creditor, debtor)) in [(0usize, 1usize), (1, 2), (2, 0)].iter().enumerate() {
        assert!(
            c.st.edges.get(&(creditor, debtor)).copied().unwrap_or(0) <= edges_before[i],
            "the netting staked the hop {creditor} -> {debtor}"
        );
    }
}

/// **A ring through a live obligation is left alone.**
///
/// The consent argument is that every hop is in DEFAULT, so every party is
/// already due and nobody is paid early. Drop that and netting hands a
/// creditor an early payment they never agreed to take.
#[test]
fn a_ring_through_an_active_obligation_is_left_alone() {
    let mut c = ring_of(3);
    let a = defaulted(&mut c, 0, 1, 100.0);
    let b = defaulted(&mut c, 1, 2, 60.0);
    // The third hop is booked LATER, so it is still live when the first two
    // fall due.
    c.goto(c.st.contracts[&a].maturity_epoch - 1);
    let d = c.lend(2, 0, 80.0);
    c.goto(c.st.contracts[&a].maturity_epoch + 1);

    assert_eq!(c.st.contracts[&a].status, ContractStatus::Expired, "a and b defaulted");
    assert_eq!(outstanding_of(&c, a), 100.0, "and nothing was netted");
    assert_eq!(outstanding_of(&c, b), 60.0);
    assert_eq!(c.st.contracts[&d].status, ContractStatus::Active);
    assert_eq!(outstanding_of(&c, d), 80.0);
}

/// **A ring with an arbitrated hop is left alone.** A claim under a window is
/// the panel's to decide, and the sweep must not settle it out from under
/// them.
#[test]
fn a_ring_with_an_arbitrated_hop_is_left_alone() {
    let mut c = ring_of(4);
    let a = defaulted(&mut c, 0, 1, 100.0);
    let b = defaulted(&mut c, 1, 2, 60.0);
    // The third hop names a panel.
    let d = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(2),
            buyer: Party::Member(0),
            amount: 80.0,
            maturity_epochs: MATURITY,
            arb: Some(ArbTermsWire {
                arbiters: [3].into_iter().collect(),
                quorum: 1,
                window_epochs: 30,
                award_cap: 80.0,
            }),
            offline: None,
        },
        &[key(2), key(0)],
    );
    expire_all(&mut c);

    assert_eq!(outstanding_of(&c, a), 100.0, "the ring is broken by the arbitrated hop");
    assert_eq!(outstanding_of(&c, b), 60.0);
    assert_eq!(outstanding_of(&c, d), 80.0);
}

/// **A ring through a suspended member is left alone.** Suspension revokes
/// origination, and a discharge that writes a stake is an origination of
/// standing.
#[test]
fn a_ring_through_a_suspended_member_is_left_alone() {
    let mut c = ring_of(4);
    let a = defaulted(&mut c, 0, 1, 100.0);
    let b = defaulted(&mut c, 1, 2, 60.0);
    let d = defaulted(&mut c, 2, 0, 80.0);

    // Suspended directly rather than through the governance path: what this
    // probe is about is `eligible_hop`'s status test, and `governance.rs` is
    // where the vote that reaches it is measured.
    c.st.members.get_mut(&2).expect("member 2").status = MemberStatus::Suspended;
    assert_eq!(c.status(2), MemberStatus::Suspended);

    expire_all(&mut c);
    assert_eq!(outstanding_of(&c, a), 100.0, "every hop of the ring touches the suspended member");
    assert_eq!(outstanding_of(&c, b), 60.0);
    assert_eq!(outstanding_of(&c, d), 80.0);
}

/// **The sweep is bounded per epoch**, because it is zero-priced and nobody
/// signs it. What it does not reach this epoch it reaches the next: the
/// precondition is a property of the book rather than of a moment.
#[test]
fn the_sweep_is_bounded_per_epoch() {
    // Three members per ring, each a founder in their own right: a seed member
    // is established by their OWN seed, so every trio can book on their
    // allowance — and nobody has staked on anybody, so capacity is zero and
    // every ring hop is UNCOVERED, which is the shape a ring survives in (see
    // the module doc).
    let rings = edet_kernel::constants::NETTING_MAX_RINGS_PER_EPOCH + 4;
    let mut c = Chain::founded(3 * rings, 0);
    // The write budget is not what this probe is about: a hundred and thirty
    // rings in one epoch is far past one member's allowance, and an epoch
    // boundary in the middle would expire the first rings before the last are
    // written.
    c.st.params.bond_free_allowance = 100_000;
    let mut ids = Vec::new();
    // Rings of three: a purchase from somebody who owes you nets, so a ring
    // of two is paid in kind at its second trade and never reaches the sweep.
    for r in 0..rings {
        let (x, y, z) = ((3 * r) as MemberId, (3 * r + 1) as MemberId, (3 * r + 2) as MemberId);
        ids.push(c.lend(x, y, 10.0));
        ids.push(c.lend(y, z, 10.0));
        ids.push(c.lend(z, x, 10.0));
    }
    expire_all(&mut c);

    let netted = ids
        .iter()
        .filter(|id| c.st.contracts[id].status == ContractStatus::Cured)
        .count();
    assert_eq!(netted, 3 * edet_kernel::constants::NETTING_MAX_RINGS_PER_EPOCH, "one sweep nets its cap and no more");

    // And the rest waits for the next boundary rather than being forgotten.
    c.goto(c.st.epoch + 1);
    let after = ids
        .iter()
        .filter(|id| c.st.contracts[id].status == ContractStatus::Cured)
        .count();
    assert_eq!(after, ids.len(), "the next sweep takes the remainder");
}

/// `members` founders with the write budget out of the way, so a probe that
/// books hundreds of IOUs in one epoch is limited by nothing but its shape.
fn book_of(members: usize) -> Chain {
    let mut c = Chain::founded(members, 0);
    c.st.params.bond_free_allowance = 100_000;
    c
}

/// A purchase of `price` by `debtor` from `creditor`, the buyer's capacity
/// nothing, so the whole price is an IOU `debtor` owes.
fn owes(c: &mut Chain, debtor: usize, creditor: usize, price: f64) -> ContractId {
    c.lend(creditor as MemberId, debtor as MemberId, price)
}

/// What the sweep spends on this book: the hop examinations of one ring sweep.
fn sweep_visits(c: &Chain) -> u64 {
    edet_state::apply::ring_sweep_visits(&c.st)
}

/// Every row is as booked: the sweep found no ring in this book.
fn nothing_netted(c: &Chain) -> bool {
    c.st.contracts
        .values()
        .all(|k| k.status == ContractStatus::Expired && k.outstanding == k.original)
}

/// **A layered DAG of parallel defaults costs a bounded sweep.** Eight members,
/// `p` uncovered IOUs of 0.02 from each to the next, all in default: no ring,
/// since a DAG has none, so every start is exhausted and nothing is netted.
/// A walk that took every parallel row as a branch of its own would branch `p`
/// ways at each of seven steps (`p = 20`: 1.4 billion hop examinations a
/// boundary, on every validator, from IOUs anyone can book for the price of
/// their bonds). The book is a graph of members with one hop to a pair, only
/// the hops inside a strongly connected component are searched, and the search
/// is spent at `NETTING_MAX_VISITS_PER_EPOCH` examinations: a DAG is searched
/// not at all. The visit count holds that exactly; a wall-clock bound would
/// hold the runner's speed (`tests/cost.rs`).
///
/// Mutation that bites: keep every parallel hop and the budget out of
/// `apply::net_rings` (`p = 10` spends twelve million examinations, `p = 20`
/// does not finish); or search every edge instead of the components' alone,
/// and the visit count is no longer zero.
#[test]
fn a_layered_dag_of_parallel_defaults_costs_a_bounded_sweep() {
    for p in [10usize, 20] {
        let mut c = book_of(8);
        for i in 0..7 {
            for _ in 0..p {
                owes(&mut c, i, i + 1, 0.02);
            }
        }
        expire_all(&mut c);

        assert!(nothing_netted(&c), "p={p}: a DAG holds no ring, so nothing is netted");
        let visits = sweep_visits(&c);
        assert!(
            visits <= edet_kernel::constants::NETTING_MAX_VISITS_PER_EPOCH,
            "p={p}: the sweep spent {visits} hop examinations, past the {} a boundary may",
            edet_kernel::constants::NETTING_MAX_VISITS_PER_EPOCH
        );
        assert_eq!(visits, 0, "p={p}: a DAG has no strongly connected component to search");
    }
}

/// **Parallel hops between one pair are one hop to the search.** Nine members
/// in a cycle, one hop longer than `NETTING_MAX_RING`, so no ring is found;
/// `p` parallel rows on each hop. What the search spends is a function of the
/// PAIRS, never of how many rows each pair holds: nine starts, each reading
/// itself, its debtor's way back (`NETTING_MAX_RING - 2` hops) and its first
/// hop, whose member is too far from the start to close.
///
/// Mutation that bites: keep every parallel row as a hop of its own; the walk
/// branches `p` ways at each step and spends the whole budget.
#[test]
fn parallel_hops_between_one_pair_cost_one_hop() {
    let n = edet_kernel::constants::NETTING_MAX_RING + 1;
    let mut c = book_of(n);
    for i in 0..n {
        for _ in 0..20 {
            owes(&mut c, i, (i + 1) % n, 0.02);
        }
    }
    expire_all(&mut c);

    assert!(nothing_netted(&c), "a ring one hop past the bound is not found");
    let visits = sweep_visits(&c);
    assert!(
        visits <= (n * edet_kernel::constants::NETTING_MAX_RING) as u64,
        "the sweep spent {visits} examinations on {n} pairs"
    );
}

/// `book_of`, audited at every boundary rather than after every transition:
/// a fixture of thousands of IOUs, each audited over the book before it,
/// takes a minute to book, and the sweep under test runs at a boundary.
fn ticked_book_of(members: usize) -> Chain {
    Chain(book_of(members).0.audit_mode(Audit::EveryTick))
}

/// A long cycle of `n` members with forward chords to the next `span`: one
/// strongly connected component with no ring inside the depth bound, since
/// every cycle takes the hop back from the last to the first and at least
/// ceil((n - 1) / span) forward ones. The members are the first `n` of `c`.
fn chorded_cycle(c: &mut Chain, n: usize, span: usize) {
    for i in 0..n {
        for j in i + 1..=(i + span).min(n - 1) {
            owes(c, i, j, 0.02);
        }
    }
    owes(c, n - 1, 0, 0.02);
    assert!((n - 1).div_ceil(span) + 1 > edet_kernel::constants::NETTING_MAX_RING, "the fixture closes no short ring");
}

/// Members `a`, `a + 1`, `a + 2` owe each other round a ring of three, 50, 60
/// and 70: the honest ring a component with no short ring must not starve.
fn honest_ring(c: &mut Chain, a: usize) -> [ContractId; 3] {
    [owes(c, a, a + 1, 50.0), owes(c, a + 1, a + 2, 60.0), owes(c, a + 2, a, 70.0)]
}

/// Whether the sweep has netted the honest ring: its smallest hop is closed.
fn netted(c: &Chain, ring: &[ContractId; 3]) -> bool {
    c.st.contracts[&ring[0]].status == ContractStatus::Cured
}

/// **A component with no short ring costs each start its way back.** The
/// walk follows a hop only where the ring it would close is within the bound
/// by the shortest way back to the start (`apply::distances_to`), and in a
/// component with no short ring no member past the first hop has one: the
/// sweep reads each debtor's backward search once and each start's first hop.
/// Seventy members with chords to the next eight, every start with hundreds
/// of thousands of simple paths and none closing, cost a few tens of
/// thousands of examinations.
///
/// Mutation that bites: follow every hop the depth allows in
/// `apply::walk_ring`, as before the distances; the sweep spends the whole
/// budget.
#[test]
fn a_component_with_no_short_ring_costs_each_start_its_way_back() {
    let n = 70;
    let mut c = book_of(n);
    chorded_cycle(&mut c, n, 8);
    expire_all(&mut c);

    assert!(nothing_netted(&c), "no ring within the bound exists");
    let visits = sweep_visits(&c);
    assert!(visits < 50_000, "the sweep spent {visits} examinations on a component with no short ring");
}

/// **The search is spent at the budget, and the sweep stops.** A component
/// with no short ring large enough that each debtor's backward search reads
/// thousands of hops: two hundred and fifty members with chords to the next
/// thirty. The sweep reads exactly `NETTING_MAX_VISITS_PER_EPOCH` hops and
/// stops, keeping no cursor, so the book is as booked.
///
/// Mutation that bites: remove the budget from `apply::net_rings`; the count
/// is past the bound.
#[test]
fn a_component_with_no_short_ring_is_searched_to_the_budget_and_no_further() {
    let n = 250;
    let mut c = ticked_book_of(n);
    chorded_cycle(&mut c, n, 30);
    expire_all(&mut c);

    assert!(nothing_netted(&c), "no ring within the bound exists");
    assert_eq!(
        sweep_visits(&c),
        edet_kernel::constants::NETTING_MAX_VISITS_PER_EPOCH,
        "the search is spent exactly at the budget"
    );
}

/// **A ring behind a component that spends the budget is netted within a few
/// boundaries.** The same component, and an honest ring of three booked after
/// it. Searched in contract order, the component's starts would come first at
/// every boundary and the ring would never be reached; the sweep draws its
/// order from the epoch (`apply::start_order`), so the component stands
/// before the ring only at the boundaries where the ring's three starts all
/// fall past what the budget reaches, a third of them or so.
///
/// Mutation that bites: search the starts in contract order; the ring is
/// still booked after every boundary.
#[test]
fn a_ring_behind_a_component_that_spends_the_budget_is_netted_within_a_few_boundaries() {
    let n = 250;
    let mut c = ticked_book_of(n + 3);
    chorded_cycle(&mut c, n, 30);
    let ring = honest_ring(&mut c, n);
    expire_all(&mut c);
    for _ in 0..4 {
        if netted(&c, &ring) {
            break;
        }
        c.goto(c.st.epoch + 1);
    }
    assert!(netted(&c, &ring), "the honest ring is still booked four boundaries on");
}

/// **A layered component with no short ring starves no honest ring.**
/// Thirty-six members in nine layers of four, each layer owing every member
/// of the next and the last owing the first: 144 IOUs of 0.02, every cycle
/// nine hops. Walked to the depth bound it spent the whole budget at every
/// boundary, and a ring booked after it, searched in contract order, was
/// never netted. Each start now reads its debtor's way back once and its
/// first hop, and the ring is netted at the boundary it falls due at.
///
/// Mutation that bites: follow every hop the depth allows in
/// `apply::walk_ring` and search the starts in contract order; the ring is
/// still booked.
#[test]
fn a_layered_component_with_no_short_ring_starves_no_honest_ring() {
    let (layers, width) = (9usize, 4usize);
    let n = layers * width;
    let mut c = book_of(n + 3);
    for l in 0..layers {
        for i in 0..width {
            for j in 0..width {
                owes(&mut c, l * width + i, ((l + 1) % layers) * width + j, 0.02);
            }
        }
    }
    let ring = honest_ring(&mut c, n);
    expire_all(&mut c);

    assert!(netted(&c, &ring), "the honest ring is netted at the boundary it falls due at");
    let layered = c.st.contracts.values().filter(|k| k.debtor < n as MemberId);
    assert!(layered.clone().all(|k| k.status == ContractStatus::Expired), "the layers hold no ring to net");
    assert!(layered.count() == layers * width * width);
}

/// **A ring of the longest length is netted, and one hop longer is not.** The
/// depth bound is `NETTING_MAX_RING` hops to a ring.
#[test]
fn a_ring_of_eight_is_netted_by_its_minimum() {
    let n = edet_kernel::constants::NETTING_MAX_RING;
    let mut c = book_of(n);
    // m_i owes m_{i+1}; the smallest price is m_3's, which closes.
    let ids: Vec<ContractId> = (0..n)
        .map(|i| owes(&mut c, i, (i + 1) % n, 10.0 + ((i + 5) % n) as f64))
        .collect();
    expire_all(&mut c);

    let cheapest = (0..n).min_by_key(|&i| (i + 5) % n).expect("a ring");
    for (i, &id) in ids.iter().enumerate() {
        let want = if i == cheapest { 0.0 } else { 10.0 + ((i + 5) % n) as f64 - 10.0 };
        assert_eq!(outstanding_of(&c, id), want, "hop {i} falls by the ring's minimum");
    }
    assert_eq!(c.st.contracts[&ids[cheapest]].status, ContractStatus::Cured);
}

/// **A ring across parallel hops is netted through the lowest row of the
/// pair.** Member 1 owes member 0 twice, 2 owes 1, 0 owes 2. The ring takes the
/// lower row of the doubled pair, and the minimum over its three hops closes
/// that row; the other row of the pair waits for the next sweep, which nets it
/// against the ring's remainder.
#[test]
fn a_ring_across_parallel_hops_is_netted_through_the_lowest_row() {
    let mut c = book_of(3);
    let low = owes(&mut c, 1, 0, 50.0);
    let high = owes(&mut c, 1, 0, 70.0);
    let b = owes(&mut c, 2, 1, 60.0);
    let d = owes(&mut c, 0, 2, 80.0);
    expire_all(&mut c);

    assert_eq!(outstanding_of(&c, low), 0.0, "the lowest row of the pair is the ring's minimum");
    assert_eq!(c.st.contracts[&low].status, ContractStatus::Cured);
    assert_eq!(outstanding_of(&c, high), 70.0, "the other row of the pair waits");
    assert_eq!(outstanding_of(&c, b), 10.0);
    assert_eq!(outstanding_of(&c, d), 30.0);

    // The next boundary sees the pair's next row.
    c.goto(c.st.epoch + 1);
    assert_eq!(outstanding_of(&c, b), 0.0, "the remainder of the ring is netted next");
    assert_eq!(outstanding_of(&c, high), 60.0);
    assert_eq!(outstanding_of(&c, d), 20.0);
}

/// **Netting is a function of state, not of insertion order.** Two chains that
/// reach the same book by different routes net identically, or two replicas
/// applying the same blocks in the same order could still diverge.
#[test]
fn netting_is_a_function_of_state_not_of_insertion_order() {
    let build = |order: [(MemberId, MemberId, f64); 3]| {
        let mut c = ring_of(3);
        for (creditor, debtor, amount) in order {
            defaulted(&mut c, creditor, debtor, amount);
        }
        expire_all(&mut c);
        let mut rows: Vec<(ContractId, u64, ContractStatus)> =
            c.st.contracts.values().map(|k| (k.id, k.outstanding, k.status)).collect();
        rows.sort_by_key(|r| r.0);
        (rows, c.st.edges.clone())
    };
    // The same three obligations, booked in two different orders. The contract
    // IDS differ, so compare what each PAIR ended up owing rather than the row
    // ids.
    let (rows_a, edges_a) = build([(0, 1, 100.0), (1, 2, 60.0), (2, 0, 80.0)]);
    let (rows_b, edges_b) = build([(2, 0, 80.0), (0, 1, 100.0), (1, 2, 60.0)]);
    let owed = |rows: &[(ContractId, u64, ContractStatus)]| -> Vec<u64> {
        let mut v: Vec<u64> = rows.iter().map(|r| r.1).collect();
        v.sort_unstable();
        v
    };
    assert_eq!(owed(&rows_a), owed(&rows_b), "the same book must net to the same book");
    assert_eq!(edges_a, edges_b, "and to the same standing");
}

/// **A netted default lowers `open_default` by exactly what was netted.** The
/// figure is what the free allowance and the risk score read, so a discharge
/// that moved the book and not this would leave a member sanctioned for a
/// default that no longer exists.
#[test]
fn a_netted_default_lowers_open_default_by_what_was_netted() {
    let mut c = ring_of(3);
    defaulted(&mut c, 0, 1, 100.0);
    defaulted(&mut c, 1, 2, 60.0);
    defaulted(&mut c, 2, 0, 80.0);
    expire_all(&mut c);

    // Member 2's own debt was 60 and it netted in full, so nothing of it is
    // open any more.
    assert_eq!(c.st.members[&2].rep.open_default, 0, "a fully netted default is not an open one");
    // Members 0 and 1 keep the remainder, and only the remainder.
    assert_eq!(State::from_minor(c.st.members[&0].rep.open_default), 20.0);
    assert_eq!(State::from_minor(c.st.members[&1].rep.open_default), 40.0);
}

use edet_state::tx::Tx;
use edet_state::types::{ArbTermsWire, MemberStatus, Party};
