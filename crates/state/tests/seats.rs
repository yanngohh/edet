//! **A row is a stock, and its price is a reservation on the graph.**
//!
//! A seat takes one seat unit of flow from the community's seed to the
//! SPONSOR, on the stake graph itself, on a reservation pair the credit layer
//! never reads, and it is never given back. Shared and permanent, both: per
//! account a farm child and an honest newcomer are the same reading, so the
//! reservation has to be on the shared graph where the child's residual is the
//! cut less what its parent and siblings already drew; and a released seat
//! prices a rate where a row is a stock.
//!
//! The bound, for every set `S` of non-seed-members and every superset `S'`
//! holding none either: `unit x seats(S) <= Σ peak(e)` over the arcs into
//! `S'`, with a seed arc counted at its all-time maximum declaration. Time
//! appears nowhere in it, which is why decay frees nothing and renewal to an
//! old peak opens nothing.
//!
//! Every probe drives `Chain`, so the whole seven-invariant audit and both
//! caches run after each transition, and each names the mutation that bites.

mod common;
use common::*;
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

/// One seat unit at the genesis parameters: 0.01 x 1,000.
const UNIT: f64 = 10.0;

/// A key belonging to nobody. `tag` separates the families a probe uses so two
/// waves never collide.
fn stranger(tag: u8, n: u32) -> Key {
    let mut k = [tag; 32];
    k[0..4].copy_from_slice(&n.to_be_bytes());
    k
}

/// Seat one row through `sponsor`, who takes the CREDITOR side so the trade
/// moves no capacity of theirs: the stranger is the debtor, reaches nothing,
/// and the obligation is uncovered.
fn seat_through(c: &mut Chain, sponsor: MemberId, k: Key) -> Res<()> {
    c.apply(
        Tx::Sale {
            seller: Party::Member(sponsor),
            buyer: Party::Key(k),
            amount: 1.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[k, key(sponsor as usize)],
    )
}

/// Seat through `sponsor` until the seat gate refuses, renewing the work bond
/// at each epoch boundary so what runs out is the SEAT and never the bond.
/// Returns how many rows were seated.
fn seat_until_refused(c: &mut Chain, sponsor: MemberId, tag: u8, renew: Option<(MemberId, f64)>) -> u32 {
    let mut n = 0u32;
    let mut seated = 0u32;
    for _ in 0..64 {
        if let Some((creditor, amount)) = renew {
            c.back(creditor, sponsor, amount);
        }
        loop {
            let k = stranger(tag, n);
            n += 1;
            match seat_through(c, sponsor, k) {
                Ok(()) => seated += 1,
                Err(Error(ET_BOND_SEAT_UNBACKED)) => return seated,
                // The work bond is a RATE and refills at the boundary; the
                // seat does not. Waiting is what separates the two budgets.
                Err(Error(ET_BOND_EXHAUSTED)) => break,
                other => panic!("unexpected outcome seating row {n}: {other:?}"),
            }
        }
        c.goto(c.st.epoch + 1);
    }
    panic!("the seat gate never refused — the seat layer is holding nothing");
}

/// **A seat holds one seat unit of the sponsor's reach, and nothing gives it
/// back.** The credit layer does not move for it, and the row keeps its own
/// record of what bought it.
///
/// Mutation that bites: point `reserve_seat` at a throwaway map, and invariant
/// 7 refuses the first seat outright — the maps are a cache of what the seats
/// hold, and nothing else may write them.
#[test]
fn a_seat_holds_one_seat_unit_of_the_sponsors_reach_for_the_life_of_the_row() {
    let mut c = Chain::founded(1, 1);
    // Fast decay, set on the governed dial: the scene needs an unrenewed
    // edge to fade out, which at 0.977 takes 346 epochs from 500.00 and at
    // the genesis ratio more than a thousand.
    c.st.params.stake_decay = 977.0;
    c.back(0, 1, 500.0);
    let (reach, cap) = (c.st.seat_reach(1), c.cap(1));
    assert_eq!(reach, 500.0, "the write layer reads the whole edge before any seat");

    seat_through(&mut c, 1, stranger(0x31, 0)).expect("an established member brings a newcomer in");
    let seated = c.st.next_member - 1;
    assert_eq!(c.st.seat_reach(1), reach - UNIT, "one row, one seat unit of reach");
    // The credit layer moves by the purchase that seated the row, covered by
    // the sponsor's own standing (`sale::guarantee`), and by nothing for the
    // seat.
    assert_eq!(c.cap(1), cap - 1.0, "and the credit layer does not move for it, only for the purchase");

    let seat = c.st.members[&seated].seat.clone().expect("the row records what bought it");
    assert_eq!(seat.sponsor, 1);
    assert_eq!(seat.held.amount(), State::to_minor(UNIT), "one unit, on the arcs the flow took");
    assert_eq!(c.st.seat_reserved.get(&(0, 1)).copied(), Some(State::to_minor(UNIT)));

    // Four hundred epochs later the arc has faded to what the one purchase,
    // unpaid and in default, still holds on it — a hold floors its arc, a
    // seat is not a floor — and the seat still holds exactly what it took.
    c.goto(c.st.epoch + 400);
    assert_eq!(
        c.st.edges.get(&(0, 1)).copied(),
        Some(State::to_minor(1.0)),
        "an unrenewed edge decays away, down to what is held on it"
    );
    assert_eq!(
        c.st.seat_reserved.get(&(0, 1)).copied(),
        Some(State::to_minor(UNIT)),
        "and the seat is still spent on it"
    );
    assert_eq!(c.st.members[&seated].seat.as_ref().map(|s| s.held.amount()), Some(State::to_minor(UNIT)));
}

/// **A farm behind one edge of 500.00 stops at 50 rows, and at 500 behind
/// 5,000.00.** Linear in the backing, and in nothing else: the operator
/// renews the edge to its peak at every boundary, so the work bond refills
/// every epoch and what runs out is the seat.
///
/// The farm's gross cut as a SET stays exactly the one edge throughout, which
/// is the capacity claim this rule does not touch.
///
/// Mutation that bites: point `reserve_seat` at a throwaway map and drop
/// invariant 7's conservation clauses with it — the seat gate then never
/// refuses at all, and the same edge of 500.00 carries another 50 rows at every
/// boundary for as long as the operator renews it.
#[test]
fn a_farm_behind_one_edge_of_500_stops_at_50_rows_and_at_500_behind_5000() {
    for (backing, rows) in [(500.0, 50u32), (5_000.0, 500)] {
        let mut c = Chain::founded_with(&[10_000.0], 1);
        c.back(0, 1, backing);
        let seated = seat_until_refused(&mut c, 1, 0x32, Some((0, backing)));
        assert_eq!(seated, rows, "{backing} of backing carries {rows} rows and no more");

        let farm: Vec<MemberId> = (1..c.st.next_member).collect();
        assert_eq!(
            c.st.gross_capacity_of_set(&farm),
            backing,
            "and the set's gross cut is still the one edge behind it"
        );
        assert_eq!(
            seat_through(&mut c, 1, stranger(0x39, 0)),
            Err(Error(ET_BOND_SEAT_UNBACKED)),
            "every further seat names the seat layer, not the work bond"
        );
    }
}

/// **Decay frees no seat, and renewal to the old peak frees none either.**
/// The bound is over all-time PEAKS, so time appears in it nowhere.
///
/// Mutation that bites: floor `flow::decay` at `seat_reserved` as well, or
/// release a seat on any schedule — either way the count grows without new
/// backing.
#[test]
fn decay_frees_no_seat_and_renewal_to_the_old_peak_frees_none() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, 500.0);
    let filled = seat_until_refused(&mut c, 1, 0x33, Some((0, 500.0)));
    assert_eq!(filled, 50);
    let rows = c.st.members.len();

    for _ in 0..400 {
        c.goto(c.st.epoch + 1);
        c.back(0, 1, 500.0); // renewal to the same peak
        assert_eq!(
            seat_through(&mut c, 1, stranger(0x34, 0)),
            Err(Error(ET_BOND_SEAT_UNBACKED)),
            "a renewed peak is not new backing"
        );
    }
    assert_eq!(c.st.members.len(), rows, "four hundred epochs of renewal seat nobody");
}

/// **A second backer adds exactly its own peak over the unit**, and raising an
/// existing one adds only the increment.
#[test]
fn a_second_backer_adds_exactly_its_own_peak_over_the_unit() {
    let mut c = Chain::founded(2, 1);
    c.back(0, 2, 500.0);
    assert_eq!(seat_until_refused(&mut c, 2, 0x35, Some((0, 500.0))), 50);

    // A second seed member's own edge, at the same size: exactly 50 more.
    c.back(1, 2, 500.0);
    assert_eq!(seat_until_refused(&mut c, 2, 0x36, Some((1, 500.0))), 50, "a second peak of 500.00 is 50 more rows");

    // Renewing either edge to the peak it already reached opens nothing; a
    // raise opens exactly the increment over the unit. A boundary first, so
    // the work bonds the last seats encumbered — against the negative debt
    // the seated rows paid the sponsor, which the renewal's purchase spends —
    // have come back, and what refuses is the seat.
    c.goto(c.st.epoch + 1);
    c.back(0, 2, 500.0);
    assert_eq!(
        seat_through(&mut c, 2, stranger(0x37, 0)),
        Err(Error(ET_BOND_SEAT_UNBACKED)),
        "renewal to the old peak is not backing"
    );
    c.back(0, 2, 600.0);
    assert_eq!(seat_until_refused(&mut c, 2, 0x38, Some((0, 600.0))), 10, "a raise of 100.00 is ten rows");
}

/// **The arc under a seat is not floored by the seat, and the sponsor's
/// capacity goes with it.** Flooring it would hand a sponsor 500.00 of
/// permanent capacity for 50 seats — the exploit rather than the fix — so
/// invariant 7 deliberately does not claim `seat_reserved <= edges`. What
/// does floor an arc is a credit hold (`flow::decay`): the fifty
/// purchases that seated the rows, covered by the sponsor's standing
/// (`sale::guarantee`) and never paid, keep exactly themselves on it, and
/// that much is drawn.
///
/// Mutation that bites: floor `decay` at the seat map, and the sponsor keeps
/// 500.00 of capacity for ever.
#[test]
fn the_arc_under_a_seat_is_not_floored_by_the_seat() {
    let mut c = Chain::founded(1, 1);
    // Fast decay, set on the governed dial: the scene needs an unrenewed
    // edge to fade out, which at 0.977 takes 346 epochs from 500.00 and at
    // the genesis ratio more than a thousand.
    c.st.params.stake_decay = 977.0;
    c.back(0, 1, 500.0);
    assert_eq!(seat_until_refused(&mut c, 1, 0x40, Some((0, 500.0))), 50);
    assert_eq!(c.st.seat_reserved.get(&(0, 1)).copied(), Some(State::to_minor(500.0)));

    c.goto(c.st.epoch + 400);
    assert_eq!(
        c.st.edges.get(&(0, 1)).copied(),
        Some(State::to_minor(50.0)),
        "the stake behind the seats has faded away, down to what the unpaid purchases hold"
    );
    assert_eq!(
        c.st.seat_reserved.get(&(0, 1)).copied(),
        Some(State::to_minor(500.0)),
        "and the seats are still spent on it"
    );
    assert_eq!(c.cap(1), 0.0, "the sponsor's capacity fades with the stake, seats or no seats");
}

/// **Credit capacity does not read the seat layer.** Two chains aged
/// identically, one of them seating to its ceiling: every credit figure is
/// equal across the pair, and a full-size reservation still succeeds on both.
///
/// Mutation that bites: point `capacity_of_set_minor` at the seat maps, and
/// the seated chain reads 500.00 lower everywhere.
#[test]
fn credit_capacity_does_not_read_the_seat_layer() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, 500.0);
    c.back(0, 2, 500.0);
    let mut control = c.clone_for_control();

    assert_eq!(seat_until_refused(&mut c, 1, 0x41, Some((0, 500.0))), 50);
    // The control ages the same ticks and renews the same edge, so what is
    // being measured is the seats and never the clock.
    for _ in 0..(c.st.epoch - control.st.epoch) {
        control.goto(control.st.epoch + 1);
        control.back(0, 1, 500.0);
    }
    for _ in 0..(c.st.epoch - control.st.epoch) {
        control.goto(control.st.epoch + 1);
    }

    // What moves on the sponsor is the fifty purchases that seated the
    // rows, covered by its standing (`sale::guarantee`) and unpaid: exactly
    // themselves, and nothing for the seats.
    let drawn = |id: u64| if id == 1 { 50.0 } else { 0.0 };
    for id in [0u64, 1, 2] {
        assert_eq!(c.cap(id) + drawn(id), control.cap(id), "capacity of {id} must not move for a seat");
        assert_eq!(c.st.conferrable(id) + drawn(id), control.st.conferrable(id), "conferrable of {id}");
        assert_eq!(c.st.seed_reach(id), control.st.seed_reach(id), "the write floor's reach for {id}");
    }
    assert_eq!(c.st.reserve_capacity(1, 400.0).map(|h| h.amount()), Some(State::to_minor(400.0)));
    assert_eq!(control.st.reserve_capacity(1, 400.0).map(|h| h.amount()), Some(State::to_minor(400.0)));
}

/// **A default leaves the seats where they stand, and the debt is what keeps
/// a defaulter from taking one.** An invited newcomer's seat reach is its
/// inviter's guarantee, a stake, so a first purchase of 50.00 gives it five
/// rows of seat reach; its default holds none of it, since the seat layer
/// reads no credit hold. What it cannot pay is the work bond a seating trade
/// sets aside: its headroom is that reach less what it owes, nothing, so every
/// row it tries is refused `ET-BND-001`, never `ET-BND-006`, and nobody who
/// owes it carries a draw for it. Paid down, the same reach seats at once.
/// Its inviter meanwhile seats on it (`drawable_seats`), as on any buyer that
/// owes it. So what a member can bring in today is its own seats only while
/// its headroom pays the bond, plus its draws: the count the wallet shows
/// (`seats.ts::seatsNow`), five rows waiting here and none today.
///
/// Mutation that bites: build `State::seat_reach_minor` and `can_seat_minor`
/// on the credit pair (`reserved`/`committed`) instead of the seat pair; the
/// defaulter's seat reach reads nothing while the default holds its in-flow.
#[test]
fn a_defaulter_keeps_its_seats_and_takes_none_until_it_pays() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, 120.0);
    let k = stranger(0x51, 0);
    let row = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Key(k),
            amount: 50.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[k, key(1)],
    );
    let n = c.st.member_of_key(&k).expect("the purchase seats the newcomer");
    c.default_on(row);
    assert!(c.st.members[&n].rep.open_default > 0, "the newcomer is in default");
    assert_eq!(c.cap(n), 0.0, "its capacity is what the default holds");
    assert_eq!(c.st.seat_reach(n), 5.0 * UNIT, "and its seat reach is the guarantee, untouched by it");
    assert_eq!(c.st.bond_headroom(n), 0.0, "what it owes takes the whole of its headroom");
    assert_eq!(c.st.drawable_seats(n), 0, "nobody who owes it carries a draw");
    assert_eq!(c.st.drawable_seats(1), 1, "while its inviter seats on its reach");

    let seat = |c: &mut Chain, j: Key| {
        c.apply(
            Tx::Sale {
                seller: Party::Member(n),
                buyer: Party::Key(j),
                amount: 1.0,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            &[j, k],
        )
    };
    assert_eq!(
        seat(&mut c, stranger(0x52, 0)),
        Err(Error(ET_BOND_EXHAUSTED)),
        "refused on the work bond, not the seat"
    );

    // Paid in kind to its inviter, the default is cured and the same reach
    // seats a row.
    c.ok(Tx::repayment(n, 1, 50.0), &[k, key(1)]);
    assert_eq!(c.st.members[&n].rep.open_default, 0, "cured");
    assert!(c.st.bond_headroom(n) >= c.st.params.bond_unit(), "its headroom pays the bond again");
    assert_eq!(seat(&mut c, stranger(0x52, 1)), Ok(()), "and its reach seats a row");
    assert_eq!(c.st.seat_reach(n), 4.0 * UNIT, "one seat unit of it");
}

/// **A seed member seats from its own seed.** A founder holds seed and no
/// in-stakes, so a rule that excluded a target's own seed arc — the credit
/// layer's no-self-seeding clause — would leave the first members of a
/// community with nobody able to bring them in.
///
/// Mutation that bites: build the seat query with `flow::capacity` instead of
/// `capacity_with_own_seed`, and `Chain::founded(1, 0)` can seat nobody.
#[test]
fn a_seed_member_seats_from_its_own_seed() {
    let mut c = Chain::founded(2, 0);
    assert_eq!(c.cap(0), 0.0, "a founding seed member's own capacity is zero");
    assert_eq!(c.st.seat_reach(0), SEED, "and its write reach is its own declaration");

    seat_through(&mut c, 0, stranger(0x42, 0)).expect("a founder brings the first member in");
    assert_eq!(c.st.seat_committed.get(&0).copied(), Some(State::to_minor(UNIT)));
    assert_eq!(c.st.seat_committed.get(&1).copied(), None, "a second founder's seed is untouched");
    assert_eq!(c.st.seat_reach(0), SEED - UNIT);
    assert_eq!(c.st.seat_reach(1), SEED);
}

/// **A community seats its seed over the unit, and then nobody.** The
/// ceiling is real — a bound that never binds is not one — and a ceremony is
/// the door that reopens it, which is the same door every seed arc comes
/// through.
#[test]
fn a_community_seats_its_seed_over_the_unit_and_then_nobody() {
    let mut c = Chain::founded(3, 0);
    let seed = 3.0 * SEED;
    let mut seated = 0u32;
    for (tag, sponsor) in (0x43u8..).zip(0..3u64) {
        seated += seat_until_refused(&mut c, sponsor, tag, None);
    }
    assert_eq!(seated as f64, seed / UNIT, "the seed over the unit, exactly");
    assert_eq!(
        State::from_minor(c.st.seat_committed.values().sum::<u64>()),
        seed,
        "and every unit of the seed is spent on a row"
    );
    for sponsor in 0..3u64 {
        assert_eq!(
            seat_through(&mut c, sponsor, stranger(0x4a, sponsor as u32)),
            Err(Error(ET_BOND_SEAT_UNBACKED)),
            "with the seed spent, nobody seats"
        );
    }

    // A ceremony is what reopens it: 2,000.00 more seed is exactly 200 rows.
    let amended = c.st.next_member;
    c.st.add_seed_member(vec![key(amended as usize)], 2_000.0)
        .expect("an amended seed member");
    let opened = seat_until_refused(&mut c, amended, 0x4b, None);
    assert_eq!(opened, 200, "2,000.00 of new seed opens exactly 200 rows");
}

/// **A seat refusal arms no saturation and charges no bond.** A member who has
/// brought in as many people as their backing carries has abused nothing, and
/// arming the counter on it would let the epoch sweep forfeit their bonds for
/// exactly that.
///
/// Mutation that bites: set `bond_denied_this_epoch` in the `ET-BND-006`
/// branch of `bond_gate`, and `ForfeitBonds` succeeds after three epochs.
#[test]
fn a_seat_refusal_arms_no_saturation_and_charges_no_bond() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, 500.0);
    assert_eq!(seat_until_refused(&mut c, 1, 0x44, Some((0, 500.0))), 50);

    for _ in 0..3 {
        c.goto(c.st.epoch + 1);
        c.back(0, 1, 500.0);
        let enc = c.st.members[&1].bond_enc();
        for n in 0..4u32 {
            assert_eq!(seat_through(&mut c, 1, stranger(0x45, n)), Err(Error(ET_BOND_SEAT_UNBACKED)));
        }
        assert_eq!(c.st.members[&1].bond_enc(), enc, "and a refused seat charges nothing");
        assert!(!c.st.members[&1].bond_denied_this_epoch, "a seat refusal is not an exhausted budget");
        assert_eq!(c.st.members[&1].bond_saturated_epochs, 0, "so nothing accumulates toward forfeiture");
    }
    c.err(Tx::ForfeitBonds { member: 1 }, &[key(0)], ET_BOND_NOT_FORFEITABLE);
}

/// **Two fresh keys under one sponsor cost two seats.** A trade may name two
/// strangers under a third established signer, and each of them is a row; the
/// work bond stays one per transaction, and the seat count is what bounds that
/// payload.
///
/// Mutation that bites: make `fresh_keys` a flag again. The WRITE still takes
/// two seats — `seat_pair` reserves one per fresh party — so what breaks is the
/// gate: `admits` says yes to a trade `apply` then refuses, which is the one
/// thing the ingress, the pre-vote screen and commit may never disagree about.
#[test]
fn two_fresh_keys_under_one_sponsor_cost_two_seats() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, 500.0);
    let reach = c.st.seat_reach(1);

    let (a, b) = (stranger(0x46, 0), stranger(0x46, 1));
    c.ok(
        Tx::Sale {
            seller: Party::Key(b),
            buyer: Party::Key(a),
            amount: 1.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[a, b, key(1)],
    );
    assert_eq!(c.st.seat_reach(1), reach - 2.0 * UNIT, "two rows, two seat units");

    // Drawn down to a single unit and a half, a two-row trade is refused where
    // a one-row trade is admitted.
    while c.st.seat_reach(1) > 1.5 * UNIT {
        let next = c.st.next_member as u32;
        seat_through(&mut c, 1, stranger(0x47, next)).expect("room for one more");
        if c.st.members[&1].bond_enc() > 0 {
            c.goto(c.st.epoch + 1);
            c.back(0, 1, 500.0);
        }
    }
    let (x, y) = (stranger(0x48, 0), stranger(0x48, 1));
    let two = Tx::Sale {
        seller: Party::Key(y),
        buyer: Party::Key(x),
        amount: 1.0,
        maturity_epochs: MATURITY,
        arb: None,
        offline: None,
    };
    assert!(
        !edet_state::bond::admits(&c.st, &two, &[x, y, key(1)]),
        "the gate must count both rows: one unit of reach does not carry two"
    );
    assert_eq!(c.apply(two, &[x, y, key(1)]), Err(Error(ET_BOND_SEAT_UNBACKED)), "and the write agrees");
    let one = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Key(x),
        amount: 1.0,
        maturity_epochs: MATURITY,
        arb: None,
        offline: None,
    };
    assert!(edet_state::bond::admits(&c.st, &one, &[x, key(1)]), "and it does carry one");
    c.ok(one, &[x, key(1)]);
}

/// **The branching shape**: two unit paths into the sponsor that share
/// nothing but a cross arc.
///
/// ```text
///   U → A → X → S        U → B → Y → S        and A → Y
/// ```
///
/// Every arc is one seat unit. A maximum flow into `S` is two units; a single
/// unit taken first runs `U→A→Y→S` — `A`'s arcs are walked in id order and
/// `Y` sorts before `X` — and leaves the residual with no path at all, because
/// a reservation never reroutes an earlier one. So this is where "two seats
/// as one flow" and "two seats one after the other" give different answers,
/// and the gate must give the write's.
///
/// The seat unit is raised to `0.10 × v_base` (the top of `SeatFraction`'s
/// range) so that one unit of backing also clears the establishment floor:
/// every member here writes from an allowance, and the shape is built in one
/// epoch, undecayed.
fn diamond() -> (Chain, MemberId) {
    let mut c = Chain::founded(1, 5);
    c.st.params.seat_fraction = 0.10;
    let unit = c.st.params.seat_unit();
    let (u, a, b, y, x, s) = (0, 1, 2, 3, 4, 5);
    c.back(u, a, unit);
    c.back(u, b, unit);
    c.back(a, y, unit);
    c.back(a, x, unit);
    c.back(b, y, unit);
    // `X → S` before `Y → S`: once `S` has an in-edge its next loan is
    // covered, and the reservation for it takes `U→A`, which is `X`'s only
    // backing — a stake is capped by the creditor's residual conferrable at
    // the moment of settlement, so `X` would confer nothing for a loan whose
    // own reservation shadowed it.
    c.back(x, s, unit);
    c.back(y, s, unit);
    assert_eq!(c.st.seat_reach(s), 2.0 * unit, "two unit paths reach the sponsor");
    (c, s)
}

/// **A two-row trade the gate admits is a two-row trade the write seats.**
/// On the branching shape one flow of two units fits and two holds in
/// sequence do not; the gate asks the sequence, so both refuse, and the same
/// sponsor still seats one row — and then, the residual having no path, not
/// a second one, which is the stated cost of never rerouting an earlier seat.
///
/// Mutation that bites: ask `can_seat_minor` for one flow of `rows × unit`
/// again. `admits` says yes, `apply` says `ET-BND-006`, and the first
/// assertion fails with the work bond charged for a trade the gate approved.
#[test]
fn the_gate_asks_the_sequence_of_holds_the_write_takes() {
    let (mut c, s) = diamond();
    let (k, j) = (stranger(0x51, 0), stranger(0x52, 0));
    let two = Tx::Sale {
        seller: Party::Key(j),
        buyer: Party::Key(k),
        amount: 1.0,
        maturity_epochs: MATURITY,
        arb: None,
        offline: None,
    };
    let signers = [k, j, key(s as usize)];
    let admitted = edet_state::bond::admits(&c.st, &two, &signers);
    let written = c.apply(two, &signers);
    assert_eq!(
        admitted,
        written.is_ok(),
        "the gate and the write must agree on the branching shape: admitted {admitted}, written {written:?}"
    );
    assert_eq!(
        written,
        Err(Error(ET_BOND_SEAT_UNBACKED)),
        "two holds in sequence do not fit where one flow of two would"
    );

    seat_through(&mut c, s, stranger(0x53, 0)).expect("one row fits on either path");
    assert_eq!(
        seat_through(&mut c, s, stranger(0x53, 1)),
        Err(Error(ET_BOND_SEAT_UNBACKED)),
        "the first hold took the cross arc and left no path: a seat is refused that a re-solve would fit"
    );
}

/// **The gate and the write agree on every state.** The gate asks
/// `can_seat_minor` for the sequence of holds `reserve_seat` will take on the
/// same state, so an admitted seat is a written row and a refused one leaves
/// the root untouched — over one-edge backings of every size and over the
/// branching shape.
///
/// Mutation that bites: give the gate the credit reservation maps, and an
/// admitted trade reaches `seat`'s unreachable `None`.
#[test]
fn the_seat_gate_and_the_seat_write_agree_on_every_state() {
    for backing in [0.0f64, 20.0, 41.0, 137.5, 500.0] {
        let mut c = Chain::founded(1, 1);
        if backing > 0.0 {
            c.back(0, 1, backing);
        }
        agree_over(&mut c, 1, &format!("backing {backing}"));
    }
    let (mut c, s) = diamond();
    agree_over(&mut c, s, "the branching shape");
}

/// Forty trades through `sponsor`, alternating one- and two-stranger trades,
/// with the gate's verdict held to the write's at each.
fn agree_over(c: &mut Chain, sponsor: MemberId, label: &str) {
    for n in 0..40u32 {
        if n % 7 == 6 {
            c.goto(c.st.epoch + 1);
        }
        // Alternating one- and two-stranger trades, because the gate counts
        // rows and the write takes one reservation per row: a gate that
        // counted a flag would admit a two-row trade with one row of reach
        // left, and a gate that asked one flow of two units would admit a
        // two-row trade two holds cannot fit.
        let k = stranger(0x49, n);
        let pair = n % 3 == 2;
        let j = stranger(0x4c, n);
        let tx = Tx::Sale {
            seller: if pair { Party::Key(j) } else { Party::Member(sponsor) },
            buyer: Party::Key(k),
            amount: 1.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        };
        let signers: Vec<Key> = if pair { vec![k, j, key(sponsor as usize)] } else { vec![k, key(sponsor as usize)] };
        let admitted = edet_state::bond::admits(&c.st, &tx, &signers);
        let want = if pair { 2 } else { 1 };
        let rows = c.st.members.len();
        let seats = c.st.seat_committed.values().sum::<u64>();
        let root = edet_state::root::state_root(&c.st).expect("a root");
        match c.apply(tx, &signers) {
            Ok(()) => {
                assert!(admitted, "{label}, row {n}: the gate refused a write that succeeded");
                assert_eq!(c.st.members.len(), rows + want, "one row per fresh key");
                assert_eq!(
                    c.st.seat_committed.values().sum::<u64>(),
                    seats + want as u64 * State::to_minor(c.st.params.seat_unit()),
                    "and one seat per row"
                );
            }
            Err(Error(ET_BOND_SEAT_UNBACKED)) => {
                assert!(!admitted, "{label}, row {n}: the gate admitted a write that refused");
                assert_eq!(
                    edet_state::root::state_root(&c.st).expect("a root"),
                    root,
                    "a refused seat leaves the root untouched — no half-seated row, no spent reservation"
                );
            }
            Err(Error(ET_BOND_EXHAUSTED)) | Err(Error(ET_BOND_NO_PAYER)) => {
                assert!(!admitted, "{label}, row {n}: the gate admitted an unpayable write");
            }
            other => panic!("{label}, row {n}: {other:?}"),
        }
    }
}

/// **A re-denomination carries the seat layer.** Every seat's hold is scaled at
/// the ROUTE level so it is still a flow, the maps are rebuilt as the exact
/// sums, and the community's remaining room is the same room in the new unit.
#[test]
fn redenomination_carries_the_seat_layer() {
    for (num, den) in [(1u64, 2u64), (2, 1), (2, 3), (7, 5)] {
        let mut c = Chain::founded(1, 1);
        c.back(0, 1, 500.0);
        for n in 0..12u32 {
            seat_through(&mut c, 1, stranger(0x50, n)).expect("half a ceiling");
            if c.st.members[&1].bond_enc() >= State::to_minor(200.0) {
                c.goto(c.st.epoch + 1);
                c.back(0, 1, 500.0);
            }
        }
        let mut control = c.clone_for_control();
        let pi = num as f64 / den as f64;
        c.st.rescale(pi);
        c.audit_now("after a re-denomination");

        let left = seat_until_refused(&mut c, 1, 0x51, Some((0, 500.0 * pi)));
        let same = seat_until_refused(&mut control, 1, 0x51, Some((0, 500.0)));
        assert_eq!(left, same, "re-denominating at {num}/{den} must not change how many rows are left");
    }
}

// ------------------------------------------------------------ the unit moves --

/// **Moving the unit leaves every standing seat where it was, and the audit
/// clean.** A seat is taken at the unit in force and never moves; invariant 7
/// compared each seat against the LIVE price, so the first downward amendment
/// of the seat unit — `SeatFraction`, the dial that moves the seat count —
/// halted every node ("a seat on 1 holds 2000 against a seat price of 1000").
/// Both bounds on a seat's size are properties of the write.
///
/// Mutation that bites: reinstate the `held.amount() > price` clause in
/// invariant 7; the amendment's own block fails the audit.
#[test]
fn moving_the_unit_leaves_every_standing_seat_where_it_was() {
    let mut c = Chain::founded(1, 2);
    c.st.params.gov_cooldown_epochs = 0;
    c.back(0, 1, 500.0);
    c.back(0, 2, 500.0);

    seat_through(&mut c, 1, stranger(0x81, 0)).expect("a seat at 0.01");
    let old = c.st.next_member - 1;
    enact(&mut c, ProposalKind::ParamChange { key: ParamKey::SeatFraction, value: 0.005 });
    edet_state::invariants::audit(&c.st).expect("a lawful amendment must not halt the chain");

    seat_through(&mut c, 2, stranger(0x82, 0)).expect("a seat at 0.005");
    let new = c.st.next_member - 1;
    let held = |c: &Chain, id: MemberId| c.st.members[&id].seat.as_ref().expect("seated").held.amount();
    assert_eq!(held(&c, old), State::to_minor(UNIT), "the old seat holds what it took");
    assert_eq!(held(&c, new), State::to_minor(UNIT / 2.0), "the new one holds the new unit");

    enact(&mut c, ProposalKind::ParamChange { key: ParamKey::SeatFraction, value: 0.01 });
    edet_state::invariants::audit(&c.st).expect("and back up is lawful too");
    assert_eq!((held(&c, old), held(&c, new)), (State::to_minor(UNIT), State::to_minor(UNIT / 2.0)));

    // The control: a re-denomination scales seats and price together and was
    // always clean; it stays clean.
    enact(&mut c, ProposalKind::Redenominate { num: 2, den: 3 });
    edet_state::invariants::audit(&c.st).expect("a re-denomination with seats standing");
}

/// The sole seed member proposes and enacts `kind`.
fn enact(c: &mut Chain, kind: ProposalKind) {
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert!(c.st.proposals[&pid].enacted, "the sole seed member carries the whole seed");
}

/// How many rows a founder declaring `SEED` seats from its own seed, and what
/// one write beyond the allowance encumbers, under the dials in force.
fn rows_and_write_price(c: &mut Chain, tag: u8) -> (u32, u64) {
    let rows = seat_until_refused(c, 0, tag, None);
    c.goto(c.st.epoch + 1);
    let used = c.st.members[&0].bond_free_used;
    c.st.members.get_mut(&0).expect("the founder").bond_free_used = c.st.params.bond_free_allowance;
    let before = c.st.members[&0].bond_enc();
    let _ = c.apply(bonded_dud(), &[key(0)]);
    let price = c.st.members[&0].bond_enc() - before;
    c.st.members.get_mut(&0).expect("the founder").bond_free_used = used;
    (rows, price)
}

/// **The seat count follows `SeatFraction`, and the write bond does not
/// move it.** One founder of 2,500 seats 250 rows at the genesis hundredth;
/// at a seat unit of two hundredths it seats 125, whatever the bond; with
/// the bond at two hundredths and the seat at one it still seats 250.
///
/// Mutation that bites: price a seat by the bond unit again
/// (`State::seat_price_minor` reading `bond_unit_minor`); the two crossed
/// rows swap, 125 where 250 is asserted and 250 where 125 is.
#[test]
fn the_seat_count_follows_the_seat_fraction_and_not_the_bond_fraction() {
    for (seat, bond, rows) in [(0.01, 0.01, 250u32), (0.02, 0.01, 125), (0.01, 0.02, 250), (0.02, 0.02, 125)] {
        let mut c = Chain::founded(1, 0);
        c.st.params.seat_fraction = seat;
        c.st.params.bond_fraction = bond;
        let seated = seat_until_refused(&mut c, 0, 0x91, None);
        assert_eq!(seated, rows, "a seed of {SEED} at a seat fraction of {seat} and a bond fraction of {bond}");
    }
}

/// **A vote halving the seat fraction doubles the rows a seed seats, and every
/// write costs what it cost.** The same founder against a control aged the
/// same: 500 rows where the control seats 250, and one write beyond the
/// allowance encumbers one bond unit, 10.00, in both.
///
/// Mutation that bites: read the bond unit for a seat; the vote moves no
/// row.
#[test]
fn a_vote_halving_the_seat_fraction_doubles_the_rows_and_moves_no_write() {
    let mut voted = Chain::founded(1, 0);
    let mut control = voted.clone_for_control();
    enact(&mut voted, ProposalKind::ParamChange { key: ParamKey::SeatFraction, value: 0.005 });
    let (rows, price) = rows_and_write_price(&mut voted, 0x92);
    let (rows_control, price_control) = rows_and_write_price(&mut control, 0x92);
    assert_eq!((rows, rows_control), (500, 250), "half the seat unit, twice the rows");
    assert_eq!((price, price_control), (State::to_minor(10.0), State::to_minor(10.0)), "and the same write price");
}

/// **A vote on the bond fraction leaves the seats where they were.** Doubled
/// by a vote, one write beyond the allowance encumbers 20.00 where the
/// control's encumbers 10.00, and the founder seats its 250 rows either way.
///
/// Mutation that bites: read the bond unit for a seat; the voted founder
/// seats 125.
#[test]
fn a_vote_on_the_bond_fraction_leaves_the_seats_where_they_were() {
    let mut voted = Chain::founded(1, 0);
    let mut control = voted.clone_for_control();
    enact(&mut voted, ProposalKind::ParamChange { key: ParamKey::BondFraction, value: 0.02 });
    let (rows, price) = rows_and_write_price(&mut voted, 0x93);
    let (rows_control, price_control) = rows_and_write_price(&mut control, 0x93);
    assert_eq!((rows, rows_control), (250, 250), "the seats where they were");
    assert_eq!((price, price_control), (State::to_minor(20.0), State::to_minor(10.0)), "and every write doubled");
}
