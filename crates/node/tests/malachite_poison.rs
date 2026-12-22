//! **A proposer leaves out an envelope whose block would trip the audit, and
//! the set goes on; a proposer without the rule halts the set, as before.**
//!
//! A block applies in place and is audited at commit, so one envelope whose
//! block leaves a state the invariants refuse stops every validator at the
//! same height (`Replica::commit_block`, doc/runbook.md section 3). A proposer
//! runs its batch on an exact copy of the ledger first, the commit's own
//! function and its audit (`replica::dry_run`), and leaves out what trips it.
//!
//! The defect is the harness's: `EDET_POISON_SALE`, an amount in minor units,
//! makes a sale of that amount pay its seller one minor unit too many where it
//! is applied, which the invariants refuse. Four validators of equal power run
//! with it armed:
//!
//! - with the rule on every one, a poisoned sale and an ordinary one are sent
//!   to each; the chain runs twenty heights on with no `HALT:` anywhere, the
//!   ordinary sale is committed, the poison is in no block of any store, and
//!   each validator says once that it left the poison out, at a height it
//!   proposed: once, because it is then out of its mempool and refused;
//! - with the rule off on one (`EDET_PROPOSE_UNCHECKED`, a build without it),
//!   the poison sent there is proposed in its slot, and all four halt at that
//!   height on the audit, as every validator did before the rule.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_poison
//!
//! Consensus ports 28700-28707, client ports 7771-7778 (the metrics ports
//! 29700-29707 are configured and never bound): clear of every other engine
//! harness.
#![cfg(feature = "malachite")]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use edet_node::block::{counter_nonce, dev_secret, hex32, sign_tx, SignedTx, DEV_CHAIN_ID};
use edet_state::tx::Tx;
use edet_state::types::Party;

mod common;
use common::{
    await_epoch_settled, await_health, await_height, compare_stores, fail_stop_lines, heights, node_log, outcome_as,
    run_cli_env, scratch, spawn_env, Budget, HANG,
};

const NODES: usize = 4;
const ALL: [usize; NODES] = [0, 1, 2, 3];
/// The poisoned sale's amount, 41.00, in the minor units `EDET_POISON_SALE`
/// is given.
const POISON: f64 = 41.0;
const POISON_MINOR: u64 = 4_100;
/// How far past the submissions the chain must run.
const HEIGHTS_ON: u64 = 20;

/// A four-validator testnet whose consensus ports start at `consensus`.
fn testnet(name: &str, consensus: u16, metrics: u16) -> PathBuf {
    let home = scratch(name);
    run_cli_env(
        &["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", &NODES.to_string()],
        &[("EDET_CONSENSUS_BASE_PORT", consensus.to_string()), ("EDET_METRICS_BASE_PORT", metrics.to_string())],
    );
    home
}

/// Node `i`'s client port from `client`, and the others' to gossip to.
fn client_args(client: u16) -> impl Fn(usize) -> Vec<String> {
    move |i| {
        let peers: Vec<String> = (0..NODES).map(|j| format!("http://127.0.0.1:{}", client + j as u16)).collect();
        vec!["--client-port".into(), (client + i as u16).to_string(), "--client-peers".into(), peers.join(",")]
    }
}

/// A sale of `amount` by founder 1 to founder 0, signed by both.
fn sale(amount: f64, n: u64, not_after_epoch: u64) -> SignedTx {
    sign_tx(
        DEV_CHAIN_ID,
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        counter_nonce(n),
        not_after_epoch,
        &[dev_secret(0), dev_secret(1)],
    )
    .expect("sign")
}

/// `POST /tx` on `port`: what the node answered.
async fn submit(client: &reqwest::Client, port: u16, tx: &SignedTx) -> serde_json::Value {
    client
        .post(format!("http://127.0.0.1:{port}/tx"))
        .json(tx)
        .send()
        .await
        .unwrap_or_else(|e| panic!("POST /tx on :{port}: {e}"))
        .json()
        .await
        .unwrap_or_else(|e| panic!("POST /tx on :{port} returned non-JSON: {e}"))
}

/// Queued, held already by gossip, or, where gossip brought it first and the
/// node proposed since, left out already.
fn on_its_way(answer: &serde_json::Value) -> bool {
    answer["queued"] == true || answer["refused"] == "ET-ING-003" || answer["refused"] == "ET-ING-006"
}

/// Every height of every named node's store that carries `tx`.
fn carried(home: &Path, live: &[usize], tx: &SignedTx) -> Vec<(usize, u64)> {
    let canonical = tx.canonical_hash().expect("a hash");
    let mut found = Vec::new();
    for &i in live {
        let dir = home.join(i.to_string()).join("edet-store");
        let mut store = edet_node::store::Store::open_read_only(&dir).expect("the store opens read-only");
        for block in store.read_wal().expect("the log reads") {
            if block.txs.iter().any(|t| t.canonical_hash().ok() == Some(canonical)) {
                found.push((i, block.height));
            }
        }
    }
    found
}

/// The heights at which a node's log says it left `hash` out.
fn exclusions(log: &str, hash: &str) -> Vec<u64> {
    log.lines()
        .filter(|l| l.contains(&format!("envelope {hash} left out of the block")))
        .filter_map(|l| l.split("proposer: height ").nth(1)?.split(':').next()?.parse().ok())
        .collect()
}

/// **The set goes on past a poisoned sale its proposers leave out.**
///
/// Mutation that bites: every validator proposing without the dry run
/// (`EDET_PROPOSE_UNCHECKED` on all four, the branch of `on_get_value` that
/// takes no copy); the first proposer to hold the poison proposes it, all four
/// halt at that height, and the wait fails `stalled`.
#[tokio::test]
async fn a_poisoned_sale_is_left_out_by_every_proposer_and_the_set_goes_on() {
    const CONSENSUS: u16 = 28700;
    const METRICS: u16 = 29700;
    const CLIENT: u16 = 7771;
    let home = testnet("malachite-poison", CONSENSUS, METRICS);
    let ports: Vec<u16> = ALL.iter().map(|&i| CLIENT + i as u16).collect();
    let armed = [("EDET_POISON_SALE", POISON_MINOR.to_string())];
    let _cluster = spawn_env(&home, &ALL, client_args(CLIENT), &armed);
    let client = common::client();
    await_health(&client, &ports).await;
    await_height(&home, &ALL, 2, Budget::within(180)).unwrap_or_else(|why| panic!("the four start: {why}"));
    let epoch = await_epoch_settled(&client, ports[0]).await;
    for i in ALL {
        assert!(node_log(&home, i).contains("EDET_POISON_SALE=4100"), "node {i} armed the poison");
    }

    let (ordinary, poison) = (sale(40.0, 1, epoch + 10), sale(POISON, 2, epoch + 10));
    let before = heights(&home, &ALL).into_iter().max().unwrap_or(0);
    for &port in &ports {
        for tx in [&poison, &ordinary] {
            let answer = submit(&client, port, tx).await;
            assert!(on_its_way(&answer), "node :{port} takes it: {answer}");
        }
    }
    let from = heights(&home, &ALL).into_iter().max().unwrap_or(0);
    await_height(&home, &ALL, from + HEIGHTS_ON, Budget::within(240))
        .unwrap_or_else(|why| panic!("the set runs on past the poison: {why}\n{}", node_log(&home, 0)));

    for i in ALL {
        let stops = fail_stop_lines(&home, i);
        assert!(stops.is_empty(), "node {i} stopped nowhere: {stops:?}");
    }
    let outcome =
        outcome_as(&client, ports[0], DEV_CHAIN_ID, 0, &dev_secret(0), &hex32(&ordinary.hash().unwrap())).await;
    assert_eq!(outcome["status"], "ok", "the ordinary sale is committed: {outcome}");
    assert!(carried(&home, &ALL, &ordinary).len() == NODES, "in every store");
    assert_eq!(carried(&home, &ALL, &poison), Vec::<(usize, u64)>::new(), "and the poison in no block of any");
    compare_stores(&home, &ALL).unwrap_or_else(|why| panic!("the stores agree: {why}"));

    let shown = hex32(&poison.hash().unwrap());
    for (i, &port) in ALL.iter().zip(&ports) {
        let said = exclusions(&node_log(&home, *i), &shown);
        assert_eq!(said.len(), 1, "node {i} left the poison out once, at a height it proposed: {said:?}");
        assert!(said[0] > before, "after it was sent, at {before}: {said:?}");
        let outcome = outcome_as(&client, port, DEV_CHAIN_ID, 0, &dev_secret(0), &shown).await;
        assert_eq!(outcome["code"], "ET-ING-006", "node {i} answers the poison's outcome with its code: {outcome}");
        let again = submit(&client, port, &poison).await;
        assert_eq!(again["refused"], "ET-ING-006", "and refuses it when it comes again: {again}");
    }
    let _ = std::fs::remove_dir_all(&home);
}

/// The height of a node's `HALT:` line for a block it could not commit.
fn halted_at(log: &str) -> Option<u64> {
    log.lines()
        .find_map(|l| l.split("HALT: the block certified at height ").nth(1))
        .and_then(|rest| rest.split_whitespace().next()?.parse().ok())
}

/// **A proposer without the rule halts the set, as before it**: what the
/// docs say a federation on two builds still meets. The poison sent to the
/// validator proposing unchecked is in its block at its slot, and every
/// validator that receives the certified block halts at that height on the
/// audit: a quorum at least. One the others stopped before telling has nobody
/// left to hear it from, and stays below.
#[tokio::test]
async fn a_proposer_without_the_rule_halts_the_set_at_its_slot() {
    const CONSENSUS: u16 = 28704;
    const METRICS: u16 = 29704;
    const CLIENT: u16 = 7775;
    const UNCHECKED: usize = 3;
    let home = testnet("malachite-poison-unchecked", CONSENSUS, METRICS);
    let ports: Vec<u16> = ALL.iter().map(|&i| CLIENT + i as u16).collect();
    let armed = [("EDET_POISON_SALE", POISON_MINOR.to_string())];
    let _checked = spawn_env(&home, &[0, 1, 2], client_args(CLIENT), &armed);
    let _unchecked = spawn_env(
        &home,
        &[UNCHECKED],
        client_args(CLIENT),
        &[armed[0].clone(), ("EDET_PROPOSE_UNCHECKED", "1".to_string())],
    );
    let client = common::client();
    await_health(&client, &ports).await;
    await_height(&home, &ALL, 2, Budget::within(180)).unwrap_or_else(|why| panic!("the four start: {why}"));
    let epoch = await_epoch_settled(&client, ports[UNCHECKED]).await;
    assert!(node_log(&home, UNCHECKED).contains("EDET_PROPOSE_UNCHECKED:"), "the override reached the process");

    let poison = sale(POISON, 2, epoch + 10);
    let answer = submit(&client, ports[UNCHECKED], &poison).await;
    assert_eq!(answer["queued"], true, "the unchecked validator takes it: {answer}");

    let until = Instant::now() + HANG;
    let mut quorum: Option<Instant> = None;
    let halts = loop {
        let halts: Vec<Option<u64>> = ALL.iter().map(|&i| halted_at(&node_log(&home, i))).collect();
        let stopped = halts.iter().flatten().count();
        if stopped >= 3 {
            quorum.get_or_insert_with(Instant::now);
        }
        if stopped == NODES || quorum.is_some_and(|at| at.elapsed() > Duration::from_secs(10)) {
            break halts;
        }
        assert!(Instant::now() < until, "a quorum halts on the poison: {halts:?} at {:?}", heights(&home, &ALL));
        std::thread::sleep(Duration::from_millis(200));
    };
    let at = halts.iter().flatten().copied().next().expect("a height");
    assert!(halts.iter().flatten().all(|h| *h == at), "at one height together: {halts:?}");
    let tops = heights(&home, &ALL);
    assert!(tops.iter().all(|&h| h < at), "nobody commits it, halted or not: {tops:?} against {at}");
    let log = node_log(&home, UNCHECKED);
    assert!(
        log.contains(&format!("EDET_PROPOSE_UNCHECKED: height {at}'s batch")),
        "the height the unchecked validator proposed unchecked:\n{log}"
    );
    for i in ALL.into_iter().filter(|&i| halts[i].is_some()) {
        let line = node_log(&home, i)
            .lines()
            .find(|l| l.contains("HALT:"))
            .unwrap_or_default()
            .to_string();
        assert!(line.contains("impossible state"), "node {i} halted on the audit: {line}");
    }
    let _ = std::fs::remove_dir_all(&home);
}
