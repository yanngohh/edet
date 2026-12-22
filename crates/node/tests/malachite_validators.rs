//! **The validator set a node can run is the ledger's, not the genesis's.**
//!
//! Governance can seat a validator (`ValidatorPower`, two thirds of the seed)
//! and a validator can rotate its consensus key (`SetConsensusKey`), and the
//! ledger verifies certificates against the set live at each height. What a
//! node must get from the ledger too is WHO IT IS and WHICH KEY COUNTS: a node
//! that resolved its own key against `genesis.json` could not be written or
//! booted for a validator seated later, and one that signed with the key it
//! booted with went silent at a rotation.
//!
//! Each probe here makes the changed validator's vote NECESSARY by stopping
//! another one, so "the chain keeps committing" is the claim and not a
//! bystander's: with five validators of equal power a commit needs four, and
//! with four it needs three.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_validators
//!
//! Consensus ports 28100–28104 and 28110–28113, clients 7461 and 7462,
//! metrics 29960–29974: clear of every other engine harness.
#![cfg(feature = "malachite")]

use std::path::Path;
use std::time::Duration;

use edet_node::block::{counter_nonce, hex32, pubkey_of, sign_tx, unhex32};
use edet_node::engine_node::peer_id_of_public;
use edet_state::tx::Tx;
use edet_state::types::ProposalKind;

mod common;
use common::{
    await_epoch_settled, await_health, await_height, height_at, heights, node_log, run_cli, run_cli_out, scratch,
    spawn_with, Budget, Cluster, Patience,
};

const CHAIN_ID: &str = "edet-validators-test";

/// A founder's MEMBER key: what signs the governance and the registration.
fn member_secret(i: usize) -> [u8; 32] {
    let mut s = [0xB0u8; 32];
    s[0] = i as u8;
    s
}

fn public_hex(stdout: &str) -> String {
    stdout
        .lines()
        .map(str::trim)
        .find(|l| l.len() == 64 && l.chars().all(|c| c.is_ascii_hexdigit()))
        .expect("keygen prints the public half as a 64-hex line")
        .to_string()
}

fn keygen(file: &Path) -> String {
    public_hex(&run_cli_out(&["malachite", "keygen", "--out", file.to_str().unwrap()]))
}

/// A fresh consensus key for the member `member` to register, and the proof
/// of possession that registration carries, as the operator gets them from
/// `keygen --prove` (the member's address as the wallet shows it).
fn keygen_proving(file: &Path, member: usize) -> (String, [u8; 64]) {
    let address = edet_state::State::address_of(CHAIN_ID, &pubkey_of(&member_secret(member)));
    let address: String = address.iter().map(|b| format!("{b:02x}")).collect();
    let out = run_cli_out(&[
        "malachite",
        "keygen",
        "--out",
        file.to_str().unwrap(),
        "--prove",
        "--chain-id",
        CHAIN_ID,
        "--member",
        &format!("0x{address}"),
    ]);
    let proof_line = out
        .lines()
        .map(str::trim)
        .find(|l| l.len() == 128 && l.chars().all(|c| c.is_ascii_hexdigit()))
        .expect("keygen --prove prints the proof as a 128-hex line");
    let mut proof = [0u8; 64];
    for (i, byte) in proof.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&proof_line[2 * i..2 * i + 2], 16).expect("hex");
    }
    (public_hex(&out), proof)
}

fn peer_entry(base: u16, i: usize, consensus_hex: &str) -> String {
    let id = peer_id_of_public(&unhex32(consensus_hex).expect("64 hex")).expect("a key");
    format!("/ip4/127.0.0.1/tcp/{}/p2p/{id}", base as usize + i)
}

/// `genesis init` for `founders` powered validators, plus unpowered member
/// entries for `extra` founders who run no validator yet. Members 0 and 1 are
/// the two large seed members, so a validator change needs both of them; every
/// other founding validator, and each member in `standing`, declares 100.
///
/// **A key registration is a priced write**, and a founder the seed reaches
/// nowhere holds no allowance and no seat slot, so it could not pay for one —
/// which is why `genesis init` refuses a founding validator that is not a
/// seed member. A declared seed reaches its own declarer (`seed_reach`);
/// 100 is under 1% of the seed, so the two large seed members still carry any
/// two-thirds vote alone.
fn write_genesis(home: &Path, consensus_hex: &[String], extra: usize, standing: &[usize]) -> std::path::PathBuf {
    let genesis_file = home.join("genesis.json");
    let mut args: Vec<String> = vec![
        "genesis".into(),
        "init".into(),
        "--chain-id".into(),
        CHAIN_ID.into(),
        "--out".into(),
        genesis_file.to_str().unwrap().into(),
    ];
    for (i, ck) in consensus_hex.iter().enumerate() {
        let member = pubkey_of(&member_secret(i));
        let proof = common::prove_founder(&home.join(format!("key{i}.json")), CHAIN_ID, &member);
        args.push("--validator".into());
        args.push(format!("{i}:{}:{ck}:1:{proof}", hex32(&member)));
    }
    for j in 0..extra {
        let i = consensus_hex.len() + j;
        args.push("--validator".into());
        args.push(format!("{i}:{}::0", hex32(&pubkey_of(&member_secret(i)))));
    }
    let seeds = ["0:5000".to_string(), "1:5000".to_string()].into_iter().chain(
        (2..consensus_hex.len())
            .chain(standing.iter().copied())
            .map(|i| format!("{i}:100")),
    );
    for spec in seeds {
        args.push("--seed-member".into());
        args.push(spec);
    }
    run_cli(&args.iter().map(String::as_str).collect::<Vec<_>>());
    genesis_file
}

#[allow(clippy::too_many_arguments)]
fn init(home: &Path, genesis: &Path, i: usize, base: u16, metrics: u16, peers: &[String], member: Option<usize>) {
    let home_i = home.join(i.to_string());
    let key = home.join(format!("key{i}.json"));
    let listen = format!("/ip4/127.0.0.1/tcp/{}", base as usize + i);
    let metrics = (metrics as usize + i).to_string();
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

/// Submit a transaction signed by `signers` through the client API and wait
/// for its COMMIT outcome.
async fn commit(client: &reqwest::Client, port: u16, epoch: u64, nonce: u64, tx: Tx, signers: &[[u8; 32]]) {
    let what = format!("{tx:?}");
    let signed =
        sign_tx(CHAIN_ID, tx, counter_nonce(nonce), epoch + edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS, signers)
            .expect("sign");
    let hash = hex32(&signed.hash().expect("tx hash"));
    // The first signer reads it: an outcome is told to the ones who signed the
    // transaction and to validators (`views::tx_outcome`).
    let poller = (0..16).find(|&i| member_secret(i) == signers[0]).expect("a founder's secret") as u64;
    let queued: serde_json::Value = client
        .post(format!("http://127.0.0.1:{port}/tx"))
        .json(&signed)
        .send()
        .await
        .expect("POST /tx")
        .json()
        .await
        .expect("POST /tx returned non-JSON");
    assert_eq!(queued["queued"].as_bool(), Some(true), "the ingress refused {what}: {queued}");
    let mut patience = Patience::within(90);
    loop {
        // As founder 0, a validator: an outcome is told to the ones who signed
        // it and to validators (`views::tx_outcome`).
        let v = common::outcome_as(client, port, CHAIN_ID, poller, &signers[0], &hash).await;
        match v.get("status").and_then(|s| s.as_str()) {
            Some("ok") => return,
            Some("rejected") => panic!("{what} was refused at commit: {v}"),
            _ => {}
        }
        if let Some(why) = patience.spent(&[height_at(client, port).await]) {
            panic!("{what} never committed: {why}");
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// Every node in `live` commits `more` heights past the highest any of them
/// has now — the claim each probe rests on.
fn advances(home: &Path, live: &[usize], more: u64, what: &str) {
    let from = heights(home, live).into_iter().max().unwrap_or(0);
    await_height(home, live, from + more, Budget::within(120)).unwrap_or_else(|why| {
        let logs: Vec<String> = live
            .iter()
            .map(|&i| format!("--- node {i} ---\n{}", tail(&node_log(home, i))))
            .collect();
        panic!("{what}: {why}\n{}", logs.join("\n"))
    });
}

fn tail(log: &str) -> String {
    let lines: Vec<&str> = log.lines().collect();
    lines[lines.len().saturating_sub(15)..].join("\n")
}

/// **A validator the ledger seats after genesis boots, and its vote counts.**
///
/// Four founding validators; a fifth founder holds a member row and no
/// validator. It registers a consensus key, the two seed members grant it
/// power, it writes its home with `--member` and boots from nothing. Then a
/// founding validator stops: four of five is exactly quorum, so every commit
/// after that carries the newcomer's signature.
///
/// Resolved from the genesis alone, `init` refuses the key (no genesis names
/// it) and a hand-written home panics at `get_address`.
#[tokio::test]
async fn a_validator_seated_by_governance_boots_and_its_vote_counts() {
    const BASE: u16 = 28100;
    const CLIENT: u16 = 7461;
    const METRICS: u16 = 29960;
    let home = scratch("malachite-validators-late");
    std::fs::create_dir_all(&home).expect("scratch home");

    // The newcomer registers its key after genesis, with the proof `keygen`
    // gives for its member.
    let (newcomer_hex, newcomer_proof) = keygen_proving(&home.join("key4.json"), 4);
    let consensus_hex: Vec<String> = (0..4)
        .map(|i| keygen(&home.join(format!("key{i}.json"))))
        .chain([newcomer_hex])
        .collect();
    let genesis = write_genesis(&home, &consensus_hex[..4], 1, &[4]);

    for i in 0..4 {
        let peers: Vec<String> = (0..4)
            .filter(|&j| j != i)
            .map(|j| peer_entry(BASE, j, &consensus_hex[j]))
            .collect();
        init(&home, &genesis, i, BASE, METRICS, &peers, None);
        // The founders learn the newcomer's address the way an operator
        // would, before or after the vote: the entry waits until the ledger
        // registers the key it derives from.
        run_cli(&[
            "malachite",
            "add-peer",
            "--home",
            home.join(i.to_string()).to_str().unwrap(),
            "--peer",
            &peer_entry(BASE, 4, &consensus_hex[4]),
        ]);
    }
    let founders_peers: Vec<String> = (0..4).map(|j| peer_entry(BASE, j, &consensus_hex[j])).collect();
    init(&home, &genesis, 4, BASE, METRICS, &founders_peers, Some(4));

    let mut founders: Vec<Cluster> = (0..4)
        .map(|i| {
            spawn_with(
                &home,
                &[i],
                |i| if i == 0 { vec!["--client-port".into(), CLIENT.to_string()] } else { Vec::new() },
            )
        })
        .collect();
    let client = common::client();
    await_health(&client, &[CLIENT]).await;
    let epoch = await_epoch_settled(&client, CLIENT).await;

    let newcomer_key = unhex32(&consensus_hex[4]).expect("64 hex");
    commit(
        &client,
        CLIENT,
        epoch,
        1,
        Tx::SetConsensusKey { member: 4, key: Some(newcomer_key), proof: newcomer_proof },
        &[member_secret(4)],
    )
    .await;
    commit(
        &client,
        CLIENT,
        epoch,
        2,
        Tx::Propose { author: 0, kind: ProposalKind::ValidatorPower { member: 4, power: 1 } },
        &[member_secret(0)],
    )
    .await;
    let proposals: serde_json::Value = client
        .get(format!("http://127.0.0.1:{CLIENT}/proposals"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let pid = proposals["proposals"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|p| p["id"].as_u64())
        .unwrap_or_else(|| panic!("the proposal: {proposals}"));
    for (nonce, a) in [(3u64, 0u64), (4, 1)] {
        commit(&client, CLIENT, epoch, nonce, Tx::Assent { member: a, proposal: pid }, &[member_secret(a as usize)])
            .await;
    }
    let proposals: serde_json::Value = client
        .get(format!("http://127.0.0.1:{CLIENT}/proposals"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(proposals["proposals"][0]["enacted"].as_bool(), Some(true), "two thirds of the seed: {proposals}");

    let _newcomer = spawn_with(&home, &[4], |_| Vec::new());
    let top = heights(&home, &[0]).into_iter().max().unwrap_or(0);
    await_height(&home, &[4], top, Budget::within(120))
        .unwrap_or_else(|why| panic!("the newcomer never synced: {why}\n{}", tail(&node_log(&home, 4))));

    // Four of five: the newcomer's vote is in every commit from here.
    drop(founders.remove(3));
    advances(&home, &[0, 1, 2, 4], 5, "with a founder down the set needed the seated newcomer, and did not get it");

    let log = node_log(&home, 4);
    // A fresh home has replayed only the genesis, where member 4 holds a row
    // and no key yet: it booted saying so, and voted once the ledger caught up.
    assert!(
        log.contains("member 4 has registered no consensus key at height 0"),
        "a fresh home says it follows until the ledger names its key:\n{}",
        tail(&log)
    );
    drop(founders);
    let _ = std::fs::remove_dir_all(&home);
}

/// **A validator that rotates its consensus key keeps voting, and keeps
/// voting across a restart.**
///
/// Validator 3 stages a new key beside the running node and signs the
/// rotation with its member key; the set from the next height names the new
/// key. Validator 1 then stops, so three of four is exactly quorum and every
/// commit carries validator 3's signature — first from the running node,
/// which reads the staged key when the ledger names it, then from a restart
/// holding both files.
///
/// A node signing with the key it booted with has every one of those votes
/// dropped, and the chain stalls (measured: at height 13, 45 s of nothing).
///
/// Mutation that bites: a commit that publishes no key to the ring
/// (`Running::on_decided`, `KeyRing::publish`), stalled after the rotation;
/// a start that publishes none, stalled after the restart.
#[tokio::test]
async fn a_rotated_consensus_key_keeps_its_validator_voting() {
    const BASE: u16 = 28110;
    const CLIENT: u16 = 7462;
    const METRICS: u16 = 29970;
    let home = scratch("malachite-validators-rotate");
    std::fs::create_dir_all(&home).expect("scratch home");

    let consensus_hex: Vec<String> = (0..4).map(|i| keygen(&home.join(format!("key{i}.json")))).collect();
    let genesis = write_genesis(&home, &consensus_hex, 0, &[]);
    for i in 0..4 {
        let peers: Vec<String> = (0..4)
            .filter(|&j| j != i)
            .map(|j| peer_entry(BASE, j, &consensus_hex[j]))
            .collect();
        init(&home, &genesis, i, BASE, METRICS, &peers, None);
    }
    let spawn = |i: usize| {
        spawn_with(&home, &[i], |i| if i == 0 { vec!["--client-port".into(), CLIENT.to_string()] } else { Vec::new() })
    };
    let mut nodes: Vec<Option<Cluster>> = (0..4).map(|i| Some(spawn(i))).collect();
    let client = common::client();
    await_health(&client, &[CLIENT]).await;
    let epoch = await_epoch_settled(&client, CLIENT).await;

    // Staged under the running node, as an operator would: no restart.
    let staged = home.join("3").join("config").join("next_validator_key.json");
    let (rotated_hex, proof) = keygen_proving(&staged, 3);
    let rotated = unhex32(&rotated_hex).expect("64 hex");
    commit(
        &client,
        CLIENT,
        epoch,
        1,
        Tx::SetConsensusKey { member: 3, key: Some(rotated), proof },
        &[member_secret(3)],
    )
    .await;

    nodes[1] = None;
    advances(&home, &[0, 2, 3], 5, "after the rotation the set needed validator 3's new key, and did not get it");
    assert!(
        node_log(&home, 3).contains("with the staged consensus key"),
        "the running node switched to the staged key:\n{}",
        tail(&node_log(&home, 3))
    );

    nodes[3] = None;
    nodes[3] = Some(spawn(3));
    advances(&home, &[0, 2, 3], 5, "after a restart holding both keys, validator 3 stopped counting");
    let log = node_log(&home, 3);
    assert!(log.contains(&format!("votes with consensus key {}", hex32(&rotated))), "{}", tail(&log));

    drop(nodes);
    let _ = std::fs::remove_dir_all(&home);
}
