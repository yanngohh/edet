//! **A set halted across days resumes paused, and a node syncing past the
//! halt follows it.**
//!
//! A block's time is its proposer's, and a voter takes a live block only
//! dated within `block::MAX_PAST_SKEW_SECS` of its own clock
//! (`block::time_is_fresh`), so the block that resumes a halted chain is
//! dated at the resumption and the days between are paused
//! (`State::begin_block`). The rule is a vote's and never sync's: a node that
//! syncs past the halt afterwards takes blocks days older than its clock, and
//! refusing them would halt it (`HaltCause::Diverged`).
//!
//! The halt is played on the clock: three of four validators stop and start
//! again with `EDET_CLOCK_SKEW_SECS` two days ahead, the harness-only shift of
//! the one clock consensus reads; the fourth, stopped before them, starts last
//! with the same shift and syncs the blocks dated on both sides of the halt.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_halt
//!
//! Consensus ports 28170–28173, clear of every other engine harness; the
//! nodes serve no client API.
#![cfg(feature = "malachite")]

use std::path::Path;

mod common;
use common::{await_height, heights, node_log, observe, run_cli_env, scratch, spawn_env, Budget};

const CONSENSUS: u16 = 28170;
const METRICS: u16 = 29940;
/// Two days on: at least one whole calendar day with no block.
const HALT_SECS: i64 = 2 * 86_400;

/// The ledger a stopped node's store holds, replayed as its next start would.
fn ledger(home: &Path, index: usize) -> edet_state::State {
    let dir = home.join(index.to_string());
    let app = edet_node::engine_node::EdetApp::at(dir.clone(), None);
    let genesis = app.load_genesis().expect("the node's genesis");
    let state = edet_node::engine_node::genesis_state(&genesis).expect("its state");
    edet_node::replica::Replica::open(dir.join("edet-store"), state, 1_000)
        .expect("the store opens")
        .state
}

/// **Halted two days, resumed on the day it resumed, followed by sync.**
///
/// Four validators of equal power commit; the fourth stops, and the other
/// three, a quorum, commit on and then stop: the halt. Started two days on,
/// the three go on committing, which they do only if the blocks resuming the
/// chain are dated by their proposers' clocks and taken as fresh. The fourth,
/// started two days on as well, takes every block it missed by sync, those
/// dated two days before its clock included, and agrees with the others at
/// every height they share, with no `HALT:` in its log. Both ledgers record
/// one halt of at least a day, and each stands at the calendar day of its last
/// block less the days paused.
///
/// Mutation that bites: ask the freshness clause in
/// `engine_malachite::screen` of every value, synced ones included (drop
/// `ctx.live` from it); the fourth node refuses the first block it syncs,
/// dated two days before its clock, and halts with `Commit certificate for
/// invalid value from Sync`.
#[test]
fn a_set_halted_across_days_resumes_paused_and_a_node_syncing_past_the_halt_follows_it() {
    let home = scratch("malachite-halt");
    run_cli_env(
        &["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", "4"],
        &[("EDET_CONSENSUS_BASE_PORT", CONSENSUS.to_string()), ("EDET_METRICS_BASE_PORT", METRICS.to_string())],
    );
    let (all, three) = ([0usize, 1, 2, 3], [0usize, 1, 2]);

    let set = spawn_env(&home, &three, |_| Vec::new(), &[]);
    let fourth = spawn_env(&home, &[3], |_| Vec::new(), &[]);
    await_height(&home, &all, 4, Budget::within(180)).unwrap_or_else(|why| panic!("four validators commit: {why}"));
    drop(fourth);
    let left_at = heights(&home, &[3])[0];
    await_height(&home, &three, left_at + 3, Budget::within(180))
        .unwrap_or_else(|why| panic!("three of four are a quorum and commit on: {why}"));
    drop(set);
    let halted_at = heights(&home, &three).into_iter().max().unwrap_or(0);
    let first_run = node_log(&home, 3).len();

    let later = [("EDET_CLOCK_SKEW_SECS", HALT_SECS.to_string())];
    let resumed = spawn_env(&home, &three, |_| Vec::new(), &later);
    await_height(&home, &three, halted_at + 3, Budget::within(180)).unwrap_or_else(|why| {
        panic!(
            "the three resume, the blocks dated by their proposers' clocks taken as fresh: {why}\n{}",
            node_log(&home, 0)
        )
    });
    let top = heights(&home, &three).into_iter().max().unwrap_or(0);
    let follower = spawn_env(&home, &[3], |_| Vec::new(), &later);
    await_height(&home, &[3], top, Budget::within(180))
        .unwrap_or_else(|why| panic!("the fourth syncs past the halt: {why}\n{}", &node_log(&home, 3)[first_run..]));
    let seen =
        observe(&home, &all, 1, Budget::within(60)).unwrap_or_else(|why| panic!("a height all four reported: {why}"));
    if let Some(split) = seen.disagreement() {
        panic!("the node that synced past the halt disagrees with the others: {split}");
    }
    let second_run = node_log(&home, 3)[first_run..].to_string();
    assert!(second_run.contains("EDET_CLOCK_SKEW_SECS=172800"), "the shift reached the process: {second_run}");
    assert!(!second_run.contains("HALT:"), "syncing blocks older than its clock halts nothing: {second_run}");
    drop(follower);
    drop(resumed);

    let (ran, synced) = (ledger(&home, 0), ledger(&home, 3));
    assert_eq!(ran.pauses.len(), 1, "one halt on the record: {:?}", ran.pauses);
    assert_eq!(synced.pauses, ran.pauses, "the same record on the node that synced past it");
    for (who, st) in [("a validator that ran", &ran), ("the one that synced", &synced)] {
        let paused = st.paused_days();
        assert!(paused >= 1, "{who}: a whole day with no block is paused, not run: {:?}", st.pauses);
        assert_eq!(
            st.epoch + paused,
            edet_kernel::constants::epoch_at(st.last_begin_secs),
            "{who}: the ledger stands at its last block's day less the days paused"
        );
    }
    let _ = std::fs::remove_dir_all(&home);
}

/// **Ten minutes fast: it votes for no other proposer's block, says so, and
/// follows by sync.** Every block another validator proposes is dated more
/// than `MAX_PAST_SKEW_SECS` before its clock, so it refuses each live, with
/// a line naming its clock; the three others are a quorum and decide them, and
/// it takes each by sync, where its clock is not asked, agreeing with them at
/// every height they share and halting nowhere.
///
/// Mutation that bites: drop the line `screen` logs on the refusal; the node
/// votes for nobody and its log says nothing of why.
#[test]
fn a_validator_ten_minutes_fast_votes_for_no_other_block_says_so_and_follows_by_sync() {
    const CONSENSUS: u16 = 28174;
    const METRICS: u16 = 29944;
    let home = scratch("malachite-fast");
    run_cli_env(
        &["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", "4"],
        &[("EDET_CONSENSUS_BASE_PORT", CONSENSUS.to_string()), ("EDET_METRICS_BASE_PORT", METRICS.to_string())],
    );
    let (all, sound) = ([0usize, 1, 2, 3], [0usize, 1, 2]);
    let others = spawn_env(&home, &sound, |_| Vec::new(), &[]);
    let fast = spawn_env(&home, &[3], |_| Vec::new(), &[("EDET_CLOCK_SKEW_SECS", "700".to_string())]);
    // The shift is asked of the child at its start, from the kernel's copy of
    // its environment and its own boot line, so a run where it never arrived
    // says so there and with what the child held, not after a sync any
    // unshifted validator would also pass. A vforked child runs before the
    // kernel has laid out its new arguments and environment, which read empty
    // until then: its command line filled is the sign they are.
    let pid = fast.pid(0);
    let laid_out = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::fs::read(format!("/proc/{pid}/cmdline")).map_or(true, |c| c.is_empty()) {
        assert!(std::time::Instant::now() < laid_out, "the fast validator's process never showed its command line");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
    let held: Vec<String> = environ
        .split(|&b| b == 0)
        .map(|v| String::from_utf8_lossy(v).into_owned())
        .filter(|v| v.starts_with("EDET_"))
        .collect();
    assert!(held.iter().any(|v| v == "EDET_CLOCK_SKEW_SECS=700"), "the child's environment holds the shift: {held:?}");
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !node_log(&home, 3).contains("EDET_CLOCK_SKEW_SECS=700") {
        assert!(
            std::time::Instant::now() < until,
            "the fast validator booted without saying its shift (environment {held:?}):\n{}",
            node_log(&home, 3)
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    }

    await_height(&home, &sound, 8, Budget::within(180))
        .unwrap_or_else(|why| panic!("three of four sound validators are a quorum and commit: {why}"));
    let top = heights(&home, &sound).into_iter().max().unwrap_or(0);
    await_height(&home, &[3], top, Budget::within(150))
        .unwrap_or_else(|why| panic!("the fast validator follows by sync: {why}\n{}", node_log(&home, 3)));
    let seen =
        observe(&home, &all, 1, Budget::within(60)).unwrap_or_else(|why| panic!("a height all four reported: {why}"));
    if let Some(split) = seen.disagreement() {
        panic!("the fast validator disagrees with the others: {split}");
    }
    let log = node_log(&home, 3);
    assert!(log.contains("EDET_CLOCK_SKEW_SECS=700"), "the shift reached the process: {log}");
    assert!(
        log.contains("proposal refused: height") && log.contains("this node's clock is fast"),
        "it says why: {log}"
    );
    assert!(!log.contains("HALT:"), "a block older than its clock, synced, halts nothing: {log}");
    drop(fast);
    drop(others);
    let _ = std::fs::remove_dir_all(&home);
}
