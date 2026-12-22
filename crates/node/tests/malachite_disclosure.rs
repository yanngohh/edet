//! **What a sealed chain discloses, and to whom.**
//!
//! `SealAmounts` is a policy of the VIEWS a node serves: an anonymous reader
//! of `/contracts` gets a power-of-two bucket. The consensus port is another
//! surface: it answers `GetDecidedValues` with the block, every transaction in
//! the clear, amounts, parties and signers. What it admits is the peers each
//! validator's config names: any other peer id is refused once it identifies
//! itself (`persistent_peers_only`, turned on by `load_config`). Before that,
//! and for a peer that never identifies itself, the port is open to whoever
//! completes the transport handshake, so on a sealed chain the firewall is
//! the boundary and this gate is what holds behind it
//! (`engine_halt::tests::the_peer_gate_admits_every_configured_id_and_refuses_at_its_identity`
//! reads that off the pin).
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_disclosure
//!
//! Consensus ports 28120–28124, client 7463, metrics 29980–29984: clear of
//! every other engine harness.
#![cfg(feature = "malachite")]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use edet_node::block::{counter_nonce, hex32, pubkey_of, sign_tx, unhex32};
use edet_node::engine_node::peer_id_of_public;
use edet_state::tx::Tx;
use edet_state::types::Party;

mod common;
use common::{
    await_epoch_settled, await_health, await_height, heights, node_log, run_cli, run_cli_out, scratch, spawn_with,
    Budget, Patience, HANG,
};

const CHAIN_ID: &str = "edet-disclosure-test";
const BASE: u16 = 28120;
const CLIENT: u16 = 7463;
const METRICS: u16 = 29980;
/// Not a power of two, so the bucket and the figure cannot coincide.
const AMOUNT: f64 = 37.13;

fn member_secret(i: usize) -> [u8; 32] {
    let mut s = [0xC0u8; 32];
    s[0] = i as u8;
    s
}

fn keygen(file: &Path) -> String {
    run_cli_out(&["malachite", "keygen", "--out", file.to_str().unwrap()])
        .lines()
        .map(str::trim)
        .find(|l| l.len() == 64 && l.chars().all(|c| c.is_ascii_hexdigit()))
        .expect("keygen prints the public half as a 64-hex line")
        .to_string()
}

fn peer_entry(i: usize, consensus_hex: &str) -> String {
    let id = peer_id_of_public(&unhex32(consensus_hex).expect("64 hex")).expect("a key");
    format!("/ip4/127.0.0.1/tcp/{}/p2p/{id}", BASE as usize + i)
}

fn init(home: &Path, genesis: &Path, i: usize, peers: &[String], member: Option<usize>) {
    let home_i = home.join(i.to_string());
    let key = home.join(format!("key{i}.json"));
    let listen = format!("/ip4/127.0.0.1/tcp/{}", BASE as usize + i);
    let metrics = (METRICS as usize + i).to_string();
    let joined = peers.join(",");
    let member = member.map(|m| m.to_string());
    let mut args = vec![
        "malachite",
        "init",
        "--home",
        home_i.to_str().unwrap(),
        "--genesis",
        genesis.to_str().unwrap(),
        "--key",
        key.to_str().unwrap(),
        "--listen",
        &listen,
        "--peers",
        &joined,
        "--metrics-port",
        &metrics,
    ];
    if let Some(m) = &member {
        args.extend(["--member", m.as_str()]);
    }
    run_cli(&args);
}

/// **A node nobody listed is refused at a sealed chain's consensus port, and
/// named.**
///
/// Four validators found a chain the way a real one is founded (`genesis
/// init` without `--open-amounts`, so `seal_amounts` is 1.0) and book one
/// obligation of 37.13. Their anonymous view says 64. A fifth node, in no
/// validator's peer list and naming a member the ledger does not have,
/// dials them for as long as the chain takes to commit fifteen more
/// heights: every validator it reaches refuses it when it identifies itself,
/// one names it, and its own disk holds no block.
///
/// Its key is the lowest peer id of five drawn together, so it is the
/// dialing side of each pair (`split_by_dialer`): the only thing it
/// needs from the community is the genesis file and a reachable port.
///
/// Mutation that bites: drop `persistent_peers_only` from `load_config`. The
/// outsider syncs and its log holds 37.13.
#[tokio::test]
async fn a_node_nobody_listed_is_refused_at_a_sealed_chains_consensus_port() {
    let home = scratch("malachite-disclosure");
    std::fs::create_dir_all(&home).expect("scratch home");

    // Five keys, and the one whose peer id sorts lowest is the outsider's:
    // it dials every validator (`split_by_dialer`) by construction rather
    // than by a draw that misses one time in fifty.
    let mut drawn: Vec<(PathBuf, String)> = (0..5)
        .map(|n| {
            let file = home.join(format!("draw{n}.json"));
            let hex = keygen(&file);
            (file, hex)
        })
        .collect();
    drawn.sort_by_key(|(_, hex)| peer_id_of_public(&unhex32(hex).unwrap()).unwrap());
    let (outsider, outsider_hex) = drawn.remove(0);
    let outsider_id = peer_id_of_public(&unhex32(&outsider_hex).unwrap()).unwrap().to_string();
    std::fs::rename(outsider, home.join("key9.json")).expect("the outsider's key");
    let consensus_hex: Vec<String> = drawn
        .into_iter()
        .enumerate()
        .map(|(i, (file, hex))| {
            std::fs::rename(file, home.join(format!("key{i}.json"))).expect("a validator's key");
            hex
        })
        .collect();
    let genesis = home.join("genesis.json");
    let mut args: Vec<String> = ["genesis", "init", "--chain-id", CHAIN_ID, "--out", genesis.to_str().unwrap()]
        .map(String::from)
        .to_vec();
    for (i, ck) in consensus_hex.iter().enumerate() {
        let member = pubkey_of(&member_secret(i));
        let proof = common::prove_founder(&home.join(format!("key{i}.json")), CHAIN_ID, &member);
        args.extend(["--validator".into(), format!("{i}:{}:{ck}:1:{proof}", hex32(&member))]);
    }
    for spec in ["0:5000", "1:5000", "2:100", "3:100"] {
        args.extend(["--seed-member".into(), spec.into()]);
    }
    run_cli(&args.iter().map(String::as_str).collect::<Vec<_>>());

    for i in 0..4 {
        let peers: Vec<String> = (0..4).filter(|&j| j != i).map(|j| peer_entry(j, &consensus_hex[j])).collect();
        init(&home, &genesis, i, &peers, None);
    }
    let validators: Vec<String> = (0..4).map(|j| peer_entry(j, &consensus_hex[j])).collect();
    init(&home, &genesis, 9, &validators, Some(99));

    let cluster = spawn_with(&home, &[0, 1, 2, 3], |i| {
        if i == 0 {
            vec!["--client-port".into(), CLIENT.to_string()]
        } else {
            Vec::new()
        }
    });
    let client = common::client();
    await_health(&client, &[CLIENT]).await;
    let epoch = await_epoch_settled(&client, CLIENT).await;

    let signed = sign_tx(
        CHAIN_ID,
        Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Member(2),
            amount: AMOUNT,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        counter_nonce(1),
        epoch + edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS,
        &[member_secret(2), member_secret(0)],
    )
    .expect("sign");
    let hash = hex32(&signed.hash().expect("tx hash"));
    let queued: serde_json::Value = client
        .post(format!("http://127.0.0.1:{CLIENT}/tx"))
        .json(&signed)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(queued["queued"].as_bool(), Some(true), "the ingress refused the Sale: {queued}");
    let mut patience = Patience::within(90);
    loop {
        // As founder 0, who signed it: an outcome is told to the ones who signed
        // the transaction and to validators (`views::tx_outcome`).
        let v = common::outcome_as(&client, CLIENT, CHAIN_ID, 0, &member_secret(0), &hash).await;
        match v["status"].as_str() {
            Some("ok") => break,
            Some("rejected") => panic!("the Sale was refused at commit: {v}"),
            _ => {}
        }
        if let Some(why) = patience.spent(&heights(&home, &[0, 1, 2, 3])) {
            panic!("the Sale never committed: {why}");
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    // The policy is on: a reader with no identity gets the bucket.
    let contracts: serde_json::Value = client
        .get(format!("http://127.0.0.1:{CLIENT}/contracts"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let served = contracts[0]["original"].as_f64();
    assert_eq!(served, Some(64.0), "an anonymous view of a sealed chain is bucketed: {contracts}");

    let top = heights(&home, &[0]).into_iter().max().unwrap_or(0);
    let outsider = spawn_with(&home, &[9], |_| Vec::new());
    await_height(&home, &[0, 1, 2, 3], top + 15, Budget::within(120))
        .unwrap_or_else(|why| panic!("the validators stopped committing beside the outsider: {why}"));
    // It dials each of them, and each refusal is waited for.
    let refused = "Rejecting connection from non-persistent peer";
    let refusing = || -> Vec<usize> {
        (0..4)
            .filter(|&i| {
                node_log(&home, i)
                    .lines()
                    .any(|l| l.contains(refused) && l.contains(&outsider_id))
            })
            .collect()
    };
    let start = Instant::now();
    while refusing().len() < 4 && start.elapsed() < HANG {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    drop(outsider);
    drop(cluster);

    // Its own disk holds no block, so no amount the view sealed.
    let mut store = edet_node::store::Store::open(home.join("9").join("edet-store")).expect("the outsider's store");
    let held = store.read_wal().expect("its log");
    assert!(
        held.is_empty() && heights(&home, &[9]) == [0],
        "the outsider synced {} block(s) of a sealed chain, the amount the view sealed as {served:?} among them:\n{}",
        held.len(),
        node_log(&home, 9)
    );

    // Every validator it reached refused it at its identity (upstream's
    // gate), and one of them named it: the firewall let it through, which on
    // a sealed chain is the operator's to fix (`engine_halt::unlisted_peers`).
    assert_eq!(refusing(), vec![0, 1, 2, 3], "every validator refuses the outsider:\n{}", node_log(&home, 0));
    let unlisted = "is neither a validator the ledger names nor a configured peer";
    assert!(
        (0..4).any(|i| node_log(&home, i).contains(unlisted)),
        "no validator named the outsider:\n{}",
        node_log(&home, 0)
    );
    let _ = std::fs::remove_dir_all(&home);
}
