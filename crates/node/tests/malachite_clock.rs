//! **A validator whose clock is ten minutes slow stops, says so, and comes
//! back once the clock is right.**
//!
//! A proposer's block time may lead a validator's clock by
//! `block::MAX_FUTURE_SKEW_SECS`; past that the validator screens the block
//! `Invalid`. The quorum decides it anyway, the block and its certificate
//! reach the slow validator by sync, and upstream blocks its consensus until
//! the process restarts, saying so in one log line and nothing else. Left
//! there, the node answered `/health` ok and served a ledger that had stopped
//! (`engine_halt`, `HaltCause::Diverged`).
//!
//! The clock is moved by `EDET_CLOCK_SKEW_SECS`, a harness-only shift of the
//! one clock consensus reads (`EdetApp::start`'s `time_source`), set on the
//! slow node's process alone.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_clock
//!
//! Consensus ports 28160–28163, clear of every other engine harness; the
//! nodes serve no client API.
#![cfg(feature = "malachite")]

use std::process::{Child, ExitStatus};
use std::time::{Duration, Instant};

mod common;
use common::{await_height, heights, node_log, observe, run_cli_env, scratch, spawn_env, Budget};

const CONSENSUS: u16 = 28160;
const METRICS: u16 = 29990;
/// Further behind than the 600 s a block time may lead a validator's clock.
const SLOW_SECS: i64 = -700;

/// Wait for a child to exit, or `None` at the ceiling.
fn exit_within(child: &mut Child, ceiling: Duration) -> Option<ExitStatus> {
    let start = Instant::now();
    while start.elapsed() < ceiling {
        if let Some(status) = child.try_wait().expect("poll the child") {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    None
}

/// **Ten minutes slow: halted, exited non-zero, rejoined after the fix.**
///
/// Four validators of equal power, so the three with a sound clock are a
/// quorum and go on without the fourth. The fourth refuses the first block
/// another validator proposes, and the claims are what it does then: it logs
/// `HALT:` naming upstream's line, exits non-zero within the budget, and
/// commits nothing past the height it refused; started again without the
/// override it replays its consensus log, takes the block by sync and agrees
/// with the others at every height they share.
///
/// Mutation that bites: drop the `diverged()` branch of `engine_malachite::run`'s
/// loop (or `CONSENSUS_TARGET` from `engine_halt::watched`). The slow node
/// then sits at the refused height with its process alive until the ceiling,
/// which is the defect: `/health` ok, every read served from a stopped
/// ledger, no alert.
#[test]
fn a_validator_ten_minutes_slow_halts_exits_and_rejoins_once_its_clock_is_right() {
    let home = scratch("malachite-clock");
    run_cli_env(
        &["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", "4"],
        &[("EDET_CONSENSUS_BASE_PORT", CONSENSUS.to_string()), ("EDET_METRICS_BASE_PORT", METRICS.to_string())],
    );

    let sound = [0usize, 1, 2];
    let others = spawn_env(&home, &sound, |_| Vec::new(), &[]);
    let mut slow = spawn_env(&home, &[3], |_| Vec::new(), &[("EDET_CLOCK_SKEW_SECS", SLOW_SECS.to_string())]);

    await_height(&home, &sound, 5, Budget::within(180))
        .unwrap_or_else(|why| panic!("three of four sound validators are a quorum and must commit: {why}"));

    let status = exit_within(&mut slow.0[0], Duration::from_secs(150)).unwrap_or_else(|| {
        panic!(
            "the slow validator never exited: it sits at {:?} with its consensus blocked and its process up\n{}",
            heights(&home, &[3]),
            node_log(&home, 3)
        )
    });
    let log = node_log(&home, 3);
    assert!(!status.success(), "a halt is not a clean exit: {status}\n{log}");
    assert!(
        log.contains("HALT: the validators certified")
            && log.contains("Commit certificate for invalid value from Sync"),
        "the halt names what upstream said: {log}"
    );
    assert!(log.contains("EDET_CLOCK_SKEW_SECS=-700"), "the override reached the process: {log}");
    let stopped_at = heights(&home, &[3])[0];
    let top = heights(&home, &sound).into_iter().max().unwrap_or(0);
    assert!(stopped_at < top, "the slow validator stopped below the others: {stopped_at} against {top}");
    drop(slow);

    // The clock fixed: the same home, no override. The consensus log is
    // replayed (the old verdict with it) and the block comes again by sync.
    let fixed = spawn_env(&home, &[3], |_| Vec::new(), &[]);
    let target = heights(&home, &sound).into_iter().max().unwrap_or(0);
    await_height(&home, &[3], target, Budget::within(150)).unwrap_or_else(|why| {
        panic!("with its clock right the validator must rejoin by sync: {why}\n{}", node_log(&home, 3))
    });
    let all = [0usize, 1, 2, 3];
    let seen =
        observe(&home, &all, 1, Budget::within(60)).unwrap_or_else(|why| panic!("a height all four reported: {why}"));
    if let Some(split) = seen.disagreement() {
        panic!("the validator that rejoined disagrees with the others: {split}");
    }
    let restarted = node_log(&home, 3);
    let second_run = &restarted[log.len()..];
    assert!(!second_run.contains("HALT:"), "the restart with a sound clock halts nothing: {second_run}");

    drop(fixed);
    drop(others);
    let _ = std::fs::remove_dir_all(&home);
}
