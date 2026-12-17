//! **Seven validators of unequal power**, the largest set any other harness
//! runs being five of equal power.
//!
//! The powers are 30, 20, 15, 12, 10, 8 and 5, a hundred in all, so a vote
//! counts as many times as its validator's power and more than two thirds of
//! the power is 67. Every validator listens on a loopback address of its own
//! (127.0.0.20 to 127.0.0.26): the transport admits five connections from one
//! address, and a testnet's seven validators on 127.0.0.1 would leave the one
//! every other dials with six.
//!
//! Five claims, each decided by what the chain logs and commits and not by
//! the speed of the box (the one stretch of wall time, twenty seconds, waits
//! for something NOT to happen and opens only once the chain has settled):
//!
//!   - **seven unequal validators commit and agree**;
//!   - **the proposer turns by power**: `EdetContext::select_proposer` names, for
//!     round 0 of a height, the validator owning slot `height % total` of the
//!     validators laid end to end in power-descending order, each as wide as
//!     its power, and for round `r` the validator `r` places on in that order.
//!     It is computed here from the rule as written and held against the
//!     proposer each node's log names for every round it started and, for every
//!     height, against the node that built the value that was decided;
//!   - **a third of the COUNT stopped, not of the POWER, does not stop the
//!     chain**: the validators of power 10, 8 and 5 are 3 of 7 and 23% of the
//!     power, and the four that remain hold 77, every one of them needed for
//!     the 67 a commit takes;
//!   - **a stopped validator costs one round a height, whatever its power**: the
//!     30, the largest, stopped, leaves 70, still enough, and every height it
//!     would have proposed is decided in round 1, or 2 on a box that delays a
//!     live proposer past its timeout;
//!   - **more than a third of the POWER stopped halts it until it returns**:
//!     the 30 and the 5 are 2 of 7 and 35%, and the five that remain hold 65.
//!
//! **What a stopped validator costs is read off the rule.** A height whose
//! round 0 belongs to a stopped validator meets one failed round for each
//! stopped validator in a row from it in the order, a propose timeout and a
//! precommit timeout, `4 + r` seconds at round `r` (`LinearTimeouts::default`),
//! and then a live proposer's. The 30 alone costs one round; the 10, the 8 and
//! the 5, which end the order, cost three, two and one. The probes read the
//! round each height was decided in and bound it from both sides by the code
//! alone: never before the first round whose proposer is live (no stopped
//! validator proposes), and no later than one round past it (a live proposer
//! whose round a loaded box delays past its timeout adds a round, and the bound
//! allows exactly one). A height the slot rule would have run through a longer
//! run of stopped slots is decided far inside that bound, so the bound tells
//! the two rules apart on every such height, which the probes check they have.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_weighted --test-threads=1
//!
//! Consensus ports 29010-29016, 29017-29023, 29024-29030, 29031-29037 and
//! 29038-29044, one range a probe; their metrics ports (29060-29066) are
//! configured and never bound. The nodes serve no client API.
#![cfg(feature = "malachite")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod common;
use common::{
    await_height, decisions, found, heights, info_logs, init_home, node_log, observe, peer_entry, process_state,
    proposals, rounds, scratch, signal, spawn_env, votes_cast, Budget, Cluster,
};

const CHAIN_ID: &str = "edet-weighted-test";
/// The validators' powers, member `i` holding `POWERS[i]`: descending, so the
/// validator order (power descending, then address ascending) is the member
/// order.
const POWERS: [u64; 7] = [30, 20, 15, 12, 10, 8, 5];
const TOTAL: u64 = 100;
/// More than two thirds of the power: 67 of 100, the least whole number above
/// 66.67.
const QUORUM: u64 = 67;
const METRICS: u16 = 29060;
/// The block interval of the probes that count heights, so a hundred of them
/// take seconds and not minutes.
const FAST: &str = "100";
/// The block interval of the probe that stops the chain near height 90, slow
/// enough that the stop lands within a height or two of where it was aimed.
const PACE: &str = "250";

/// The address validator `i` listens on.
fn ip(i: usize) -> String {
    format!("127.0.0.{}", 20 + i)
}

/// The validator holding `slot` of the validators laid end to end in power
/// order, each as wide as its power.
fn slot_owner(mut slot: u64) -> usize {
    for (member, &power) in POWERS.iter().enumerate() {
        if slot < power {
            return member;
        }
        slot -= power;
    }
    unreachable!("a slot below the total lies in some validator's width")
}

/// The proposer of (`height`, `round`) by the rule as `select_proposer` writes
/// it: round 0 is the validator holding slot `height % total`; round `r` is the
/// validator `r` places after it in the power order, wrapping.
fn expected_proposer(height: u64, round: i64) -> usize {
    (slot_owner(height % TOTAL) + round as usize) % POWERS.len()
}

/// The first round of a height whose proposer is not stopped: no height is
/// decided before it, because no stopped validator proposes.
fn live_round(height: u64, stopped: &[usize]) -> i64 {
    (0..POWERS.len() as i64)
        .find(|&r| !stopped.contains(&expected_proposer(height, r)))
        .expect("a validator is live")
}

/// The first round the rule this one replaced would have needed: a round moved
/// a slot, so the rounds of a height ran through the stopped validators' slots
/// one by one, as many as their power from where the height's slot fell.
fn slot_rule_round(height: u64, stopped: &[usize]) -> i64 {
    (0..TOTAL as i64)
        .find(|&r| !stopped.contains(&slot_owner((height + r as u64) % TOTAL)))
        .expect("a validator is live")
}

/// Found the chain, write seven homes, start the seven nodes under `RUST_LOG=info`
/// with `env` besides.
fn start(name: &str, base: u16, env: &[(&str, String)]) -> (PathBuf, Cluster) {
    let home = scratch(name);
    let founded = found(&home, CHAIN_ID, 0xC7, &POWERS);
    let entries: Vec<String> = (0..POWERS.len())
        .map(|i| peer_entry(&ip(i), base + i as u16, &founded.consensus_hex[i]))
        .collect();
    for i in 0..POWERS.len() {
        let peers: Vec<String> = entries
            .iter()
            .enumerate()
            .filter(|&(j, _)| j != i)
            .map(|(_, e)| e.clone())
            .collect();
        init_home(&home, &founded, i, &format!("/ip4/{}/tcp/{}", ip(i), base + i as u16), &peers, METRICS + i as u16);
    }
    let live: Vec<usize> = (0..POWERS.len()).collect();
    let env: Vec<(&str, String)> = std::iter::once(info_logs()).chain(env.iter().cloned()).collect();
    let cluster = spawn_env(&home, &live, |_| Vec::new(), &env);
    (home, cluster)
}

fn all() -> Vec<usize> {
    (0..POWERS.len()).collect()
}

/// A failure message that carries the heights and the tail of each log.
fn report(home: &Path, live: &[usize], what: &str, why: impl std::fmt::Display) -> String {
    let logs: Vec<String> = live
        .iter()
        .map(|&i| {
            let log = node_log(home, i);
            let lines: Vec<&str> = log.lines().collect();
            format!("--- node {i} ---\n{}", lines[lines.len().saturating_sub(12)..].join("\n"))
        })
        .collect();
    format!("{what}: {why}\nheights {:?}\n{}", heights(home, live), logs.join("\n"))
}

/// No node has halted: its process is running and its log carries no `HALT:`.
fn assert_none_halted(home: &Path, cluster: &mut Cluster, live: &[usize], when: &str) {
    for &i in live {
        assert!(cluster.running(i), "node {i} exited {when}:\n{}", node_log(home, i));
        assert!(!node_log(home, i).contains("HALT"), "node {i} halted {when}:\n{}", node_log(home, i));
    }
}

/// The stop reached the processes: each is in the kernel's stopped state `T`.
fn assert_stopped(cluster: &Cluster, slots: &[usize]) {
    let start = Instant::now();
    loop {
        let states: Vec<Option<char>> = slots.iter().map(|&s| process_state(cluster.pid(s))).collect();
        if states.iter().all(|s| *s == Some('T')) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "the stop never reached {slots:?} in 30 s: states {states:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// **Every height in `from..=to` was decided within the bound the rule sets**,
/// on the live nodes, each round started under the proposer the rule names.
///
/// The bound is the code's and not the box's: a height is decided in a round no
/// earlier than the first whose proposer is live (`live_round`), because no
/// stopped validator proposes, and no later than one round past it. The one
/// round is the allowance for a live proposer whose round a loaded box delays
/// past its timeout; two such rounds in a row on one height are not tolerated.
/// A height is started to no round deeper than the one after the latest it may
/// be decided in. The slot rule needed `slot_rule_round`, which on a height of
/// a stopped validator of any width is further than that, so a probe passes
/// only if it has such heights to look at (`at_least` of them), and on those
/// the bound separates the two rules. A node that caught a height by sync logs
/// none of it, so the heights are read across the nodes, and each is read on at
/// least one.
fn assert_costs_only_the_stopped(home: &Path, live: &[usize], stopped: &[usize], from: u64, to: u64, at_least: usize) {
    let mut decided: BTreeMap<u64, i64> = BTreeMap::new();
    let mut deepest: BTreeMap<u64, i64> = BTreeMap::new();
    for &i in live {
        let log = node_log(home, i);
        for d in decisions(&log).into_iter().filter(|d| (from..=to).contains(&d.height)) {
            if let Some(other) = decided.insert(d.height, d.round) {
                assert_eq!(other, d.round, "height {}: nodes decided it in two rounds", d.height);
            }
        }
        for r in rounds(&log).into_iter().filter(|r| (from..=to).contains(&r.height)) {
            assert_eq!(
                r.proposer as usize,
                expected_proposer(r.height, r.round),
                "node {i}: height {} round {} is under proposer {}, and the rule says {}",
                r.height,
                r.round,
                r.proposer,
                expected_proposer(r.height, r.round)
            );
            let at = deepest.entry(r.height).or_insert(0);
            *at = (*at).max(r.round);
        }
    }
    let mut apart = 0usize;
    for height in from..=to {
        let first = live_round(height, stopped);
        let (round, started) = (decided.get(&height).copied(), deepest.get(&height).copied());
        assert!(
            round.is_some_and(|d| (first..=first + 1).contains(&d)),
            "height {height} (round 0 is validator {}) was decided in round {round:?}; the first live round is \
             {first}, and a round more is the most a busy box adds",
            expected_proposer(height, 0)
        );
        assert!(
            started.is_some_and(|d| (first..=first + 2).contains(&d)),
            "height {height} started rounds to {started:?}; the first live round is {first}"
        );
        apart += usize::from(slot_rule_round(height, stopped) > first + 1);
    }
    assert!(
        apart >= at_least,
        "{apart} of the heights {from} to {to} would have needed more rounds than the bound under the slot rule: \
         the window cannot tell the two rules apart"
    );
}

/// **Seven validators of unequal power commit and every node agrees.**
///
/// At least twenty heights are seen by all seven, and no height is committed to
/// two different state hashes. A commit takes 67 of the 100, so no four
/// validators can carry it alone: the largest four hold 77, the smallest four
/// 35.
///
/// Mutation that bites: give one validator a consensus key the genesis does not
/// name, or break the weighted quorum (`ThresholdParams` counting validators and
/// not power): the cluster never reaches the heights, `never started` or
/// `stalled`.
#[test]
fn seven_unequal_validators_commit_and_agree() {
    let (home, mut cluster) = start("malachite-weighted-agree", 29010, &[("EDET_EMPTY_BLOCK_MS", FAST.into())]);
    let live = all();
    let seen = observe(&home, &live, 20, Budget::within(300)).unwrap_or_else(|why| {
        panic!("{}", report(&home, &live, "seven unequal validators never agreed on 20 heights", why))
    });
    if let Some(split) = seen.disagreement() {
        panic!("the validators disagree: {split}");
    }
    let common = seen.common_heights();
    assert!(common.len() >= 20, "twenty heights compared, not {}", common.len());
    assert!(seen.tops().iter().all(|&top| top >= 20), "every node reached height 20: {:?}", seen.tops());
    assert_none_halted(&home, &mut cluster, &live, "while the chain committed");
    drop(cluster);
    let _ = std::fs::remove_dir_all(&home);
}

/// **The proposer turns by power**, and the rule is the one written.
///
/// Past a hundred heights, so the validator of power 5, whose slots are
/// 95 to 99, has had its turn. Two readings of the chain are held against the
/// rule computed here from `select_proposer` as written:
///
///   - every `Starting new round height=H round=R proposer=P` line of every node
///     (the engine's own selection, asked of the code on seven nodes);
///   - for every decided height, the node that built the value decided: the
///     proposer logs `Proposing value id=…` and nobody else does, so that
///     line names who actually proposed, not who the selector said should.
///
/// A block names no proposer and a commit certificate none (`Block` is height,
/// time, app hash and transactions; the certificate is height, round, value id
/// and signatures), so the logs are the reading there is.
///
/// Mutation that bites: select by `(height + round) % count` (one turn each,
/// whatever the power): the validator of power 30 stops proposing 30 heights in
/// a hundred and the rule check names the first height that differs.
#[test]
fn the_proposer_turns_by_power() {
    const WINDOW: u64 = 105;
    let (home, mut cluster) = start("malachite-weighted-proposer", 29017, &[("EDET_EMPTY_BLOCK_MS", FAST.into())]);
    let live = all();
    await_height(&home, &live, WINDOW, Budget::within(600))
        .unwrap_or_else(|why| panic!("{}", report(&home, &live, "the chain never reached the window", why)));
    assert_none_halted(&home, &mut cluster, &live, "while the chain committed");

    let logs: Vec<String> = live.iter().map(|&i| node_log(&home, i)).collect();

    // The rule, in the shape the code gives it: over a hundred heights at round
    // 0 each validator owns as many as its power, in one run.
    let at_zero: Vec<usize> = (0..TOTAL).map(|h| expected_proposer(h, 0)).collect();
    for (member, &power) in POWERS.iter().enumerate() {
        assert_eq!(at_zero.iter().filter(|&&m| m == member).count() as u64, power, "validator {member}'s slots");
    }

    // 1. Every round any node started, whoever proposed it.
    let mut started = 0usize;
    for (node, log) in logs.iter().enumerate() {
        for r in rounds(log) {
            started += 1;
            assert_eq!(
                r.proposer as usize,
                expected_proposer(r.height, r.round),
                "node {node} started height {} round {} under proposer {}, and the rule says {}",
                r.height,
                r.round,
                r.proposer,
                expected_proposer(r.height, r.round)
            );
        }
    }
    assert!(started >= 7 * WINDOW as usize, "every node's rounds were compared, {started} of them");

    // 2. Every decision any node logged, the node that built the value: one
    //    node, the one the rule names for the round the decision was taken in.
    //    The nodes agree on the value of every height.
    let mut decided: BTreeMap<u64, common::Decision> = BTreeMap::new();
    let mut compared = 0usize;
    for (node, log) in logs.iter().enumerate() {
        for d in decisions(log) {
            let builders: Vec<usize> = logs
                .iter()
                .enumerate()
                .filter(|(_, other)| {
                    proposals(other)
                        .iter()
                        .any(|p| p.height == d.height && p.round == d.round && p.value == d.value)
                })
                .map(|(builder, _)| builder)
                .collect();
            assert_eq!(
                builders.len(),
                1,
                "node {node} decided height {} round {} on {}, which {builders:?} built",
                d.height,
                d.round,
                d.value
            );
            assert_eq!(
                builders[0],
                expected_proposer(d.height, d.round),
                "height {} was decided in round {} on a value node {} built, and the rule says {}",
                d.height,
                d.round,
                builders[0],
                expected_proposer(d.height, d.round)
            );
            compared += 1;
            match decided.get(&d.height) {
                Some(other) => assert_eq!(other.value, d.value, "height {}: nodes decided two values", d.height),
                None => {
                    decided.insert(d.height, d);
                }
            }
        }
    }
    assert!(compared >= 7 * WINDOW as usize, "every node's decisions were compared, {compared} of them");

    // 3. Who proposed what the chain decided, over the first hundred heights,
    //    beside what the rule gives at round 0.
    let mut by_proposer = [0u64; 7];
    let mut off_round_zero = 0usize;
    for height in 1..=WINDOW {
        let d = decided
            .get(&height)
            .unwrap_or_else(|| panic!("no node logged a decision at height {height}"));
        by_proposer[expected_proposer(height, d.round)] += 1;
        off_round_zero += usize::from(d.round != 0);
    }
    let proposed: Vec<String> = by_proposer.iter().zip(POWERS).map(|(n, p)| format!("{p}: {n}")).collect();
    let mut slot = 0;
    let slots: Vec<String> = POWERS
        .iter()
        .map(|&p| {
            slot += p;
            format!("{p}: {}..{}", slot - p, slot)
        })
        .collect();
    eprintln!(
        "heights 1..={WINDOW} proposed by validator (power: heights): [{}], {off_round_zero} of them decided after \
         round 0; the rule's slots (power: slots of a hundred): [{}]",
        proposed.join(", "),
        slots.join(", ")
    );
    for (member, &n) in by_proposer.iter().enumerate() {
        assert!(n >= 1, "validator {member} (power {}) proposed no decided value in {WINDOW} heights", POWERS[member]);
    }
    drop(cluster);
    let _ = std::fs::remove_dir_all(&home);
}

/// **A third of the count stopped, not of the power, does not stop the chain.**
///
/// The validators of power 10, 8 and 5, 3 of 7 and 23% of the power, are
/// stopped (`SIGSTOP`, the process alive and silent). The four that remain hold
/// 77 of the 100, and every one is needed: any three of them hold at most 65,
/// under the 67 a commit takes. So every height committed after the stop
/// carries all four signatures, and the chain committing is the four voting.
///
/// The stop is aimed at height 88, so that the heights the probe waits for
/// (to 99) are ones whose round 0 belongs to a stopped validator: the 8 owns
/// slots 87 to 94 and the 5 slots 95 to 99. Such a height meets one failed
/// round for each stopped validator in a row from its proposer, two for the
/// 8's and one for the 5's, and is decided in the round after. The probe bounds
/// the round of every height it waits for, eight or more of them: no earlier
/// than that round (nobody stopped proposes) and no later than one past it (a
/// busy box may delay a live proposer's round past its timeout once), where the
/// slot rule needed as many rounds as slots left to the stopped validator.
///
/// Mutation that bites: count validators and not power in the quorum (more than
/// two thirds of 7 is 5): the four live validators never reach it, and the wait
/// ends `stalled`. Name the next slot and not the next validator in a later
/// round: a height of the 8's meets eight failed rounds, and the wait ends
/// `stalled`.
#[test]
fn a_third_of_the_count_stopped_but_not_of_the_power_does_not_stop_the_chain() {
    const STOPPED: [usize; 3] = [4, 5, 6];
    const STOP_AT: u64 = 88;
    const UNTIL: u64 = 99;
    let (home, mut cluster) = start("malachite-weighted-count", 29024, &[("EDET_EMPTY_BLOCK_MS", PACE.into())]);
    let live: Vec<usize> = (0..4).collect();
    let stopped_power: u64 = STOPPED.iter().map(|&i| POWERS[i]).sum();
    let live_power = TOTAL - stopped_power;
    assert!(
        stopped_power * 3 < TOTAL && live_power >= QUORUM,
        "the premise: {stopped_power}% stopped, {live_power} live of the {QUORUM} a commit takes"
    );
    for &v in &live {
        assert!(
            live_power - POWERS[v] < QUORUM,
            "every live validator is needed: without {v} the rest hold {}",
            live_power - POWERS[v]
        );
    }

    await_height(&home, &all(), STOP_AT, Budget::within(600))
        .unwrap_or_else(|why| panic!("{}", report(&home, &all(), "the cluster never reached the stop's height", why)));
    for &s in &STOPPED {
        signal(&cluster, s, "-STOP");
    }
    assert_stopped(&cluster, &STOPPED);
    let frozen = heights(&home, &STOPPED);
    // The height in flight at the stop may have been proposed by a validator
    // that was still running; the probe reads the ones after it.
    let from = heights(&home, &live).into_iter().max().unwrap_or(0) + 2;
    let costly = (from..=UNTIL).filter(|&h| STOPPED.contains(&expected_proposer(h, 0))).count();
    assert!(
        costly >= 8,
        "{costly} heights from {from} to {UNTIL} start with a stopped validator: the stop landed late"
    );

    await_height(&home, &live, UNTIL, Budget::within(600)).unwrap_or_else(|why| {
        panic!("{}", report(&home, &live, "the four validators holding 77 of the power stopped committing", why))
    });
    assert_costs_only_the_stopped(&home, &live, &STOPPED, from, UNTIL, 4);
    assert_eq!(heights(&home, &STOPPED), frozen, "the stopped validators committed nothing while stopped");
    assert!(STOPPED.iter().all(|&s| process_state(cluster.pid(s)) == Some('T')), "and were stopped throughout");
    let seen = observe(&home, &live, 5, Budget::within(60))
        .unwrap_or_else(|why| panic!("{}", report(&home, &live, "the live validators shared no heights", why)));
    if let Some(split) = seen.disagreement() {
        panic!("the live validators disagree: {split}");
    }
    assert_none_halted(&home, &mut cluster, &live, "with three validators stopped");
    drop(cluster);
    let _ = std::fs::remove_dir_all(&home);
}

/// **A stopped validator costs one round a height, whatever its power.**
///
/// The validator of power 30, the largest, is stopped. It holds 30% of the
/// power, under the third a chain tolerates, and the six that remain hold 70 of
/// the 100, every one needed for the 67 a commit takes. It owns round 0 of the
/// heights whose slot is under 30; every one the probe waits for is decided in
/// round 1, by validator 1, after one failed round, or in round 2 where a busy
/// box delayed a live proposer's round past its timeout; the heights whose
/// round 0 belongs to a live validator in round 0 or 1 likewise. The probe
/// bounds the round of every height from the stop to height 34, eight or more
/// of which are the stopped validator's, and finds the nodes agree on all of
/// them. The slot rule needed as many rounds as slots the 30 had left.
///
/// Mutation that bites: let a later round take the next slot and not the next
/// validator (`select_proposer`'s old rule). The 30 owns thirty slots in a row,
/// a height of its meets as many failed rounds as there are slots left to it,
/// and the wait ends `stalled`.
#[test]
fn a_stopped_validator_costs_one_round_a_height_whatever_its_power() {
    const STOPPED: [usize; 1] = [0];
    const STOP_AT: u64 = 16;
    const UNTIL: u64 = 34;
    let (home, mut cluster) = start("malachite-weighted-one-round", 29038, &[]);
    let live: Vec<usize> = (1..POWERS.len()).collect();
    let live_power = TOTAL - POWERS[0];
    assert!(
        POWERS[0] * 3 < TOTAL && live_power >= QUORUM,
        "the premise: {}% stopped, {live_power} live of the {QUORUM} a commit takes",
        POWERS[0]
    );
    for &v in &live {
        assert!(live_power - POWERS[v] < QUORUM, "every live validator is needed: without {v} the rest hold less");
    }

    await_height(&home, &all(), STOP_AT, Budget::within(600))
        .unwrap_or_else(|why| panic!("{}", report(&home, &all(), "the cluster never reached the stop's height", why)));
    signal(&cluster, STOPPED[0], "-STOP");
    assert_stopped(&cluster, &STOPPED);
    let from = heights(&home, &live).into_iter().max().unwrap_or(0) + 2;
    let costly = (from..=UNTIL).filter(|&h| expected_proposer(h, 0) == STOPPED[0]).count();
    assert!(costly >= 8, "{costly} heights from {from} to {UNTIL} start with the stopped validator: it stopped late");
    assert!(
        (from..=UNTIL).any(|h| expected_proposer(h, 0) != STOPPED[0]),
        "and some start with a live validator, decided in round 0"
    );

    await_height(&home, &live, UNTIL, Budget::within(600)).unwrap_or_else(|why| {
        panic!("{}", report(&home, &live, "the six validators holding 70 of the power stopped committing", why))
    });
    assert_costs_only_the_stopped(&home, &live, &STOPPED, from, UNTIL, 4);
    assert_eq!(process_state(cluster.pid(STOPPED[0])), Some('T'), "the validator was stopped throughout");
    let seen = observe(&home, &live, 5, Budget::within(60))
        .unwrap_or_else(|why| panic!("{}", report(&home, &live, "the live validators shared no heights", why)));
    if let Some(split) = seen.disagreement() {
        panic!("the live validators disagree: {split}");
    }
    assert_none_halted(&home, &mut cluster, &live, "with the largest validator stopped");
    drop(cluster);
    let _ = std::fs::remove_dir_all(&home);
}

/// **More than a third of the power stopped halts the chain until it
/// returns.**
///
/// The validators of power 30 and 5, 2 of 7 and 35% of the power, are stopped.
/// The five that remain hold 65 of the 100, under the 67 a commit takes, so no
/// height is committed however long they run.
///
/// **How the window avoids racing an in-flight commit.** The stopped
/// validators' last messages may still complete a commit after the stop, so the
/// window does not open at the stop. It opens when all five live nodes are at
/// one height, in one round of the next, and each has cast a nil prevote in it,
/// which a node does on its own propose timeout when the round's proposer
/// (the rule says validator 0, stopped, for the heights this probe stops at,
/// and the probe asks it) has proposed nothing. A value needs the prevotes of 67 to be locked and the
/// precommits of 67 to be decided; the five that voted nil are 65 and the two
/// that are stopped are 35, so once the five have voted nil no commit of that
/// height exists to come in late, whatever was in flight. Nor can a new round
/// begin: a round ends on prevotes or precommits of more than two thirds of the
/// power, of any kind, and there are 65. The window then asserts, for twenty
/// seconds, that no height moves, that no live node has started another round
/// or cast a precommit, and that every node is still running (a halt for want
/// of quorum, not a crash).
///
/// Then the two return (`SIGCONT`), and all seven commit and agree.
///
/// Mutation that bites: count validators and not power in the quorum (five of
/// seven is more than two thirds of the count): the five live validators carry
/// round 0 to round 1, whose proposer is live, and commit while 35% of the power
/// is stopped, and the window sees a height move.
#[test]
fn more_than_a_third_of_the_power_stopped_halts_until_it_returns() {
    const STOPPED: [usize; 2] = [0, 6];
    const WINDOW: Duration = Duration::from_secs(20);
    let (home, mut cluster) = start("malachite-weighted-power", 29031, &[]);
    let live: Vec<usize> = (1..=5).collect();
    let stopped_power: u64 = STOPPED.iter().map(|&i| POWERS[i]).sum();
    assert!(
        stopped_power * 3 > TOTAL && TOTAL - stopped_power < QUORUM,
        "the premise: {stopped_power}% stopped, {} live of the {QUORUM} a commit takes",
        TOTAL - stopped_power
    );

    await_height(&home, &all(), 3, Budget::within(180))
        .unwrap_or_else(|why| panic!("{}", report(&home, &all(), "the cluster never reached height 3", why)));
    for &s in &STOPPED {
        signal(&cluster, s, "-STOP");
    }
    assert_stopped(&cluster, &STOPPED);

    // The settle: all five at one height, in one round of the next, and each
    // having voted nil in it.
    let (settled_at, round) = {
        let start = Instant::now();
        loop {
            let hs = heights(&home, &live);
            let top = hs[0];
            let at: Vec<Option<i64>> = live
                .iter()
                .map(|&i| {
                    rounds(&node_log(&home, i))
                        .iter()
                        .filter(|r| r.height == top + 1)
                        .map(|r| r.round)
                        .max()
                })
                .collect();
            if let Some(round) = at[0].filter(|r| hs.iter().all(|&h| h == top) && at.iter().all(|a| *a == Some(*r))) {
                let voted_nil = live.iter().all(|&i| {
                    votes_cast(&node_log(&home, i))
                        .iter()
                        .any(|c| c.height == top + 1 && c.round == round && c.kind == "Prevote" && c.value == "Nil")
                });
                if voted_nil {
                    assert!(
                        STOPPED.contains(&expected_proposer(top + 1, round)),
                        "height {} round {round} has a live proposer, so the settle's nil votes are not the rule's \
                         doing: the probe stopped too late",
                        top + 1
                    );
                    break (top, round);
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(120),
                "{}",
                report(
                    &home,
                    &live,
                    "the five live validators never settled with 35% of the power stopped",
                    format!("{hs:?}, rounds {at:?}")
                )
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let precommits_at = |i: usize| {
        votes_cast(&node_log(&home, i))
            .iter()
            .filter(|c| c.height == settled_at + 1 && c.kind == "Precommit")
            .count()
    };
    let precommitted: Vec<usize> = live.iter().map(|&i| precommits_at(i)).collect();

    // The window.
    let opened = Instant::now();
    while opened.elapsed() < WINDOW {
        let hs = heights(&home, &live);
        assert!(
            hs.iter().all(|&h| h == settled_at),
            "{}",
            report(
                &home,
                &live,
                "a height was committed with 35% of the power stopped",
                format!("{hs:?} after settling at {settled_at}")
            )
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_none_halted(&home, &mut cluster, &live, "while the chain waited for the power");
    for (slot, &i) in live.iter().enumerate() {
        let latest = rounds(&node_log(&home, i))
            .iter()
            .filter(|r| r.height == settled_at + 1)
            .map(|r| r.round)
            .max();
        assert_eq!(latest, Some(round), "node {i} began another round of height {}", settled_at + 1);
        assert_eq!(precommits_at(i), precommitted[slot], "node {i} precommitted with no polka to precommit");
    }

    // The return.
    for &s in &STOPPED {
        signal(&cluster, s, "-CONT");
    }
    let target = settled_at + 5;
    await_height(&home, &all(), target, Budget::within(300)).unwrap_or_else(|why| {
        panic!("{}", report(&home, &all(), "the chain never resumed with the stopped validators back", why))
    });
    let seen = observe(&home, &all(), 3, Budget::within(120))
        .unwrap_or_else(|why| panic!("{}", report(&home, &all(), "the seven shared no heights after the return", why)));
    if let Some(split) = seen.disagreement() {
        panic!("the validators disagree after the return: {split}");
    }
    assert_none_halted(&home, &mut cluster, &all(), "after the return");
    drop(cluster);
    let _ = std::fs::remove_dir_all(&home);
}
