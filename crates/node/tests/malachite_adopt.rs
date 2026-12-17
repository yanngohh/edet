//! **A validator that cannot read the polka behind a value the others locked
//! takes the height once an operator carries the value to it**: exported beside
//! a validator that holds it (`export-undecided`), adopted into the stopped one
//! (`adopt-undecided`), and voted for at its next start, its age not asked.
//!
//! The setup is `malachite_byzantine_vote.rs`'s. Four validators of equal
//! power: A and B lock a value after a polka and precommit it; C prevoted it
//! and casts no precommit for a value (`EDET_WITHHOLD_PRECOMMITS`), so the third
//! precommit can only be D's; D comes back eleven minutes on
//! (`EDET_CLOCK_SKEW_SECS`), its home fresh, and finds the value older than a
//! live block may be. Here D also reads no polka off its vote keeper
//! (`EDET_POLKA_UNREAD`), as when that read times out: it refuses the locked
//! value at every re-proposal and the height does not finish, A and B alone
//! cannot decide it and C will not help.
//!
//! Then D is stopped, A's running home exports the value, D adopts it, and D
//! started again with both overrides still set votes for a value it now holds:
//! A, B and D decide the value A and B locked, and D's log says nothing of the
//! age bound, since no polka was read.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_adopt
//!
//! Consensus ports 28610-28613 (the metrics ports 29920-29923 are configured
//! and never bound); the nodes serve no client API.
#![cfg(feature = "malachite")]

use std::path::Path;
use std::time::{Duration, Instant};

mod common;
use common::{await_height, heights, node_log, observe, run_cli_env, run_cli_out, scratch, spawn_env, Budget};

const CONSENSUS: u16 = 28610;
const METRICS: u16 = 29920;
/// Eleven minutes: past the 600 s a live block may trail the voter's clock.
const AWAY_SECS: i64 = 660;
/// The honest validators A and B, the Byzantine C, and D, the one that was away.
const A: usize = 0;
const B: usize = 1;
const C: usize = 2;
const D: usize = 3;

/// Every value id `log` shows its node casting a `vote_type` vote for, in the
/// order cast, nil left out (`Voting vote_type=<t> value=<hex|Nil>`, INFO).
fn cast(log: &str, vote_type: &str) -> Vec<String> {
    log.lines()
        .filter_map(|line| {
            let rest = line.split(" Voting ").nth(1)?;
            let field = |name: &str| rest.split(name).nth(1).and_then(|v| v.split_whitespace().next());
            (field("vote_type=")? == vote_type)
                .then(|| field("value=").map(str::to_string))
                .flatten()
        })
        .filter(|value| value != "Nil")
        .collect()
}

/// The value ids the engine logged as `Decided`, in order.
fn decided(log: &str) -> Vec<String> {
    log.lines()
        .filter_map(|line| {
            let rest = line.split("Decided ").nth(1)?;
            rest.split("value=")
                .nth(1)
                .and_then(|v| v.split_whitespace().next())
                .map(str::to_string)
        })
        .collect()
}

/// Wait for A, B and C to lock a value: A and B precommit it, C has prevoted
/// it and cast no precommit for any value. Returns its id.
fn await_a_locked_value(home: &Path) -> String {
    let start = Instant::now();
    loop {
        let (a, b, c) = (node_log(home, A), node_log(home, B), node_log(home, C));
        if let Some(value) = cast(&a, "Precommit").first().cloned() {
            if cast(&b, "Precommit").contains(&value) && cast(&c, "Prevote").contains(&value) {
                assert!(cast(&c, "Precommit").is_empty(), "C withholds every precommit:\n{c}");
                return value;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "A, B and C never locked a value in two minutes (heights {:?})\nA:\n{a}",
            heights(home, &[A, B, C])
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// D's refusals of `value`, each a re-proposal it judged by its age, waited
/// for until there are `at_least`: an event in D's log, never a stretch of the
/// box's time. Returns the lines.
fn await_refusals(home: &Path, value: &str, at_least: usize) -> Vec<String> {
    let start = Instant::now();
    loop {
        let log = node_log(home, D);
        let refused: Vec<String> = log
            .lines()
            .filter(|l| l.contains("proposal refused: height 1 value") && l.contains(value))
            .map(str::to_string)
            .collect();
        if refused.len() >= at_least {
            return refused;
        }
        assert!(
            start.elapsed() < Duration::from_secs(300),
            "D refused the locked value {value} {} time(s) in five minutes (heights {:?})\nD's log:\n{log}",
            refused.len(),
            heights(home, &[A, B, C, D])
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// **A validator that cannot read the polka refuses the locked value at every
/// re-proposal, and the height does not finish; carried to it, the value is
/// taken and the height finishes.**
///
/// Mutation that bites: write nothing in `adopt_undecided` (return before
/// `write_undecided`): D refuses the value again after its restart and the
/// height never finishes. Keep `reload_undecided` from holding what it reads:
/// the same.
#[test]
fn a_validator_that_cannot_read_the_polka_takes_the_height_once_the_value_is_carried_to_it() {
    let home = scratch("malachite-adopt");
    run_cli_env(
        &["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", "4"],
        &[("EDET_CONSENSUS_BASE_PORT", CONSENSUS.to_string()), ("EDET_METRICS_BASE_PORT", METRICS.to_string())],
    );
    let info = ("RUST_LOG", "info".to_string());
    let honest = spawn_env(&home, &[A, B], |_| Vec::new(), std::slice::from_ref(&info));
    let byzantine =
        spawn_env(&home, &[C], |_| Vec::new(), &[info.clone(), ("EDET_WITHHOLD_PRECOMMITS", "1".to_string())]);
    let value = await_a_locked_value(&home);
    assert_eq!(heights(&home, &[A, B, C]), vec![0, 0, 0], "nothing is decided while C withholds and D is away");

    // D comes back eleven minutes on, reading no polka.
    let away = [info, ("EDET_CLOCK_SKEW_SECS", AWAY_SECS.to_string()), ("EDET_POLKA_UNREAD", "1".to_string())];
    let first = spawn_env(&home, &[D], |_| Vec::new(), &away);
    let refused = await_refusals(&home, &value, 2);
    let log = node_log(&home, D);
    assert!(
        log.contains(&format!("polka for height 1 value {value} not read: EDET_POLKA_UNREAD")),
        "the override reached D's reading of the polka:\n{log}"
    );
    assert_eq!(
        heights(&home, &[A, B, C, D]),
        vec![0, 0, 0, 0],
        "the height does not finish while D cannot read the polka: D refused the value {} time(s):\n{}",
        refused.len(),
        refused.join("\n")
    );
    assert!(!cast(&log, "Precommit").contains(&value), "D never precommits a value it refused");
    drop(first);

    // A runs; its value is exported beside it, carried, and adopted by D.
    let file = home.join("value.bin");
    let exported = run_cli_out(&[
        "malachite",
        "export-undecided",
        "--home",
        home.join(A.to_string()).to_str().unwrap(),
        "--out",
        file.to_str().unwrap(),
    ]);
    assert!(
        exported.contains(&format!("carried value {value} for height 1: a polka at round")),
        "A's export carries the locked value:\n{exported}"
    );
    let adopted = run_cli_out(&[
        "malachite",
        "adopt-undecided",
        "--home",
        home.join(D.to_string()).to_str().unwrap(),
        "--from",
        file.to_str().unwrap(),
    ]);
    assert!(
        adopted.contains(&format!("adopted value {value} for height 1: a polka at round")),
        "D adopts the locked value:\n{adopted}"
    );

    // D starts again, both overrides still set.
    let back = spawn_env(&home, &[D], |_| Vec::new(), &away);
    if let Err(why) = await_height(&home, &[A, B, D], 1, Budget::within(150)) {
        panic!(
            "the height never finished once D held the value: {why}\nheights {:?}\nD's log:\n{}",
            heights(&home, &[A, B, C, D]),
            node_log(&home, D)
        );
    }
    let log = node_log(&home, D);
    assert!(decided(&log).contains(&value), "D decided {:?}, not the locked value {value}", decided(&log));
    assert!(
        !log.contains("proposal accepted past the age bound"),
        "D took the value as one it holds, never on a polka it read:\n{log}"
    );
    assert!(!log.contains("undecided cache: value"), "D's restart held the adopted value, dropping nothing:\n{log}");
    let seen =
        observe(&home, &[A, B, D], 1, Budget::within(60)).unwrap_or_else(|why| panic!("a height all reported: {why}"));
    if let Some(split) = seen.disagreement() {
        panic!("the validators disagree: {split}");
    }

    drop(back);
    drop(byzantine);
    drop(honest);
    let _ = std::fs::remove_dir_all(&home);
}
