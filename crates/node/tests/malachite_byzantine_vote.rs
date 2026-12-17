//! **A validator that was away longer than a live block may trail votes for the
//! value the others locked, and the height finishes, though a Byzantine
//! validator withholds the precommit that would finish it without that
//! validator.**
//!
//! A live proposal is voted for only when it is dated within
//! `block::MAX_PAST_SKEW_SECS` of the voter's clock (`engine_malachite::screen`),
//! except a value the voter holds and a value more than two thirds of the power
//! prevoted. Four validators of equal power make the arithmetic bare: A and B
//! lock a value after a polka and precommit it; C prevoted it and casts no
//! precommit for it; the third precommit can only be D's. D was away while the
//! value was proposed, has never held it, and finds it older than the bound.
//!
//! The claim: the polka is the answer. A value more than two thirds of the
//! power prevoted was judged fresh by more than a third of the honest power
//! when it was proposed, and D's own vote keeper holds that polka (the
//! certificate a re-proposal publishes ahead of the value), so D votes for the
//! value, says so in its log, and the height finishes with A, B and D on the
//! value A and B locked, with no operator action. Without it D refuses the
//! value at every round and the height never finishes.
//!
//! Two harness-only faults, each refused by a release build on a real chain:
//!
//! - C runs with `EDET_WITHHOLD_PRECOMMITS`: its prevotes stand and every
//!   precommit it casts for a value is cast nil (upstream's
//!   `force_precommit_nil` attack), so no height is decided with C's vote.
//! - D starts only once A and B have locked, with `EDET_CLOCK_SKEW_SECS` eleven
//!   minutes ahead, so the value is older than a live block may be on D's clock
//!   and D has never held it: a validator that was away, its home fresh and
//!   written by nothing but its own node.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_byzantine_vote
//!
//! Consensus ports 28600-28603 (the metrics ports 29946-29949 are configured
//! and never bound); the nodes serve no client API.
#![cfg(feature = "malachite")]

use std::path::Path;

mod common;
use common::{await_height, heights, node_log, observe, run_cli_env, scratch, spawn_env, Budget};

const CONSENSUS: u16 = 28600;
const METRICS: u16 = 29946;
/// Eleven minutes: past the 600 s a live block may trail the voter's clock.
const AWAY_SECS: i64 = 660;
/// The honest validators A and B, the Byzantine C, and D, the one that was away.
const A: usize = 0;
const B: usize = 1;
const C: usize = 2;
const D: usize = 3;

/// Every value id `log` shows its node casting a `vote_type` vote for, in the
/// order cast, nil left out. The engine prints `Voting vote_type=<t>
/// value=<hex|Nil> round=<r>` at INFO, which the node's default filter leaves
/// out, so every node here runs under `RUST_LOG=info`.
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

/// Wait for the cluster of three to lock a value: A and B precommit it, C has
/// prevoted it and cast no precommit for any value. Returns its id.
fn await_a_locked_value(home: &Path) -> String {
    let start = std::time::Instant::now();
    loop {
        let (a, b, c) = (node_log(home, A), node_log(home, B), node_log(home, C));
        if let Some(value) = cast(&a, "Precommit").first().cloned() {
            if cast(&b, "Precommit").contains(&value) && cast(&c, "Prevote").contains(&value) {
                assert!(
                    cast(&c, "Precommit").is_empty(),
                    "C withholds every precommit, but its log shows one for a value:\n{c}"
                );
                return value;
            }
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(120),
            "A, B and C never locked a value in two minutes (heights {:?})\nA:\n{a}",
            heights(home, &[A, B, C])
        );
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// **A validator that was away eleven minutes votes for the value two thirds
/// of the power prevoted, and the height finishes without an operator.**
///
/// Without the rule D refuses the locked value at every round (its log says
/// `proposal refused: ... dated`), A and B alone cannot decide, C will not
/// help, and the height sits where it is: the wait below ends at its
/// ceiling with no node past height 0. With it D accepts the value on the
/// polka its vote keeper holds, logs that it did, and A, B and D decide the
/// value A and B locked.
///
/// Mutation that bites: drop the polka clause from `reassemble_proposal_part`
/// (`justified` always false). D refuses the value again and the height never
/// finishes.
#[test]
fn a_validator_away_eleven_minutes_votes_for_a_value_a_polka_justifies_and_the_height_finishes() {
    let home = scratch("malachite-byzantine-vote");
    run_cli_env(
        &["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", "4"],
        &[("EDET_CONSENSUS_BASE_PORT", CONSENSUS.to_string()), ("EDET_METRICS_BASE_PORT", METRICS.to_string())],
    );
    let info = ("RUST_LOG", "info".to_string());

    // A, B and C: three of four is a quorum for a prevote and not for a
    // precommit C will not cast, so they lock a value and cannot decide it.
    let honest = spawn_env(&home, &[A, B], |_| Vec::new(), std::slice::from_ref(&info));
    let byzantine =
        spawn_env(&home, &[C], |_| Vec::new(), &[info.clone(), ("EDET_WITHHOLD_PRECOMMITS", "1".to_string())]);
    let value = await_a_locked_value(&home);
    assert_eq!(heights(&home, &[A, B, C]), vec![0, 0, 0], "nothing is decided while C withholds and D is away");
    assert!(node_log(&home, C).contains("EDET_WITHHOLD_PRECOMMITS"), "the override reached C");

    // D comes back eleven minutes on: a fresh home, its clock ahead, the value
    // never held.
    let away = spawn_env(&home, &[D], |_| Vec::new(), &[info, ("EDET_CLOCK_SKEW_SECS", AWAY_SECS.to_string())]);
    let finished = await_height(&home, &[A, B, D], 1, Budget::within(150));
    let log = node_log(&home, D);
    let refusals: Vec<&str> = log.lines().filter(|l| l.contains("proposal refused")).collect();
    if let Err(why) = finished {
        panic!(
            "the height never finished with D back: {why}\nheights {:?}; D refused the locked value {value} {} \
             time(s):\n{}\nD's log:\n{log}",
            heights(&home, &[A, B, C, D]),
            refusals.len(),
            refusals.join("\n"),
        );
    }

    // On the value A and B locked, the others agreeing at the height they
    // share, and D saying why it voted for a value its clock called old.
    assert!(decided(&log).contains(&value), "D decided {:?}, not the locked value {value}", decided(&log));
    assert!(
        log.contains("proposal accepted past the age bound") && log.contains(&value),
        "D's log must say it voted for the old value on a polka:\n{log}"
    );
    assert!(log.contains("EDET_CLOCK_SKEW_SECS=660"), "the override reached D");
    let seen =
        observe(&home, &[A, B, D], 1, Budget::within(60)).unwrap_or_else(|why| panic!("a height all reported: {why}"));
    if let Some(split) = seen.disagreement() {
        panic!("the validators disagree: {split}");
    }

    drop(away);
    drop(byzantine);
    drop(honest);
    let _ = std::fs::remove_dir_all(&home);
}
