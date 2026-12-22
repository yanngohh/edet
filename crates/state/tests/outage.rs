//! **The ledger's epoch counts the days the chain ran.** A calendar day in
//! which no block committed is not a ledger day: an idle chain commits an
//! empty block about once a second, so a day with none is a halt, and the
//! block that resumes advances the ledger one epoch, recording the days it
//! missed (`State::pauses`). Every clock stamped in ledger epochs — a
//! maturity, the levy's slices, a listing's run-down, the vote's lapse, the
//! decay of a stake, an envelope's window — pauses with the chain, and no row
//! is written for it. What turns a ledger epoch back into a day is
//! `State::calendar_epoch`.
//!
//! The counterfactual every scene here reads is a copy of the same chain that
//! RAN one day where the other halted many: both stand on the same ledger
//! day, so they are one ledger but for the record of the pause and the clock.

mod common;

use common::*;
use edet_kernel::constants as k;
use edet_state::root::state_root;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

/// The calendar day a scene's chain catches up at: early enough that the
/// fixture's accounts, seated at genesis, are inside their retention window.
const TODAY: u64 = 40;
/// A calendar day well past what one block of a fresh chain's climb reaches.
const FAR: u64 = 20_000;

/// A chain caught up with the wall clock at `TODAY`: its first block reaches
/// the day, and from there a day with no block is a pause.
fn running(seeds: usize, members: usize) -> Chain {
    let mut c = Chain::founded(seeds, members);
    c.goto(TODAY);
    assert_eq!((c.st.epoch, c.st.paused_days()), (TODAY, 0), "caught up, nothing paused");
    c
}

/// The chain halted `days` whole days, and a copy of it that ran one day
/// instead.
fn halted_and_ran(c: &Chain, days: u64) -> (Chain, Chain) {
    let mut halted = c.clone_for_control();
    let mut ran = c.clone_for_control();
    halted.outage(days);
    ran.goto(c.st.epoch + 1);
    assert_eq!(halted.st.epoch, ran.st.epoch, "the halt resumes the ledger one day on, as the day that ran");
    (halted, ran)
}

/// **One ledger but for the pause and the clock**: `halted` with the record
/// of its outage and its block's time put back to `ran`'s has `ran`'s root,
/// every member, row, stake and hold among it.
fn one_ledger(halted: &State, ran: &State) {
    let mut a = halted.clone();
    a.pauses = ran.pauses.clone();
    a.last_begin_secs = ran.last_begin_secs;
    assert_eq!(state_root(&a), state_root(ran), "nothing stamped in ledger epochs moved across the halt");
}

/// **An outage across a date is no default.** A covered purchase falls due
/// at ledger epoch M. The chain's last block is on day M − 1 and the next on
/// calendar day M + 5: the five days between had no block, so the ledger
/// resumes at M, the row is live and due at M still, and the day it falls on
/// is five days later. An envelope signed before the halt, valid to M, is
/// still valid. One more day the chain runs, and the row defaults as any row
/// does past its date.
///
/// Mutation that bites: force the days paused to 0 in `State::begin_block`
/// (`raw_target` the calendar day); the halt's block jumps to M + 5 and
/// marks the row a default, and the envelope is `ET-TX-002`.
#[test]
fn an_outage_spanning_a_maturity_marks_no_default() {
    let mut c = running(1, 2);
    let (d, s) = (1u64, 2u64);
    c.back(0, d, 500.0);
    let row = c.lend(s, d, 100.0);
    let due = c.st.contracts[&row].maturity_epoch;
    assert!(c.st.contracts[&row].covered, "a covered purchase");
    c.goto(due - 1);
    assert_eq!(c.st.calendar_epoch(due), due, "due on its own day while the chain runs");
    let window = (c.tx_id(), due);

    c.outage(5);
    assert_eq!(c.st.epoch, due, "the ledger resumes on the day after the one it stopped in");
    assert_eq!(c.st.pauses.iter().map(|(&e, &d)| (e, d)).collect::<Vec<_>>(), vec![(due, 5)]);
    let r = &c.st.contracts[&row];
    assert_eq!((r.status, r.maturity_epoch), (ContractStatus::Active, due), "live, and due when it was");
    assert_eq!(c.st.calendar_epoch(due), due + 5, "on the day five days later");
    assert_eq!(c.st.epoch_start(due), k::epoch_start(due + 5));
    assert_eq!(k::epoch_at(c.st.last_begin_secs), c.st.calendar_epoch(c.st.epoch), "the ledger's day is today");
    c.0.apply_raw(Tx::repayment(d, s, 1.0), window.0, window.1, &[key(d as usize), key(s as usize)])
        .expect("an envelope signed before the halt is valid to its ledger epoch");

    c.goto(due + 1);
    assert_eq!(c.st.contracts[&row].status, ContractStatus::Expired, "a day past its date, as any row");
    assert_eq!(c.st.paused_days(), 5, "running pauses nothing more");
}

/// **The levy lends no more across a halt than across a day.** A seed member
/// leaves its leg unpaid past its date, and the term after lends it a slice a
/// boundary. Halted twenty days, the chain lends one slice at the block that
/// resumes it, as a chain that ran one day does: the holders lend nothing for
/// days nobody could trade or sell to pay it.
///
/// Mutation that bites: force the days paused to 0 in `State::begin_block`;
/// the block after the halt crosses twenty-one boundaries and lends
/// twenty-one slices.
#[test]
fn the_levy_lends_no_slice_for_the_days_the_chain_did_not_run() {
    let mut c = running(2, 4);
    c.st.params.lapse = true;
    c.st.params.fade_terms = 4.0;
    let (s, d, x, y) = (0u64, 2u64, 3u64, 4u64);
    c.back(1, y, 1_000.0);
    c.back(s, d, 1_000.0);
    let row = c.lend(x, d, 1_000.0);
    c.default_on(row);
    let leg = c.st.members[&s].legs[0].0;
    let due = c.st.contracts[&leg].maturity_epoch;
    c.goto(due + 1);
    let first = c.st.contracts[&leg].lent;
    assert!(first > 0 && first < c.st.contracts[&leg].outstanding, "the first slice is lent");

    let (halted, ran) = halted_and_ran(&c, 20);
    let lent = halted.st.contracts[&leg].lent;
    assert_eq!(lent, ran.st.contracts[&leg].lent, "one slice, as a day that ran lends");
    assert!(lent < 3 * first, "two slices in all, not twenty-one: {lent} against {first} a slice");
    one_ledger(&halted.st, &ran.st);
}

/// **A listing runs down no more across a halt than across a day.** S holds
/// a part stamped a window ahead and lists B, who owes the community; each
/// boundary runs the part down a day's step of its line into B's debt.
/// Halted thirty days, it runs down one day's step, and B's debt with it, as
/// a chain that ran one day does; the stake behind B decays one epoch's
/// worth.
///
/// Mutation that bites: force the days paused to 0 in `State::begin_block`;
/// the halt's block runs thirty-one days of the line into B.
#[test]
fn a_listing_runs_down_no_more_across_a_halt_than_across_a_day() {
    let mut c = running(1, 3);
    c.st.params.lapse = true;
    c.st.params.fade_terms = 4.0;
    let (s, b) = (1u64, 2u64);
    c.back(0, b, 500.0);
    c.back(0, s, 100.0);
    c.ok(Tx::ListBeneficiaries { supporter: s, entries: vec![(b, 1.0)] }, &[key(s as usize)]);
    c.ok(
        Tx::Sale {
            seller: Party::Member(s),
            buyer: Party::Member(b),
            amount: 100.0,
            maturity_epochs: 300,
            arb: None,
            offline: None,
        },
        &[key(s as usize), key(b as usize)],
    );
    c.goto(c.st.epoch + 10);
    let (held, owed) = (c.st.members[&s].pos, c.st.members[&b].debt_out);
    assert!(held > 0 && held < State::to_minor(100.0), "the part is running down: {held}");

    let (halted, ran) = halted_and_ran(&c, 30);
    let step = held - ran.st.members[&s].pos;
    assert!(step > 0, "a day runs a step of the line down");
    assert_eq!(halted.st.members[&s].pos, held - step, "one step across the halt");
    assert_eq!(halted.st.members[&b].debt_out, owed - step, "into B's debt, and no more");
    let edge = |c: &Chain| c.st.edges.get(&(0, b as usize)).copied();
    assert_eq!(edge(&halted), edge(&ran), "and the stake behind B decayed one epoch");
    one_ledger(&halted.st, &ran.st);
}

/// **A vote lapses on the days the chain ran, never on a halt.** A founding
/// seed member signs nothing after the founding, and its vote lapses past
/// `FRANCHISE_SILENCE_TERMS` of the chain's terms. On the day before it
/// lapses the chain halts for a term: it resumes on the last day the vote
/// stands, the vote and the live roll whole, as a chain that ran one day
/// stands; the day after, it lapses.
///
/// Mutation that bites: force the days paused to 0 in `State::begin_block`;
/// the halt's block reaches thirty days past the lapse and the founder votes
/// with nothing.
#[test]
fn a_vote_lapses_on_the_days_the_chain_ran_and_not_on_a_halt() {
    let mut c = running(2, 1);
    let w = 1u64;
    let at = c.st.vote_lapses_at(w).expect("a seed member");
    assert_eq!(at, TODAY + k::FRANCHISE_SILENCE_TERMS * c.st.params.min_maturity_epochs);
    c.goto(at - 1);
    let roll = c.st.live_external_minor();

    let (mut halted, ran) = halted_and_ran(&c, 30);
    assert_eq!(halted.st.epoch, at);
    assert_eq!(halted.st.vote_lapses_at(w), Some(at), "the lapse is where it was in ledger epochs");
    assert_eq!(halted.st.calendar_epoch(at), at + 30, "and a month later in days");
    assert!(!halted.st.vote_lapsed(w), "the founder still votes");
    assert_eq!(halted.st.live_external_minor(), roll, "with its whole seed");
    one_ledger(&halted.st, &ran.st);
    halted.goto(at + 1);
    assert!(halted.st.vote_lapsed(w), "and its silence lapses it the day after");
}

/// **A chain that runs pauses nothing.** A block a day; many blocks a day; a
/// gap of nearly two days that crosses one day's boundary; a block on the
/// first second of the next day after the last second of a day: each day had
/// a block, and the ledger moved a day each. One day with no block between
/// the last second of a day and the first of the day after next is a pause of
/// one.
///
/// Mutation that bites: pause where the clock moved a day at all in
/// `State::begin_block` (`cal_now > cal_prev` for `cal_now > cal_prev + 1`);
/// the first daily block pauses.
#[test]
fn a_chain_that_runs_pauses_nothing() {
    let mut c = running(1, 1);
    for d in TODAY + 1..=TODAY + 7 {
        c.begin(k::epoch_start(d));
    }
    assert_eq!((c.st.epoch, c.st.paused_days()), (TODAY + 7, 0), "a block a day");
    for hour in 1..=72 {
        c.begin(k::epoch_start(TODAY + 7) + hour * 3_600);
    }
    assert_eq!((c.st.epoch, c.st.paused_days()), (TODAY + 10, 0), "many blocks a day");
    c.begin(k::epoch_start(TODAY + 11));
    c.begin(k::epoch_start(TODAY + 13) - 1);
    assert_eq!((c.st.epoch, c.st.paused_days()), (TODAY + 12, 0), "nearly two days, one boundary");
    c.begin(k::epoch_start(TODAY + 13));
    assert_eq!((c.st.epoch, c.st.paused_days()), (TODAY + 13, 0), "the last second of a day, the first of the next");
    assert!(c.st.pauses.is_empty());

    c.begin(k::epoch_start(TODAY + 14) - 1);
    c.begin(k::epoch_start(TODAY + 15) + 1);
    assert_eq!((c.st.epoch, c.st.paused_days()), (TODAY + 14, 1), "a day with no block between is a pause of one");
}

/// **A fresh chain's climb pauses nothing, whatever its gaps.** Genesis
/// stands at epoch 0 and its first blocks climb `MAX_EPOCH_ADVANCE_PER_BLOCK`
/// epochs each until the ledger reaches the day: days between those blocks
/// are days of a ledger that has not caught up, so none is a pause. The block
/// that reaches the day stamps the founders; from there a day with no block
/// is one.
///
/// Mutation that bites: read every block after the first as caught up in
/// `State::begin_block` (drop `self.epoch + paused == cal_prev`); the
/// climb's second block pauses nearly ten thousand days.
#[test]
fn a_fresh_chains_climb_pauses_nothing_whatever_its_gaps() {
    let mut c = Chain::founded(1, 1);
    c.begin(k::epoch_start(FAR));
    assert_eq!(c.st.epoch, k::MAX_EPOCH_ADVANCE_PER_BLOCK, "the first block climbs its clamp");
    c.begin(k::epoch_start(FAR + 3));
    c.begin(k::epoch_start(FAR + 9));
    assert_eq!((c.st.epoch, c.st.paused_days()), (FAR + 9, 0), "three blocks days apart, nothing paused");
    assert!(c.st.members.values().all(|m| m.last_signed_epoch == FAR + 9), "stamped where the clock was reached");
    c.outage(2);
    assert_eq!(c.st.pauses.iter().map(|(&e, &d)| (e, d)).collect::<Vec<_>>(), vec![(FAR + 10, 2)], "caught up");
}

/// **The day of every ledger epoch is exact across two outages.** The chain
/// runs, halts three days, runs, halts seven: an epoch before both is its own
/// day, the epoch each outage resumed at is the day it resumed on, an epoch
/// between is three days on, one after both ten, today's is today, and one
/// not yet reached is projected with every pause so far.
///
/// Mutation that bites: read the pauses before `e` in `State::calendar_epoch`
/// (`range(..e)` for `range(..=e)`); the epoch an outage resumed at is dated
/// to the day it stopped in.
#[test]
fn the_day_of_every_epoch_is_exact_across_two_outages() {
    let mut c = running(1, 1);
    c.goto(TODAY + 5);
    c.outage(3);
    let first = c.st.epoch;
    assert_eq!((first, k::epoch_at(c.st.last_begin_secs)), (TODAY + 6, TODAY + 9));
    c.goto(first + 4);
    c.outage(7);
    let second = c.st.epoch;
    c.goto(second + 2);
    assert_eq!(c.st.pauses.iter().map(|(&e, &d)| (e, d)).collect::<Vec<_>>(), vec![(first, 3), (second, 10)]);

    let day = |e: u64| c.st.calendar_epoch(e);
    assert_eq!(day(TODAY + 2), TODAY + 2, "before both");
    assert_eq!(day(first - 1), first - 1, "the day the chain stopped in");
    assert_eq!(day(first), first + 3, "the day it resumed on");
    assert_eq!(day(second - 1), second - 1 + 3, "between");
    assert_eq!(day(second), second + 10, "after both");
    assert_eq!(day(c.st.epoch), k::epoch_at(c.st.last_begin_secs), "today is today");
    assert_eq!(day(c.st.epoch + 100), c.st.epoch + 110, "a day not yet reached, projected");
    assert_eq!(c.st.epoch_start(second), k::epoch_start(second + 10));

    // And back: every day the chain ran is its epoch's, and a day of a halt
    // belongs to the epoch the chain stopped in.
    for e in [TODAY + 2, first - 1, first, second - 1, second, c.st.epoch, c.st.epoch + 100] {
        assert_eq!(c.st.ledger_epoch_on(day(e)), e, "epoch {e}");
    }
    assert_eq!(c.st.ledger_epoch_on(first + 1), first - 1, "a day of the first halt");
    assert_eq!(c.st.ledger_epoch_on(second - 1 + 3 + 7), second - 1, "the last day of the second");
}

/// **Two replicas across an outage hold one root, and the pauses are in
/// it.** The same blocks over the same ledger, a halt among them, reach the
/// same root; a ledger differing only in what it records of its pauses has
/// another, since the record decides what day every date is and whether the
/// next block resumes.
///
/// Mutation that bites: leave `pauses` out of `root::LedgerLeaf`; the forged
/// record hashes to the honest root.
#[test]
fn two_replicas_across_an_outage_hold_one_root_and_the_pauses_are_in_it() {
    let mut a = running(1, 2);
    a.back(0, 1, 200.0);
    let row = a.lend(2, 1, 50.0);
    let mut b = a.clone_for_control();
    for c in [&mut a, &mut b] {
        c.goto(TODAY + 3);
        c.outage(4);
        c.goto(c.st.epoch + 2);
        c.repay(row, 10.0);
    }
    assert_eq!(state_root(&a.st), state_root(&b.st), "one ledger");
    assert_eq!(a.st.paused_days(), 4);
    let mut forged = a.st.clone();
    if let Some(days) = forged.pauses.values_mut().next_back() {
        *days += 1;
    }
    assert_ne!(state_root(&forged), state_root(&a.st), "a forged record of the pauses is another ledger");
}

/// **A long halt resumes where it stopped.** A chain halted for a year, or
/// restored from a snapshot under a new validator set, resumes the day after
/// its last: no cap on a pause, and nothing falls due for it.
#[test]
fn a_halt_of_a_year_resumes_the_day_after_the_last() {
    let mut c = running(1, 2);
    let (d, s) = (1u64, 2u64);
    c.back(0, d, 500.0);
    let row = c.lend(s, d, 100.0);
    let at = c.st.epoch;
    c.outage(400);
    assert_eq!((c.st.epoch, c.st.paused_days()), (at + 1, 400));
    assert_eq!(c.st.contracts[&row].status, ContractStatus::Active, "nothing fell due");
    let due = c.st.contracts[&row].maturity_epoch;
    c.goto(due);
    assert_eq!(c.st.contracts[&row].status, ContractStatus::Active, "the term runs on the days the chain runs");
    c.goto(due + 1);
    assert_eq!(c.st.contracts[&row].status, ContractStatus::Expired);
}
