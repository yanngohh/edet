//! **An empty row is retired, and its seat comes back.**
//!
//! A row is a stock priced by a seat on the seed's reach that no transition
//! releases; a row that holds nothing, owes nothing and is named by nothing
//! is not a stock, and the epoch sweep drops it once `ROW_RETENTION_EPOCHS`
//! have passed since it was seated. Every condition is something only the
//! member, a counterparty or a ceremony can put there — a stake in either
//! direction at the establishment floor or above, or carrying a reservation,
//! a contract in any status, a bond, a default, a seed, voting power, a
//! pending rotation, a place on a panel, a proposal or a guardian roll — so
//! nobody can empty another member's row, and the rule is not a lever. A
//! stake under the floor names nobody and goes with the row. What comes back
//! is the seat, to the sponsor's reach, and the key, which a later trade
//! seats again for the price of a seat.
//!
//! Every probe drives `Chain`, so the seven-invariant audit and both caches
//! run after each transition and the root's two implementations are held
//! equal across every sweep, which is where a retirement writes.

mod common;
use common::*;
use edet_kernel::constants as k;
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

/// The governed dial at its floor's side, for a scene that needs a sponsor's
/// own backing to fall under the establishment floor well inside a retention
/// window, so that only the seat it sponsors names it: at 0.977 a stake of
/// 500.00 is under 50.00 in 99 epochs, at the genesis 0.998 in about 1,150.
const FAST_DECAY: f64 = 977.0;

/// The establishment floor, in minor units: a stake under it names nobody.
fn floor(st: &State) -> u64 {
    State::to_minor(st.params.v_base * edet_state::bond::ESTABLISHED_FRACTION)
}

/// The stake `amount_minor` reads after `epochs` boundaries of decay at the
/// genesis ratio, by the kernel's own decay over a one-edge graph.
fn decayed(amount_minor: u64, epochs: u64) -> u64 {
    let mut edges = std::collections::BTreeMap::from([((0usize, 1usize), amount_minor)]);
    let mut parts = edet_kernel::flow::Remainders::new();
    let reserved = std::collections::BTreeMap::new();
    for _ in 0..epochs {
        edet_kernel::flow::decay(&mut edges, &mut parts, &reserved, k::STAKE_DECAY_NUM, k::DECAY_DEN);
    }
    edges.get(&(0, 1)).copied().unwrap_or(0)
}

/// A key belonging to nobody.
fn stranger(tag: u8, n: u32) -> Key {
    let mut key = [tag; 32];
    key[0..4].copy_from_slice(&n.to_be_bytes());
    key
}

/// Seat one row through `sponsor` and settle the trade at once, so the row
/// holds a closed obligation and one in-edge of `amount` — the two things a
/// first trade leaves behind — and nothing else.
fn seat_and_settle(c: &mut Chain, sponsor: MemberId, key: Key, amount: f64) -> MemberId {
    let contract = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(sponsor),
            buyer: Party::Key(key),
            amount,
            maturity_epochs: MATURITY,
            arb: None,
        },
        &[key, common::key(sponsor as usize)],
    );
    let row = c.st.member_of_key(&key).expect("the trade seated the key");
    c.ok(repay_tx(&c.st, contract, amount), &[key, common::key(sponsor as usize)]);
    row
}

fn seat_total(st: &State) -> u64 {
    st.seat_committed.values().sum()
}

/// **A row with nothing in it is retired a year after its last trade closed,
/// and its seat is released.** The seating trade settles at once; the closed
/// obligation names the row for `CLOSED_RETENTION_EPOCHS`, the in-edge of
/// 1.00 is under the establishment floor and names nobody (at the genesis
/// 0.998 it stands above a minor unit for about 2,300 epochs), and the sweep
/// that drops the obligation drops the row and that stake with it. The key is
/// free again, and seating it again costs a seat again.
///
/// Mutation that bites: skip `retire_empty_rows` in the sweep. The row stays,
/// the seat stays spent, and `member_of_key` still answers.
#[test]
fn an_empty_row_is_retired_after_a_year_and_its_seat_comes_back() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, 500.0);
    let key = stranger(0x61, 0);
    let seated_at = c.st.epoch;
    let row = seat_and_settle(&mut c, 1, key, 1.0);
    let unit = State::to_minor(c.st.params.seat_unit());
    assert_eq!(seat_total(&c.st), unit, "one row, one seat");
    assert_eq!(c.st.member_of_key(&key), Some(row));

    // The last epoch the closed obligation is kept, the row is still named.
    c.goto(seated_at + k::CLOSED_RETENTION_EPOCHS);
    assert!(c.st.members.contains_key(&row), "a closed obligation still names the row");
    assert_eq!(seat_total(&c.st), unit);
    assert!(c.st.edges.contains_key(&(1, row as usize)), "a stake under the floor still stands");

    c.goto(c.st.epoch + 1);
    assert!(!c.st.members.contains_key(&row), "nothing names the row, and it is gone");
    assert!(!c.st.edges.contains_key(&(1, row as usize)), "with the stake under the floor");
    assert_eq!(c.st.member_of_key(&key), None, "the key is free");
    assert_eq!(seat_total(&c.st), 0, "the seat came back");
    assert!(c.st.seat_reserved.is_empty(), "and holds no arc");

    // Seated again, it is a new row at a new id, for the price of a seat.
    c.back(0, 1, 500.0);
    let again = seat_and_settle(&mut c, 1, key, 1.0);
    assert!(again > row, "an id is never reused");
    assert_eq!(seat_total(&c.st), unit);
}

/// **Retirement counts from the seat, not from the last trade**: a row seated
/// today and traded with never is kept the whole window too.
#[test]
fn a_row_is_kept_for_the_retention_window_from_its_seating() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, 500.0);
    let key = stranger(0x62, 0);
    let seated_at = c.st.epoch;
    let row = seat_and_settle(&mut c, 1, key, 1.0);
    c.goto(seated_at + k::ROW_RETENTION_EPOCHS);
    assert!(c.st.members.contains_key(&row), "kept through the window");
    c.goto(c.st.epoch + 1);
    assert!(!c.st.members.contains_key(&row), "and retired past it");
}

/// **A row backed by one stake of 100.00 and nothing else is retired at the
/// first boundary past its window**, the stake under the establishment floor
/// by then: decay halves every stake in 347 epochs (ln 2 / -ln 0.998 =
/// 346.2), so 100.00 reads 50.02 after 346 boundaries and 49.92 after 347, a
/// year of decay taking it under 50.00 inside the 365-epoch window. Inside the
/// window the row stays, however faint its stake; past it, the stake names
/// nobody, and goes with the row.
///
/// Mutation that bites: name the ends of every edge whatever its size in
/// `retire_empty_rows`. The stake still reads 48.10 at the sweep, and the row
/// keeps its seat for the 3,600 epochs a stake of 100.00 stands above a minor
/// unit.
#[test]
fn a_row_backed_by_one_stake_of_100_retires_at_the_first_boundary_past_the_window() {
    let mut c = Chain::founded_with(&[10_000.0], 1);
    c.back(0, 1, 10_000.0);
    let key = stranger(0x6a, 0);
    let seated_at = c.st.epoch;
    let row = seat_and_settle(&mut c, 1, key, 100.0);
    let stake = (1usize, row as usize);
    assert_eq!(c.st.edges.get(&stake), Some(&State::to_minor(100.0)), "the one stake the seating left");
    c.goto(seated_at + 346);
    assert_eq!(c.st.edges[&stake], State::to_minor(50.02), "at the floor after 346 boundaries");
    c.goto(seated_at + 347);
    assert!(c.st.edges[&stake] < floor(&c.st), "and under it at the 347th");
    c.goto(seated_at + k::ROW_RETENTION_EPOCHS);
    assert!(c.st.members.contains_key(&row), "inside the window the row stays, its stake under the floor");
    assert_eq!(c.st.member_of_key(&key), Some(row));
    c.goto(seated_at + k::ROW_RETENTION_EPOCHS + 1);
    assert!(!c.st.members.contains_key(&row), "the first boundary past the window, the row is retired");
    assert!(!c.st.edges.contains_key(&stake), "and its stake with it");
    assert_eq!(c.st.member_of_key(&key), None, "the key is free");
    assert_eq!(seat_total(&c.st), 0, "the seat came back");
}

/// **At the floor a stake names its row; a minor unit under it, nobody.**
/// Two rows are seated in one epoch on stakes chosen, by the kernel's own
/// decay, to read exactly 50.00 and 49.99 at the sweep a window later. The
/// boundary is the floor itself, as the allowance's test is.
///
/// Mutation that bites: compare `w > floor` in `retire_empty_rows`, and the
/// row at the floor is retired with the other.
#[test]
fn a_row_whose_stake_reads_the_floor_at_the_sweep_stays_and_one_a_unit_under_it_goes() {
    let mut c = Chain::founded_with(&[10_000.0], 1);
    c.back(0, 1, 10_000.0);
    let window = k::ROW_RETENTION_EPOCHS + 1;
    let at_floor = floor(&c.st);
    // The least stake that still reads the floor after a window of decay.
    let (mut lo, mut hi) = (at_floor, 4 * at_floor);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if decayed(mid, window) >= at_floor {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    assert_eq!(decayed(lo, window), at_floor, "a stake of {lo} reads the floor exactly");
    assert_eq!(decayed(lo - 1, window), at_floor - 1, "and one a unit smaller a unit under it");
    let (ka, kb) = (stranger(0x69, 0), stranger(0x69, 1));
    let seated_at = c.st.epoch;
    let on = seat_and_settle(&mut c, 1, ka, State::from_minor(lo));
    let under = seat_and_settle(&mut c, 1, kb, State::from_minor(lo - 1));
    assert_eq!(c.st.edges[&(1, on as usize)], lo);
    assert_eq!(c.st.edges[&(1, under as usize)], lo - 1);
    c.goto(seated_at + window);
    assert_eq!(c.st.edges[&(1, on as usize)], at_floor, "the kernel's decay, through the ledger");
    assert!(c.st.members.contains_key(&on), "a stake at the floor names its row");
    assert!(!c.st.members.contains_key(&under), "a unit under it names nobody");
    assert!(!c.st.edges.contains_key(&(1, under as usize)), "and goes with the row it no longer names");
}

/// **A row whose one stake left is one it placed itself, under the floor, is
/// retired, and the member it staked loses that stake.** X buys from the row
/// on its cover and the row pays X's debt down with what that sale paid it,
/// staking X 10.00 (whoever pays stakes); the row then owes nothing, holds
/// nothing, and its two stakes, the 30.00 it was seated on and the 10.00 it
/// placed, are under the floor. A year on it goes with both, and X keeps its
/// own backing.
///
/// Mutation that bites: name the creditor of every edge whatever its size in
/// `retire_empty_rows`; the row stays on the stake it placed, and X keeps it.
#[test]
fn a_row_that_staked_somebody_under_the_floor_retires_and_its_debtor_loses_the_stake() {
    let mut c = Chain::founded(1, 2);
    let (u, s, x) = (0u64, 1u64, 2u64);
    c.back(u, s, 1000.0);
    c.back(u, x, 1000.0);
    let rk = stranger(0x68, 0);
    let seated_at = c.st.epoch;
    let row = seat_and_settle(&mut c, s, rk, 30.0);
    c.ok(
        Tx::Sale {
            seller: Party::Member(row),
            buyer: Party::Member(x),
            amount: 10.0,
            maturity_epochs: MATURITY,
            arb: None,
        },
        &[rk, common::key(x as usize)],
    );
    c.ok(
        Tx::Sale {
            seller: Party::Member(x),
            buyer: Party::Member(row),
            amount: 10.0,
            maturity_epochs: MATURITY,
            arb: None,
        },
        &[rk, common::key(x as usize)],
    );
    let out = (row as usize, x as usize);
    assert_eq!(c.st.edges.get(&out), Some(&State::to_minor(10.0)), "the row paid X's debt, and staked X");
    let m = &c.st.members[&row];
    assert_eq!((m.pos, m.debt_out), (0, 0), "and holds and owes nothing");
    c.goto(seated_at + k::ROW_RETENTION_EPOCHS);
    assert!(c.st.members.contains_key(&row), "inside the window the row stays");
    assert!(c.st.edges.contains_key(&out));
    c.goto(seated_at + k::ROW_RETENTION_EPOCHS + 1);
    assert!(!c.st.members.contains_key(&row), "past it, the row is retired");
    assert!(
        c.st.edges.keys().all(|&(a, b)| a != row as usize && b != row as usize),
        "with every stake under the floor that named it, in and out"
    );
    assert!(c.st.members.contains_key(&x), "X stays, on its own backing");
    assert!(c.st.edges.contains_key(&(u as usize, x as usize)));
}

/// **A stake under the floor that carries a reservation names both its
/// ends.** A row R seated on 40.00 pays X's debt down and stakes X 30.00, and
/// X, backed by nothing else, borrows on cover across A → R → X: both of R's
/// stakes are under the floor a year on, and both hold X's live claim. R is
/// kept while they do, and retired at the first boundary after X repays.
///
/// Mutation that bites: drop the reservation from the test that names an
/// edge's ends in `retire_empty_rows`. R is retired with its stakes, X's claim
/// reserves 10.00 on arcs that are gone, and the audit refuses the sweep with
/// "invariant 4: … reserves 1000 against a stake of 0" — every node halted
/// at one boundary.
#[test]
fn a_stake_under_the_floor_that_carries_a_reservation_keeps_both_its_ends() {
    let mut c = Chain::founded(1, 2);
    let (u, a, x) = (0u64, 1u64, 2u64);
    c.back(u, a, 1000.0);
    let rk = stranger(0x6b, 0);
    let seated_at = c.st.epoch;
    let row = seat_and_settle(&mut c, a, rk, 40.0);
    let sale = |seller: MemberId, buyer: MemberId, amount: f64, term: u64| Tx::Sale {
        seller: Party::Member(seller),
        buyer: Party::Member(buyer),
        amount,
        maturity_epochs: term,
        arb: None,
    };
    // A buys from R on its cover, X buys from A on an IOU (nothing backs X),
    // and R spends what A paid it on X, whose receipt pays the IOU, whose
    // receipt pays A's cover: every row closed, R staking X.
    c.ok(sale(row, a, 30.0, MATURITY), &[common::key(a as usize), rk]);
    c.ok(sale(a, x, 30.0, MATURITY), &[common::key(a as usize), common::key(x as usize)]);
    c.ok(sale(x, row, 30.0, MATURITY), &[common::key(x as usize), rk]);
    let (into, out) = ((a as usize, row as usize), (row as usize, x as usize));
    assert_eq!(c.st.edges.get(&out), Some(&State::to_minor(30.0)), "R staked X");
    assert!(c.st.contracts.values().all(|r| r.status != ContractStatus::Active), "every row closed");

    // A long claim of X's, covered across A -> R -> X alone.
    c.goto(seated_at + 300);
    let claim = c.st.next_contract;
    c.ok(sale(a, x, 10.0, 200), &[common::key(a as usize), common::key(x as usize)]);
    assert!(c.st.contracts[&claim].covered, "covered on R's stakes");
    let held = State::to_minor(10.0);
    assert_eq!(c.st.reserved.get(&into).copied(), Some(held));
    assert_eq!(c.st.reserved.get(&out).copied(), Some(held));

    c.goto(seated_at + k::ROW_RETENTION_EPOCHS + 1);
    assert!(c.st.edges[&into] < floor(&c.st) && c.st.edges[&out] < floor(&c.st), "both under the floor");
    assert!(c.st.members.contains_key(&row), "and both reserved, so R stays");

    // X repays, by selling to A, and the reservation goes.
    c.ok(sale(x, a, 10.0, MATURITY), &[common::key(a as usize), common::key(x as usize)]);
    assert!(c.st.reserved.get(&out).is_none(), "the claim's hold is released");
    c.goto(c.st.epoch + 1);
    assert!(!c.st.members.contains_key(&row), "and R goes at the next boundary");
    assert!(!c.st.edges.contains_key(&into) && !c.st.edges.contains_key(&out), "with both stakes");
}

/// **Each thing a row can hold keeps it**, one probe per clause of the
/// precondition, on the row that would otherwise be retired. A stake at the
/// floor or above that outlives the closed obligation; a live obligation; a
/// default, which is live for ever; a seed; voting power; a place on a panel;
/// a proposal; a guardian roll; a suspension.
///
/// Mutation that bites: drop one clause from `retire_empty_rows` and its
/// probe goes red — the row is retired with the thing still in it.
///
/// Here the stake: an in-edge of 200.00 reads 96.12 when the closed
/// obligation is dropped a year on, and the edge alone names the row until
/// decay takes it under the floor of 50.00, 693 boundaries after it was
/// placed (ln 4 / -ln 0.998 = 692.4); the row goes at that very boundary, and
/// the stake with it.
#[test]
fn a_stake_at_the_floor_that_outlives_the_closed_obligation_keeps_the_row_until_it_falls_under() {
    let mut c = Chain::founded_with(&[10_000.0], 1);
    c.back(0, 1, 10_000.0);
    let key = stranger(0x63, 0);
    let seated_at = c.st.epoch;
    let row = seat_and_settle(&mut c, 1, key, 200.0);
    let stake = (1usize, row as usize);
    assert_eq!(c.st.edges.get(&stake), Some(&State::to_minor(200.0)));
    c.goto(seated_at + k::CLOSED_RETENTION_EPOCHS + 1);
    assert!(c.st.contracts.values().all(|x| x.debtor != row), "the obligation is dropped");
    assert!(c.st.edges[&stake] >= floor(&c.st), "the stake stands above the floor");
    assert!(c.st.members.contains_key(&row), "and the stake keeps the row");
    let mut before = c.st.edges[&stake];
    let gone = loop {
        let next = c.st.epoch + 1;
        c.goto(next);
        if !c.st.members.contains_key(&row) {
            break next;
        }
        before = c.st.edges[&stake];
        assert!(before >= floor(&c.st), "epoch {next}: a row kept by a stake under the floor");
    };
    assert_eq!(gone - seated_at, 693, "the first boundary the stake is under the floor");
    assert!(decayed(before, 1) < floor(&c.st), "one decay from {before} is under the floor");
    assert!(!c.st.edges.contains_key(&stake), "the stake goes with the row");
}

#[test]
fn a_live_obligation_keeps_the_row() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, 500.0);
    let key = stranger(0x64, 0);
    let seated_at = c.st.epoch;
    seat_and_settle(&mut c, 1, key, 1.0);
    let row = c.st.member_of_key(&key).expect("seated");
    // A second obligation, the longest the ledger allows, left open.
    c.ok(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(row),
            amount: 1.0,
            maturity_epochs: k::MAX_HORIZON_EPOCHS,
            arb: None,
        },
        &[key, common::key(1)],
    );
    c.goto(seated_at + k::ROW_RETENTION_EPOCHS + 200);
    assert!(c.st.members.contains_key(&row), "an open obligation names the row");
}

#[test]
fn a_default_keeps_the_row_for_ever() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, 500.0);
    let key = stranger(0x65, 0);
    let seated_at = c.st.epoch;
    let contract = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Key(key),
            amount: 1.0,
            maturity_epochs: MATURITY,
            arb: None,
        },
        &[key, common::key(1)],
    );
    let row = c.st.member_of_key(&key).expect("seated");
    c.goto(seated_at + MATURITY + 1);
    assert_eq!(c.st.contracts[&contract].status, ContractStatus::Expired, "the sweep expired it");
    c.goto(seated_at + 3 * k::ROW_RETENTION_EPOCHS);
    assert!(c.st.members.contains_key(&row), "a default is live, and a live row is never retired");
}

#[test]
fn a_seed_and_voting_power_keep_a_row_nobody_trades_with() {
    // Two founders and a validator, none of whom ever trade: a seed and a
    // vote are what a ceremony put there, and they are not nothing.
    let mut c = Chain::founded(2, 0);
    c.ok(c.set_key(0, 0), &[common::key(0)]);
    c.st.validators.insert(0, 1);
    c.goto(c.st.epoch + k::ROW_RETENTION_EPOCHS + 5);
    assert!(c.st.members.contains_key(&0) && c.st.members.contains_key(&1));
}

#[test]
fn a_suspension_keeps_the_row() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, 500.0);
    let key = stranger(0x66, 0);
    let seated_at = c.st.epoch;
    let row = seat_and_settle(&mut c, 1, key, 1.0);
    c.st.members.get_mut(&row).expect("the row").status = MemberStatus::Suspended;
    c.goto(seated_at + k::ROW_RETENTION_EPOCHS + 5);
    assert!(c.st.members.contains_key(&row), "a sanction is not nothing");
}

#[test]
fn a_guardian_roll_and_a_panel_keep_the_rows_they_name() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, 500.0);
    c.back(0, 2, 500.0);
    let (ka, kb) = (stranger(0x67, 0), stranger(0x67, 1));
    let seated_at = c.st.epoch;
    let a = seat_and_settle(&mut c, 1, ka, 1.0);
    let b = seat_and_settle(&mut c, 1, kb, 1.0);
    // `a` is on member 2's guardian roll; `b` is on a panel of a live
    // obligation between 1 and 2.
    c.ok(
        Tx::RegisterGuardians { member: 2, guardians: vec![a, 1], threshold: 2, veto_window_epochs: MATURITY },
        &[common::key(2)],
    );
    c.ok(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(2),
            amount: 10.0,
            maturity_epochs: k::MAX_HORIZON_EPOCHS,
            arb: Some(ArbTermsWire {
                arbiters: [b].into_iter().collect(),
                quorum: 1,
                window_epochs: k::MAX_HORIZON_EPOCHS,
                award_cap: 10.0,
            }),
        },
        &[common::key(1), common::key(2)],
    );
    c.goto(seated_at + k::ROW_RETENTION_EPOCHS + 5);
    assert!(c.st.members.contains_key(&a), "a guardian roll names the row");
    assert!(c.st.members.contains_key(&b), "a panel names the row");
}

/// **A farm gains nothing by letting its rows go empty.** A sponsor behind
/// one edge of 500.00 seats 50 rows and is refused the 51st; the rows are
/// traded with never, so a year on they are retired and the seats return —
/// and the sponsor seats 50 more. Live rows never exceed the ceiling, and
/// the rows seated over the whole run are the ceiling times one plus the
/// run's length over the retention window: a rate the release bounds, on
/// rows that were carrying no allowance and no capacity while they lived.
/// At the genesis ratio, where each row's stake of 1.00 stands above a minor
/// unit for about 2,300 epochs: under the establishment floor, it names
/// nobody, and goes with its row.
///
/// Mutation that bites: give the seats back on `Exit` rather than on
/// retirement, and a farm cycles its rows every epoch instead of every year;
/// or name the ends of every edge whatever its size, and no row of the first
/// wave is retired a year on.
#[test]
fn a_farm_cannot_recycle_seats_faster_than_the_retention_window() {
    let mut c = Chain::founded(1, 1);
    let unit = c.st.params.seat_unit();
    let ceiling = (500.0 / unit) as u32;
    let mut seated_total = 0u32;
    let mut live_peak = 0usize;
    let start = c.st.epoch;
    let mut n = 0u32;
    for wave in 0..2u32 {
        // Seat to the ceiling, renewing the backing at each boundary so what
        // runs out is the seat and never the work bond.
        let mut wave_seated = 0u32;
        'seating: loop {
            c.back(0, 1, 500.0);
            loop {
                let key = stranger(0x70 + wave as u8, n);
                n += 1;
                match c.apply(
                    Tx::Sale {
                        seller: Party::Member(1),
                        buyer: Party::Key(key),
                        amount: 1.0,
                        maturity_epochs: MATURITY,
                        arb: None,
                    },
                    &[key, common::key(1)],
                ) {
                    Ok(()) => {
                        let contract = c.st.next_contract - 1;
                        c.ok(repay_tx(&c.st, contract, 1.0), &[key, common::key(1)]);
                        wave_seated += 1;
                        seated_total += 1;
                    }
                    Err(Error(ET_BOND_SEAT_UNBACKED)) => break 'seating,
                    Err(Error(ET_BOND_EXHAUSTED)) => break,
                    other => panic!("seating row {n}: {other:?}"),
                }
            }
            c.goto(c.st.epoch + 1);
        }
        assert_eq!(wave_seated, ceiling, "wave {wave}: the ceiling is the edge over the unit");
        live_peak = live_peak.max(c.st.members.len() - 2);
        // A year with the backing renewed and the rows left alone.
        for _ in 0..=k::ROW_RETENTION_EPOCHS {
            c.back(0, 1, 500.0);
            c.goto(c.st.epoch + 1);
        }
        assert_eq!(c.st.members.len(), 2, "wave {wave}: every empty row is retired");
        assert_eq!(seat_total(&c.st), 0, "and every seat is back");
    }
    let epochs = c.st.epoch - start;
    let bound = ceiling as f64 * (1.0 + epochs as f64 / k::ROW_RETENTION_EPOCHS as f64);
    assert!(live_peak as u32 <= ceiling, "live rows never exceed the ceiling: {live_peak}");
    assert!(
        (seated_total as f64) <= bound,
        "rows seated over {epochs} epochs are bounded by the ceiling over the window: {seated_total} against {bound:.0}"
    );
    assert_eq!(seated_total, 2 * ceiling, "two waves, two ceilings");
}

// ------------------------------------------------------------ the sponsor --

/// **A row that sponsors a live seat is not empty.** The seat names its
/// sponsor for the life of the row it bought, and invariant 7 asks that a
/// sponsor be a member — so the sweep retiring a sponsor whose own trade had
/// gone quiet, while the row it seated lived on, orphaned the seat and halted
/// every node at that very boundary. No adversary: a member who brought a
/// newcomer in and then traded nothing for a year.
///
/// Mutation that bites: drop the seat's sponsor from `named` in
/// `retire_empty_rows`. A is retired at epoch 390 and the audit refuses the
/// sweep with "a seat names sponsor 1, who is not a member".
#[test]
fn a_sponsor_stays_seated_until_the_rows_it_seated_are_gone() {
    let mut c = Chain::founded(1, 2);
    // Fast decay, set on the governed dial: the scene needs A's own backing
    // under the establishment floor, so that only the seat names A, which at
    // 0.977 takes 99 epochs from 500.00 and at the genesis ratio about 1,150.
    c.st.params.stake_decay = FAST_DECAY;
    let (u, a, x) = (0u64, 1u64, 2u64);
    c.back(u, a, 500.0);
    c.back(u, x, 500.0);
    let nk = stranger(0x71, 0);
    let n = seat_and_settle(&mut c, a, nk, 1.0);
    assert_eq!(c.st.members[&n].seat.as_ref().map(|s| s.sponsor), Some(a));
    // N stays alive on a long-dated claim; A trades nothing more.
    let claim = c.st.next_contract;
    c.ok(
        Tx::Sale { seller: Party::Member(n), buyer: Party::Member(x), amount: 10.0, maturity_epochs: 9_000, arb: None },
        &[key(x as usize), nk],
    );
    for e in (30..=800).step_by(30) {
        c.goto(e);
        assert!(c.st.members.contains_key(&a), "epoch {e}: A sponsors a live seat, so A is not empty");
        assert!(c.st.members.contains_key(&n), "epoch {e}: N holds a live claim");
    }
    assert!(c.st.edges.get(&(u as usize, a as usize)).is_none(), "A's own backing decayed away long ago");

    // N's claim closes; the closed row names N for its window, then N is
    // retired — and A goes at the boundary AFTER N's, never the same one.
    c.ok(repay_tx(&c.st, claim, 10.0), &[key(x as usize), nk]);
    let closed_at = c.st.epoch;
    while c.st.members.contains_key(&n) && c.st.epoch <= closed_at + k::CLOSED_RETENTION_EPOCHS {
        c.goto(c.st.epoch + 1);
    }
    assert!(!c.st.members.contains_key(&n), "N is empty and past its window");
    assert!(c.st.members.contains_key(&a), "A was named by N's seat in the sweep that retired N");
    c.goto(c.st.epoch + 1);
    assert!(!c.st.members.contains_key(&a), "and is empty at the next boundary");
    assert_eq!(seat_total(&c.st), 0, "every seat came back");
}

/// The set quantifier: a sponsor of five rows stays while ONE of them lives.
#[test]
fn a_sponsor_of_many_rows_stays_while_any_of_them_lives() {
    let mut c = Chain::founded(1, 2);
    c.st.params.stake_decay = FAST_DECAY;
    let (u, a, x) = (0u64, 1u64, 2u64);
    c.back(u, a, 500.0);
    c.back(u, x, 500.0);
    let rows: Vec<(MemberId, Key)> = (0..5u32)
        .map(|i| {
            let nk = stranger(0x72, i);
            (seat_and_settle(&mut c, a, nk, 1.0), nk)
        })
        .collect();
    // Only the last row holds a live claim.
    let (last, lk) = rows[4];
    c.ok(
        Tx::Sale {
            seller: Party::Member(last),
            buyer: Party::Member(x),
            amount: 10.0,
            maturity_epochs: 9_000,
            arb: None,
        },
        &[key(x as usize), lk],
    );
    c.goto(800);
    for (row, _) in &rows[..4] {
        assert!(!c.st.members.contains_key(row), "an empty row is retired");
    }
    assert!(c.st.members.contains_key(&last));
    assert!(c.st.members.contains_key(&a), "one live seat keeps its sponsor");
    edet_state::invariants::audit(&c.st).expect("clean at every boundary");
}
