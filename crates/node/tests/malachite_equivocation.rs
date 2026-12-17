//! **A validator that equivocates cannot split the honest ones, and a proposer
//! that streams two values for a round leaves one decision.**
//!
//! Four validators of equal power, so a commit takes three and the three honest
//! ones are enough alone: the claim is not that the chain survives a fault it
//! was never asked to survive, but that what the faulty validator SIGNS never
//! reaches the honest nodes as two answers, and that nothing it does halts one.
//!
//! Two probes, each a production behaviour with no code change to the vote path:
//!
//!   - **One key run on two machines** is the equivocation operators actually
//!     produce. Validator 3's home is copied to a second home and both copies
//!     run, `3a` reaching the honest nodes 0 and 1 and `3b` the honest node 2,
//!     the honest nodes fully connected to each other, so each copy's messages
//!     reach every honest node by gossip. `3b`'s clock runs ahead
//!     (`EDET_CLOCK_SKEW_SECS`), so at every height where validator 3 proposes
//!     the two copies build different blocks and sign different proposals and
//!     votes for the same (height, round).
//!   - **A proposer that streams two values for a round**
//!     (`EDET_CONFLICTING_PROPOSALS`, a harness override a release build on a
//!     real chain refuses): beside the value it proposes, node 3 streams a second
//!     one, valid on every count, in a stream of its own.
//!
//! **What upstream records.** Malachite's vote keeper keeps the first vote of a
//! validator for a (height, round, type) and, on a second with another value,
//! warns `Received equivocating vote` and keeps the pair as evidence; the
//! proposal keeper does the same for two proposals of one proposer
//! (`Received equivocating proposal`); and at the height's finalization the
//! engine warns `Equivocation evidence observed at finalization` naming the
//! validators and counts, hands the evidence to the application in
//! `AppMsg::Finalized` (this application reads none of it) and counts it in
//! `equivocation_votes` and `equivocation_proposals` on its metrics. Evidence
//! is a race: an honest node decides a height on the first three votes it
//! hears, and the second of the copies' votes lands after it in all but a few
//! heights in a hundred, so these probes assert what the copies SIGNED and print
//! what the honest nodes recorded.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_equivocation
//!
//! Consensus ports 29000-29004 and 29005-29008, the clients 7700 and 7701, the
//! metrics ports (29050-29058) configured and never bound. The first probe
//! gives each node a loopback address of its own, 127.0.0.20 to 127.0.0.24.
#![cfg(feature = "malachite")]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

mod common;
use common::{
    await_health, await_height, decisions, heights, info_logs, node_log, observe, proposals, run_cli_env, scratch,
    spawn_env, votes_cast, votes_received, Budget, Cluster, Seen,
};

/// The honest validators.
const HONEST: [usize; 3] = [0, 1, 2];
/// The equivocating validator: its home runs as node 3 (`3a`) and, copied, as
/// node 4 (`3b`).
const EQUIVOCATOR: u64 = 3;

/// Merge `more` into `seen`: the heights each node was observed at, kept.
fn absorb(seen: &mut Seen, more: Seen) {
    for (node, map) in more.0.into_iter().enumerate() {
        seen.0[node].extend(map);
    }
}

/// A node's log, abbreviated to its last lines, for a failure message.
fn tail(home: &Path, i: usize) -> String {
    let log = node_log(home, i);
    let lines: Vec<&str> = log.lines().collect();
    format!("--- node {i} ---\n{}", lines[lines.len().saturating_sub(15)..].join("\n"))
}

/// No honest node has halted or exited, and each still serves reads: a halted
/// replica answers every read 503 (`/health` is the listener's own and says
/// nothing of the replica).
async fn assert_honest_alive(home: &Path, cluster: &mut Cluster, client_port: u16, what: &str) {
    for &i in &HONEST {
        assert!(cluster.running(i), "honest node {i} exited {what}\n{}", tail(home, i));
        let log = node_log(home, i);
        assert!(!log.contains("HALT"), "honest node {i} halted {what}\n{}", tail(home, i));
    }
    let reply = reqwest::get(format!("http://127.0.0.1:{client_port}/network"))
        .await
        .unwrap_or_else(|e| panic!("node 0 answers no read {what}: {e}"));
    assert!(reply.status().is_success(), "node 0 answers reads with {} {what}", reply.status());
}

// ------------------------------------------------------------ one key twice --

const TWICE_BASE: u16 = 29000;
const TWICE_METRICS: u16 = 29050;
const TWICE_CLIENT: u16 = 7700;
/// How far `3b`'s clock runs ahead of the honest nodes', so that its blocks
/// carry another time than `3a`'s and are another block.
const SKEW_SECS: &str = "10";

/// The address of node `i` of the first probe: its own loopback address, because
/// the transport admits five connections from one.
fn twice_at(i: usize) -> (String, u16) {
    (format!("127.0.0.{}", 20 + i), TWICE_BASE + i as u16)
}

/// The peer id the dev testnet's validator `j` dials with; `3b` shares `3a`'s.
fn dev_peer_id(j: usize) -> multiaddr::PeerId {
    edet_node::engine_node::peer_id_of_secret(&edet_node::block::dev_consensus_secret(j.min(3) as u8))
}

/// Copy a directory tree.
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create the copy");
    for entry in std::fs::read_dir(from).expect("read the home") {
        let entry = entry.expect("a directory entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("a file type").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy a file");
        }
    }
}

/// Point node `i`'s listen address and its `persistent_peers` where the probe
/// wires them, by rewriting the two entries of its `config.toml`.
fn rewire(home: &Path, i: usize, peers: &[usize]) {
    let path = home.join(i.to_string()).join("config").join("config.toml");
    let raw = std::fs::read_to_string(&path).expect("the node's config.toml");
    let (ip, port) = twice_at(i);
    let listen_at = raw.find("listen_addr = \"").expect("a listen address") + "listen_addr = \"".len();
    let listen_end = listen_at + raw[listen_at..].find('"').expect("the address closes");
    let raw = format!("{}/ip4/{ip}/tcp/{port}{}", &raw[..listen_at], &raw[listen_end..]);
    let start = raw.find("persistent_peers = [").expect("a persistent_peers list");
    let end = start + raw[start..].find(']').expect("the list closes") + 1;
    let entries: Vec<String> = peers
        .iter()
        .map(|&j| {
            let (ip, port) = twice_at(j);
            format!("\"/ip4/{ip}/tcp/{port}/p2p/{}\"", dev_peer_id(j))
        })
        .collect();
    std::fs::write(&path, format!("{}persistent_peers = [{}]{}", &raw[..start], entries.join(", "), &raw[end..]))
        .expect("rewrite config.toml");
}

/// The (height, round, type) at which the two copies cast different votes: the
/// equivocations, read off what each logged as cast (`Voting …`, printed as the
/// vote is built, before it is signed and published).
fn signed_two_votes(home: &Path) -> BTreeSet<(u64, i64, String)> {
    let cast = |i: usize| -> BTreeMap<(u64, i64, String), BTreeSet<String>> {
        let mut by_key: BTreeMap<_, BTreeSet<String>> = BTreeMap::new();
        for c in votes_cast(&node_log(home, i)) {
            by_key.entry((c.height, c.round, c.kind)).or_default().insert(c.value);
        }
        by_key
    };
    let (a, b) = (cast(3), cast(4));
    a.iter()
        .filter(|(key, values)| b.get(*key).is_some_and(|other| other != *values))
        .map(|(key, _)| key.clone())
        .collect()
}

/// **One validator's key run on two machines cannot split the honest nodes.**
///
/// Validator 3 is run twice, `3a` beside the honest nodes 0 and 1 and `3b`
/// beside node 2, `3b` with its clock ahead. At every height validator 3
/// proposes, the two copies build different blocks and cast different
/// prevotes, and some precommits, for the same (height, round): that is
/// ASSERTED, from what the two copies logged as cast, at four or more heights.
/// The honest nodes print what they recorded of it, and then:
///
///   - at every height they share, the three honest nodes committed one state
///     (`Seen::disagreement` is none), over every height of the run;
///   - the chain kept committing through the equivocation (twenty common heights
///     and four equivocating ones, under the stall rule);
///   - no honest node halted, and each still answers reads.
///
/// Mutation that bites: start `3b` without `EDET_CLOCK_SKEW_SECS`. The two
/// copies build the same block and cast the same votes, no height has two, and
/// the probe fails on the equivocation it asserts.
#[tokio::test]
async fn a_validator_run_twice_cannot_split_the_honest_nodes() {
    const WANTED: usize = 4;
    const COMMON: usize = 20;
    /// Validator 3 proposes one height in four, so this many heights hold
    /// fifteen of its turns, far more than the four the probe needs.
    const CAP: u64 = 60;
    let home = scratch("malachite-equivocation-twice");
    run_cli_env(
        &["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", "4"],
        &[("EDET_CONSENSUS_BASE_PORT", TWICE_BASE.to_string()), ("EDET_METRICS_BASE_PORT", TWICE_METRICS.to_string())],
    );
    // Validator 3's home, copied: the same consensus key, the same peer id, the
    // same member, another listen address.
    copy_dir(&home.join("3"), &home.join("4"));
    // 3a reaches {0, 1}, 3b reaches {2}; the honest nodes reach each other and
    // one copy each.
    for (node, peers) in [(0, vec![1, 2, 3]), (1, vec![0, 2, 3]), (2, vec![0, 1, 4]), (3, vec![0, 1]), (4, vec![2])] {
        rewire(&home, node, &peers);
    }

    let mut honest = spawn_env(
        &home,
        &[0, 1, 2, 3],
        |i| if i == 0 { vec!["--client-port".into(), TWICE_CLIENT.to_string()] } else { Vec::new() },
        &[info_logs()],
    );
    let twin = spawn_env(&home, &[4], |_| Vec::new(), &[info_logs(), ("EDET_CLOCK_SKEW_SECS", SKEW_SECS.to_string())]);
    let client = common::client();
    await_health(&client, &[TWICE_CLIENT], Duration::from_secs(90)).await;

    // Observe the three honest nodes for the whole run, until the copies have
    // signed two votes at enough heights and enough heights are in common.
    let mut seen = Seen(vec![Default::default(); HONEST.len()]);
    let equivocations = loop {
        let part = observe(&home, &HONEST, 8, Budget::within(300)).unwrap_or_else(|why| {
            panic!(
                "the honest nodes stopped committing under equivocation: {why}\n{}\n{}",
                tail(&home, 0),
                tail(&home, 3)
            )
        });
        absorb(&mut seen, part);
        if let Some(split) = seen.disagreement() {
            panic!("the honest nodes split under equivocation: {split}");
        }
        let signed = signed_two_votes(&home);
        let heights_signed: BTreeSet<u64> = signed.iter().map(|(h, _, _)| *h).collect();
        if heights_signed.len() >= WANTED && seen.common_heights().len() >= COMMON {
            break signed;
        }
        assert!(
            seen.tops().iter().min().copied().unwrap_or(0) < CAP,
            "the two copies signed different votes at {} heights in {CAP}: {heights_signed:?}\n{}\n{}",
            heights_signed.len(),
            tail(&home, 3),
            tail(&home, 4)
        );
    };

    // ASSERT the equivocation: the same validator, the same (height, round,
    // type), two different votes, and a prevote among them at a height where
    // validator 3 proposes.
    let heights_signed: BTreeSet<u64> = equivocations.iter().map(|(h, _, _)| *h).collect();
    assert!(heights_signed.len() >= WANTED, "{heights_signed:?}");
    assert!(
        equivocations
            .iter()
            .any(|(h, r, kind)| kind == "Prevote" && (h + *r as u64) % 4 == EQUIVOCATOR),
        "no prevote differs at a height validator 3 proposes: {equivocations:?}"
    );
    let (a, b) = (votes_cast(&node_log(&home, 3)), votes_cast(&node_log(&home, 4)));
    let sample = equivocations.iter().next().expect("one equivocation").clone();
    let value_of = |votes: &[common::Cast]| {
        votes
            .iter()
            .find(|c| (c.height, c.round, c.kind.clone()) == sample)
            .map(|c| c.value.clone())
            .expect("the copy cast it")
    };
    assert_ne!(value_of(&a), value_of(&b), "{sample:?}: 3a and 3b signed two different votes");

    // What the honest nodes recorded of it: printed, not asserted.
    let recorded: Vec<usize> = HONEST
        .iter()
        .map(|&i| {
            node_log(&home, i)
                .lines()
                .filter(|l| l.contains("Equivocation evidence observed at finalization"))
                .count()
        })
        .collect();
    let heard_both: usize = HONEST
        .iter()
        .map(|&i| {
            let mut by_key: BTreeMap<(u64, i64, String), BTreeSet<String>> = BTreeMap::new();
            for (c, from) in votes_received(&node_log(&home, i)) {
                if from == EQUIVOCATOR {
                    by_key.entry((c.height, c.round, c.kind)).or_default().insert(c.value);
                }
            }
            by_key.values().filter(|values| values.len() > 1).count()
        })
        .sum();
    eprintln!(
        "equivocation: the copies signed two votes at {} (height, round, type) keys over {} heights; the honest \
         nodes recorded evidence at finalization {recorded:?} times and heard both of validator 3's votes \
         {heard_both} times; honest tops {:?}, copies at {:?}",
        equivocations.len(),
        heights_signed.len(),
        seen.tops(),
        heights(&home, &[3, 4])
    );

    // The chain went on.
    let before = heights(&home, &HONEST).into_iter().max().unwrap_or(0);
    await_height(&home, &HONEST, before + 8, Budget::within(120))
        .unwrap_or_else(|why| panic!("the chain stopped after the equivocation: {why}\n{}", tail(&home, 0)));
    assert_honest_alive(&home, &mut honest, TWICE_CLIENT, "under a validator run twice").await;
    let seen_end = observe(&home, &HONEST, 3, Budget::within(60)).expect("three more common heights");
    if let Some(split) = seen_end.disagreement() {
        panic!("the honest nodes split: {split}");
    }
    drop(twin);
    drop(honest);
    let _ = std::fs::remove_dir_all(&home);
}

// -------------------------------------------------- two values for a round --

const CONFLICT_BASE: u16 = 29005;
const CONFLICT_METRICS: u16 = 29055;
const CONFLICT_CLIENT: u16 = 7701;
/// The validator that streams two values.
const PROPOSER: usize = 3;

/// One `proposer P streamed two values for height H round R: X and Y` line, as
/// the application prints it when a second complete value from one proposer for
/// one round reaches it (`reassemble_proposal_part`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct TwoValues {
    proposer: u64,
    height: u64,
    round: i64,
    held: String,
    second: String,
}

fn two_values(log: &str) -> Vec<TwoValues> {
    log.lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("proposer ")?;
            let (proposer, rest) = rest.split_once(" streamed two values for height ")?;
            let (height, rest) = rest.split_once(" round ")?;
            let (round, rest) = rest.split_once(": ")?;
            let (held, second) = rest.split_once(" and ")?;
            Some(TwoValues {
                proposer: proposer.parse().ok()?,
                height: height.parse().ok()?,
                round: round.parse().ok()?,
                held: held.trim().to_string(),
                second: second.trim().to_string(),
            })
        })
        .collect()
}

/// What the harness proposer printed as it streamed a second value: `(height,
/// round, second, beside)`.
fn streamed_second(log: &str) -> Vec<(u64, i64, String, String)> {
    log.lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("EDET_CONFLICTING_PROPOSALS: streaming a second value for height ")?;
            let (height, rest) = rest.split_once(" round ")?;
            let (round, rest) = rest.split_once(": ")?;
            let (second, held) = rest.split_once(" beside ")?;
            Some((height.parse().ok()?, round.parse().ok()?, second.trim().to_string(), held.trim().to_string()))
        })
        .collect()
}

/// **A proposer that streams two values for a round leaves one decision.**
///
/// Node 3 streams, beside each value it proposes, a second one for the same
/// height and round: the same transactions dated a second later, in a stream of
/// its own. It is a valid block on every count, so the honest nodes' screen has
/// nothing to refuse it for and the probe tests the conflict and not the screen.
///
/// **What the application does with the second** (`reassemble_proposal_part`):
/// the reassembly is keyed by (the part's publisher, the stream id), so the two
/// streams assemble apart, each to a whole value that screens `Valid`; each
/// is held in `pending` under its own value id and handed to consensus as a
/// `ProposedValue` with the same height, round and proposer. Consensus pairs a
/// value with the SIGNED `Proposal` that names its id, and the application can
/// publish proposal parts and nothing else, so only the first value has one:
/// core keeps the second as a value with no proposal, which no vote names and
/// no height decides. The application prints the pair when the second arrives.
///
/// The probe ASSERTS that, at three or more heights where node 3 proposed, an
/// honest node logged two value ids for one (height, round) from node 3, one of
/// them the id node 3 logged proposing and the other the id it logged streaming
/// second. Then:
///
///   - every height is decided once on every honest node, on one value, the same
///     value on all three;
///   - the second value is decided nowhere;
///   - the chain keeps committing (twenty common heights under the stall rule),
///     and no honest node halts.
///
/// Mutation that bites: stream no second value (drop the
/// `if conflicting_proposals` block of the `GetValue` handler). No honest node
/// logs two values and the probe fails on the assertion that they did.
#[tokio::test]
async fn conflicting_proposals_from_one_proposer_leave_one_decision() {
    const WANTED: usize = 3;
    const COMMON: usize = 20;
    const CAP: u64 = 60;
    let home = scratch("malachite-equivocation-proposals");
    run_cli_env(
        &["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", "4"],
        &[
            ("EDET_CONSENSUS_BASE_PORT", CONFLICT_BASE.to_string()),
            ("EDET_METRICS_BASE_PORT", CONFLICT_METRICS.to_string()),
        ],
    );
    let honest_cluster = spawn_env(
        &home,
        &HONEST,
        |i| if i == 0 { vec!["--client-port".into(), CONFLICT_CLIENT.to_string()] } else { Vec::new() },
        &[info_logs()],
    );
    let proposer =
        spawn_env(&home, &[PROPOSER], |_| Vec::new(), &[info_logs(), ("EDET_CONFLICTING_PROPOSALS", "1".into())]);
    let mut honest = honest_cluster;
    let client = common::client();
    await_health(&client, &[CONFLICT_CLIENT], Duration::from_secs(90)).await;

    let mut seen = Seen(vec![Default::default(); HONEST.len()]);
    let both = loop {
        let part = observe(&home, &HONEST, 8, Budget::within(300)).unwrap_or_else(|why| {
            panic!(
                "the honest nodes stopped committing under a proposer that streams two values: {why}\n{}\n{}",
                tail(&home, 0),
                tail(&home, PROPOSER)
            )
        });
        absorb(&mut seen, part);
        if let Some(split) = seen.disagreement() {
            panic!("the honest nodes split under conflicting proposals: {split}");
        }
        let both: BTreeSet<(u64, i64)> = HONEST
            .iter()
            .flat_map(|&i| two_values(&node_log(&home, i)))
            .map(|t| (t.height, t.round))
            .collect();
        if both.len() >= WANTED && seen.common_heights().len() >= COMMON {
            break both;
        }
        assert!(
            seen.tops().iter().min().copied().unwrap_or(0) < CAP,
            "no honest node logged two values from node 3 at {WANTED} heights in {CAP}: {both:?}\n{}",
            tail(&home, 0)
        );
    };

    // ASSERT that both values reached an honest node, and were node 3's.
    let proposer_log = node_log(&home, PROPOSER);
    let proposed = proposals(&proposer_log);
    let streamed = streamed_second(&proposer_log);
    assert!(!streamed.is_empty(), "node 3 streamed no second value:\n{}", tail(&home, PROPOSER));
    let mut confirmed = 0usize;
    for &i in &HONEST {
        for t in two_values(&node_log(&home, i)) {
            assert_eq!(t.proposer, PROPOSER as u64, "node {i}: two values from a proposer that is not node 3: {t:?}");
            assert_eq!(
                (t.height + t.round as u64) % 4,
                PROPOSER as u64,
                "node {i}: node 3 was not the proposer of {t:?}"
            );
            let first = proposed
                .iter()
                .find(|p| p.height == t.height && p.round == t.round)
                .unwrap_or_else(|| panic!("node 3 logged no proposal for {t:?}"));
            let second = streamed
                .iter()
                .find(|(h, r, _, _)| *h == t.height && *r == t.round)
                .unwrap_or_else(|| panic!("node 3 logged no second stream for {t:?}"));
            assert_eq!(second.3, first.value, "the second value was streamed beside the one proposed: {t:?}");
            let ids: BTreeSet<&String> = [&t.held, &t.second].into_iter().collect();
            assert_eq!(
                ids,
                [&first.value, &second.2].into_iter().collect::<BTreeSet<_>>(),
                "node {i} logged the two ids node 3 proposed and streamed second: {t:?}"
            );
            confirmed += 1;
        }
    }
    assert!(confirmed >= WANTED, "{confirmed} receipts of two values");

    // One decision a height: once on each honest node, the same value on all,
    // and never a value that only had parts.
    let second_values: BTreeSet<String> = streamed.iter().map(|(_, _, second, _)| second.clone()).collect();
    let mut value_at: BTreeMap<u64, String> = BTreeMap::new();
    for &i in &HONEST {
        let decided = decisions(&node_log(&home, i));
        let mut at: BTreeSet<u64> = BTreeSet::new();
        for d in &decided {
            assert!(at.insert(d.height), "node {i} decided height {} twice: {decided:?}", d.height);
            assert!(!second_values.contains(&d.value), "node {i} decided a second value at height {}", d.height);
            match value_at.get(&d.height) {
                Some(other) => assert_eq!(other, &d.value, "height {}: honest nodes decided two values", d.height),
                None => {
                    value_at.insert(d.height, d.value.clone());
                }
            }
        }
        assert!(decided.len() >= COMMON, "node {i} decided {} heights", decided.len());
    }
    eprintln!(
        "conflicting proposals: {} heights where an honest node held two values from node 3 ({both:?}), {} decided \
         heights, one value each; honest tops {:?}",
        both.len(),
        value_at.len(),
        seen.tops()
    );

    // The chain went on, and nobody halted.
    let before = heights(&home, &HONEST).into_iter().max().unwrap_or(0);
    await_height(&home, &HONEST, before + 8, Budget::within(120))
        .unwrap_or_else(|why| panic!("the chain stopped after the conflicting proposals: {why}\n{}", tail(&home, 0)));
    assert_honest_alive(&home, &mut honest, CONFLICT_CLIENT, "under a proposer that streams two values").await;
    drop(proposer);
    drop(honest);
    let _ = std::fs::remove_dir_all(&home);
}
