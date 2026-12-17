//! **A real genesis, booted.** Four operators mint their own consensus keys, an
//! author writes a genesis with a real chain id, each operator writes their node
//! home, and three of the four — exactly quorum, so every commit carries all of
//! them — agree on a transaction signed with a founder's MEMBER key.
//!
//! Every other engine test in this crate boots `write_testnet`'s homes, which
//! name edet's own published dev keys, the published state-root salt and the
//! reserved `edet-dev` chain id — so three gates that exist for real chains
//! were never once exercised by anything that boots:
//!
//!   * the **dev-key tripwire**, which refuses a published key off the harness
//!     chain, in `genesis init` and again at first boot;
//!   * the **state-root salt**, drawn from the OS CSPRNG by `genesis init` and
//!     required by `genesis_state` on any chain but the harness one — every
//!     validator must hold the SAME value or they compute different roots and
//!     cannot agree, and nothing had ever carried a generated one through a
//!     real commit;
//!   * the **ceremony tooling** itself (`keygen`, `init`), which is what an
//!     operator runs instead of hand-writing `config.toml` and
//!     `priv_validator_key.json`.
//!
//! Real OS processes over loopback, like `malachite_cluster.rs`, and node 0
//! also serves the client API so the claim can be "the ledger holds this row"
//! rather than only "the hashes match".
//!
//!   cargo test -p edet-node --features malachite --test malachite_federation \
//!     -- --nocapture
//!
//! Consensus base port 27000, deliberately clear of the loopback testnet's
//! 26600, `malachite_byzantine`'s 26800 and Fedora's `passim` at 27500.
#![cfg(feature = "malachite")]

use std::path::Path;
use std::time::Duration;

use edet_node::block::{counter_nonce, hex32, pubkey_of, sign_tx, unhex32};
use edet_node::engine_node::peer_id_of_public;
use edet_state::tx::Tx;
use edet_state::types::Party;

mod common;
use common::{bin, observe, run_cli, run_cli_out, scratch, spawn_with, Budget};

const CHAIN_ID: &str = "edet-federation-test";
const NODES: usize = 4;
const CONSENSUS_BASE: u16 = 27000;
const CLIENT_PORT: u16 = 7441;
const METRICS_BASE: u16 = 29900;
/// The founders' MEMBER keys. Not `block::dev_secret`: those are published, and
/// `genesis init` refuses a published key on a chain that is not the harness
/// one — which is one of the things this test is here to walk through.
fn member_secret(i: usize) -> [u8; 32] {
    let mut s = [0xA0u8; 32];
    s[0] = i as u8;
    s
}

/// The `keygen` line that carries the public half: the command prints a
/// sentence, then the hex on a line of its own, then the instruction. Reading
/// the 64-hex line rather than a fixed offset keeps the test from pinning the
/// prose.
fn public_hex(stdout: &str) -> String {
    stdout
        .lines()
        .map(str::trim)
        .find(|l| l.len() == 64 && l.chars().all(|c| c.is_ascii_hexdigit()))
        .expect("keygen prints the public half as a 64-hex line")
        .to_string()
}

#[tokio::test]
async fn a_federation_founded_by_the_ceremony_commits_and_agrees() {
    let home = scratch("malachite-federation");
    std::fs::create_dir_all(&home).expect("scratch home");
    let genesis_file = home.join("genesis.json");

    // 1. Every operator mints their own consensus key and reads off the
    //    public half. The private half never leaves the file.
    let mut consensus_hex = Vec::new();
    for i in 0..NODES {
        let key_file = home.join(format!("key{i}.json"));
        let out = run_cli_out(&["malachite", "keygen", "--out", key_file.to_str().unwrap()]);
        assert!(!out.contains("seed"), "keygen must never print the private half: {out}");
        consensus_hex.push(public_hex(&out));
        // The peer id it prints is the one the genesis's public key derives
        // to, or the entry an operator copies from it never matches a dial.
        let derived = peer_id_of_public(&unhex32(&consensus_hex[i]).expect("64 hex"))
            .expect("a key")
            .to_string();
        assert!(out.lines().any(|l| l.trim() == derived), "keygen prints the peer id {derived}: {out}");
    }

    // 2. The author writes the genesis. A real chain id, so the dev-key
    //    tripwire is live and a fresh root salt is drawn; four powered
    //    validators, which is the BFT floor `genesis init` enforces.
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
    // Every founding validator seeds (`genesis init` refuses one that
    // does not), which also gives the community a seed at all — with none
    // every capacity is zero for ever, and the members signing below would
    // hold no write allowance either.
    for i in 0..NODES {
        args.push("--seed-member".into());
        args.push(format!("{i}:5000"));
    }
    run_cli(&args.iter().map(String::as_str).collect::<Vec<_>>());

    let genesis: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&genesis_file).expect("genesis written")).expect("genesis json");
    assert!(!genesis["root_salt"].is_null(), "a real chain must carry its own state-root salt");

    // 3. Every operator writes their home from that genesis and their own key.
    //    Nothing here is hand-written and nothing is copied from a testnet.
    for i in 0..NODES {
        let peers: Vec<String> = (0..NODES)
            .filter(|&j| j != i)
            .map(|j| {
                let id = peer_id_of_public(&unhex32(&consensus_hex[j]).expect("64 hex")).expect("a key");
                format!("/ip4/127.0.0.1/tcp/{}/p2p/{id}", CONSENSUS_BASE as usize + j)
            })
            .collect();
        run_cli(&[
            "malachite",
            "init",
            "--home",
            home.join(i.to_string()).to_str().unwrap(),
            "--genesis",
            genesis_file.to_str().unwrap(),
            "--key",
            home.join(format!("key{i}.json")).to_str().unwrap(),
            "--listen",
            &format!("/ip4/127.0.0.1/tcp/{}", CONSENSUS_BASE as usize + i),
            "--peers",
            &peers.join(","),
            "--metrics-port",
            &(METRICS_BASE as usize + i).to_string(),
        ]);
    }

    // 4. Boot three of the four. Quorum for four equal-power validators is
    //    `ceil(2*4/3) = 3`, so every commit has to carry all three live nodes
    //    and none of them can quietly fall behind — which is what makes a
    //    height-by-height hash comparison a statement about agreement rather
    //    than about who happened to keep up. Node 0 also serves the client
    //    API, so the claim can be about the ledger and not only the hashes.
    let live: Vec<usize> = (0..NODES - 1).collect();
    let _cluster = spawn_with(&home, &live, |i| {
        if i == 0 {
            vec!["--client-port".to_string(), CLIENT_PORT.to_string()]
        } else {
            Vec::new()
        }
    });

    let client = common::client();
    await_health(&client, CLIENT_PORT, Duration::from_secs(90)).await;
    // A fresh genesis starts at epoch 0 while the wall clock is ~20,000 epochs
    // ahead, and `MAX_EPOCH_ADVANCE_PER_BLOCK` caps catch-up at 10,000 a
    // block — so a validity window computed before this point names an epoch
    // the chain has not reached, the transaction is refused as too far in the
    // future, and the commit never arrives.
    let epoch = await_epoch_settled(&client, CLIENT_PORT, Duration::from_secs(120)).await;

    // 5. A transaction signed with two founders' MEMBER keys against THIS
    //    chain id — the digest binds it, so one minted for the harness chain
    //    is refused here — entering through the client API a wallet uses.
    let tx =
        Tx::Sale { seller: Party::Member(0), buyer: Party::Member(1), amount: 10.0, maturity_epochs: 30, arb: None };
    let signed = sign_tx(
        CHAIN_ID,
        tx,
        counter_nonce(1),
        epoch + edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS,
        &[member_secret(0), member_secret(1)],
    )
    .expect("sign with two member keys");
    let hash = hex32(&signed.hash().expect("tx hash"));
    let queued: serde_json::Value = client
        .post(format!("http://127.0.0.1:{CLIENT_PORT}/tx"))
        .json(&signed)
        .send()
        .await
        .expect("POST /tx")
        .json()
        .await
        .expect("POST /tx returned non-JSON");
    assert_eq!(queued["queued"].as_bool(), Some(true), "the ingress refused a well-formed signed Sale: {queued}");
    assert_eq!(
        await_committed(&client, CLIENT_PORT, &hash, Duration::from_secs(90))
            .await
            .as_deref(),
        Some("ok"),
        "the federation never committed the founders' obligation"
    );

    // 6. Every node agrees, and the row is on the book — the part
    //    `status.json` cannot say.
    let seen = observe(&home, &live, 1, Budget::within(120)).unwrap_or_else(|why| {
        panic!("the ceremony-founded validators never reached a height they had all committed: {why}")
    });
    if let Some(split) = seen.disagreement() {
        panic!("the federation disagreed: {split}");
    }
    let common = seen.common_heights();
    assert!(!common.is_empty(), "no height was reported by every live node, so nothing was compared");

    let rows = get_json(&client, CLIENT_PORT, "/contracts").await;
    let rows = rows.as_array().cloned().unwrap_or_default();
    assert_eq!(rows.len(), 1, "exactly the one obligation submitted: {rows:?}");
    let row = &rows[0];
    assert_eq!(row["status"].as_str(), Some("active"));
    // Read as an anonymous viewer, which is what an unauthenticated `GET
    // /contracts` is: the parties are withheld from anyone who is not one of
    // them or a validator, so they are not what this asserts.
    assert!(row.get("debtor").is_none(), "an anonymous read must not name the parties: {row}");
    // A founder's first trade is uncovered, and on a fresh genesis every
    // trade is a first trade: founders are given no stakes in one another, so
    // the debtor's capacity is zero until a settlement writes one.
    assert_eq!(row["covered"].as_bool(), Some(false), "nobody has staked on this debtor yet: {row}");

    eprintln!(
        "a federation founded by keygen + genesis init + init reached heights {:?}, agreed at every one of \
         {} shared height(s), and carries the founders' obligation",
        seen.tops(),
        common.len()
    );
    drop(_cluster);
    let _ = std::fs::remove_dir_all(&home);
}

async fn await_health(client: &reqwest::Client, port: u16, timeout: Duration) {
    let start = std::time::Instant::now();
    loop {
        let up = matches!(
            client.get(format!("http://127.0.0.1:{port}/health")).send().await,
            Ok(r) if r.status().is_success()
        );
        if up {
            return;
        }
        assert!(start.elapsed() <= timeout, "the client API on :{port} never came up within {timeout:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn get_json(client: &reqwest::Client, port: u16, path: &str) -> serde_json::Value {
    client
        .get(format!("http://127.0.0.1:{port}{path}"))
        .send()
        .await
        .unwrap_or_else(|e| panic!("GET {path} on :{port}: {e}"))
        .json()
        .await
        .unwrap_or_else(|e| panic!("GET {path} on :{port} returned non-JSON: {e}"))
}

/// Wait until the chain's epoch has reached the one wall-clock implies. Not
/// "it looked stable for a moment": the clamp is idempotent within a wall-clock
/// second, so the epoch sits still for ~1 s at a time while still climbing.
async fn await_epoch_settled(client: &reqwest::Client, port: u16, timeout: Duration) -> u64 {
    let want = edet_kernel::constants::epoch_at(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("wall clock after the unix epoch")
            .as_secs(),
    );
    let start = std::time::Instant::now();
    loop {
        let epoch = get_json(client, port, "/network").await["epoch"].as_u64().unwrap_or(0);
        if epoch >= want {
            return epoch;
        }
        assert!(start.elapsed() <= timeout, "the chain's epoch never reached wall-clock ({epoch} < {want})");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Poll `/tx/outcome/<hash>` until the node reports a COMMIT outcome —
/// `pending` is still only the mempool. As founder 0, who signed the sale this
/// harness commits: an outcome is told to the ones who signed the transaction
/// and to validators (`views::tx_outcome`).
async fn await_committed(client: &reqwest::Client, port: u16, hash: &str, timeout: Duration) -> Option<String> {
    let start = std::time::Instant::now();
    loop {
        let v = common::outcome_as(client, port, CHAIN_ID, 0, &member_secret(0), hash).await;
        match v.get("status").and_then(|s| s.as_str()) {
            Some("ok") => return Some("ok".into()),
            Some("rejected") => return Some(format!("rejected: {}", v.get("code").cloned().unwrap_or_default())),
            _ => {}
        }
        if start.elapsed() > timeout {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// `init` is where an operator is told the key file is the wrong one, in a
/// sentence that names the file — after it, all the node can do is refuse to
/// boot.
///
/// Driven through the BINARY rather than the library, because a check that
/// only exists in a function nobody calls from the CLI is a check an operator
/// never meets.
#[test]
fn the_cli_refuses_a_home_whose_key_the_genesis_does_not_name() {
    let home = scratch("malachite-federation-wrongkey");
    std::fs::create_dir_all(&home).expect("scratch home");
    let genesis_file = home.join("genesis.json");

    let mut consensus_hex = Vec::new();
    for i in 0..NODES {
        consensus_hex.push(public_hex(&run_cli_out(&[
            "malachite",
            "keygen",
            "--out",
            home.join(format!("key{i}.json")).to_str().unwrap(),
        ])));
    }
    // A fifth key nobody named.
    let stranger = home.join("stranger.json");
    run_cli(&["malachite", "keygen", "--out", stranger.to_str().unwrap()]);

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
    for i in 0..NODES {
        args.push("--seed-member".into());
        args.push(format!("{i}:5000"));
    }
    run_cli(&args.iter().map(String::as_str).collect::<Vec<_>>());

    let out = std::process::Command::new(bin())
        .args([
            "malachite",
            "init",
            "--home",
            home.join("0").to_str().unwrap(),
            "--genesis",
            genesis_file.to_str().unwrap(),
            "--key",
            stranger.to_str().unwrap(),
            "--listen",
            "/ip4/127.0.0.1/tcp/27010",
        ])
        .output()
        .expect("run init");
    assert!(!out.status.success(), "init must refuse a key the genesis does not name");
    let err = String::from_utf8_lossy(&out.stderr) + String::from_utf8_lossy(&out.stdout);
    assert!(err.contains("not one this genesis names"), "the refusal must say what is wrong: {err}");
    assert!(!home.join("0").join("config").exists(), "a refused init writes no home");

    let _ = std::fs::remove_dir_all(&home);
}

/// **A genesis file that seeds nobody, or carries a key the node does not
/// read, is said at `malachite init` and at every start** (nothing is
/// refused, so an older file boots as it did). A file written by `genesis
/// init` says nothing. The report's file: the roll misspelt `seed-members`,
/// which founds a community that seeds nothing and reads no key of it, and
/// which no check of the ceremony ever saw.
///
/// Mutation that bites: drop `genesis_warnings` from `init_home` (the init
/// half is silent) or from `EdetNode::start` (the boot half is silent).
#[tokio::test]
async fn a_genesis_that_seeds_nobody_or_has_an_unknown_key_is_said_at_init_and_at_boot() {
    const CONSENSUS: u16 = CONSENSUS_BASE + 10;
    const METRICS: u16 = METRICS_BASE + 5;
    let home = scratch("malachite-federation-unknown-key");
    std::fs::create_dir_all(&home).expect("scratch home");
    let genesis_file = home.join("genesis.json");
    let mut consensus_hex = Vec::new();
    for i in 0..NODES {
        let key_file = home.join(format!("key{i}.json"));
        consensus_hex.push(public_hex(&run_cli_out(&["malachite", "keygen", "--out", key_file.to_str().unwrap()])));
    }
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
        args.push("--seed-member".into());
        args.push(format!("{i}:5000"));
    }
    run_cli(&args.iter().map(String::as_str).collect::<Vec<_>>());

    let init = |name: &str| {
        let peers: Vec<String> = (1..NODES)
            .map(|j| {
                let id = peer_id_of_public(&unhex32(&consensus_hex[j]).expect("64 hex")).expect("a key");
                format!("/ip4/127.0.0.1/tcp/{}/p2p/{id}", CONSENSUS_BASE as usize + j)
            })
            .collect();
        let out = std::process::Command::new(bin())
            .args([
                "malachite",
                "init",
                "--home",
                home.join(name).to_str().unwrap(),
                "--genesis",
                genesis_file.to_str().unwrap(),
                "--key",
                home.join("key0.json").to_str().unwrap(),
                "--listen",
                &format!("/ip4/127.0.0.1/tcp/{CONSENSUS}"),
                "--peers",
                &peers.join(","),
                "--metrics-port",
                &METRICS.to_string(),
            ])
            .output()
            .expect("run malachite init");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stderr).into_owned()
    };

    let said = init("clean");
    assert!(!said.contains("warning"), "a file `genesis init` wrote says nothing: {said}");

    // The roll misspelt in place.
    let mut file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&genesis_file).expect("genesis")).expect("genesis json");
    let roll = file.as_object_mut().expect("an object").remove("seed_members").expect("a roll");
    file["seed-members"] = roll;
    std::fs::write(&genesis_file, file.to_string()).expect("write the typo");

    let said = init("0");
    assert!(said.contains("\"seed-members\""), "the unknown key is named at init: {said}");
    assert!(said.contains("seed NOTHING"), "and so is the empty roll it leaves: {said}");

    // The same at every start. `init` writes the node's own copy from what the
    // file parsed to, so the typo is gone from it (the roll said apart is the
    // warning that lasts); a copy edited by hand keeps its key, and the start
    // names it. One node, alone, on a port of its own, until its log has said so.
    let copy = home.join("0").join("config").join("genesis.json");
    let mut own: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&copy).expect("the node's copy")).expect("json");
    assert!(own.get("seed-members").is_none(), "the node's copy keeps nothing it does not read");
    own["seed-members"] = serde_json::json!([]);
    std::fs::write(&copy, own.to_string()).expect("edit the copy");
    let _node = spawn_with(&home, &[0], |_| Vec::new());
    let started = std::time::Instant::now();
    let log = loop {
        let log = common::node_log(&home, 0);
        if (log.contains("\"seed-members\"") && log.contains("seed NOTHING"))
            || started.elapsed() > Duration::from_secs(30)
        {
            break log;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert!(log.contains("\"seed-members\""), "the unknown key is named at the start: {log}");
    assert!(log.contains("seed NOTHING"), "and so is the empty roll: {log}");
    drop(_node);
    let _ = std::fs::remove_dir_all(&home);
}

/// **No founding validator holds a third of the power unless the ceremony
/// says so.** A commit needs more than two thirds, so a third is a veto over
/// every block and over every change to the set. `genesis init` refuses a
/// split where one validator reaches it — a third exactly included — names
/// the validator and the way out, and writes nothing; `--allow-blocking-power`
/// founds it so. Nothing is booted.
///
/// Mutation that bites: compare with `>` instead of `>=` (or drop the check)
/// and the exact third is founded.
#[test]
fn a_founding_validator_holding_a_third_of_the_power_is_refused_unless_allowed() {
    let home = scratch("malachite-federation-power");
    std::fs::create_dir_all(&home).expect("scratch home");
    let genesis_file = home.join("genesis.json");
    let found = |powers: &[u64], allow: bool| {
        let _ = std::fs::remove_file(&genesis_file);
        let mut args: Vec<String> = vec![
            "genesis".into(),
            "init".into(),
            "--chain-id".into(),
            CHAIN_ID.into(),
            "--out".into(),
            genesis_file.to_str().unwrap().into(),
        ];
        for (i, power) in powers.iter().enumerate() {
            let (secret, member) = ([0xD0 + i as u8; 32], pubkey_of(&member_secret(i)));
            let (ck, proof) = (hex32(&pubkey_of(&secret)), common::founder_proof(&secret, CHAIN_ID, &member));
            args.push("--validator".into());
            args.push(format!("{i}:{}:{ck}:{power}:{proof}", hex32(&member)));
            args.push("--seed-member".into());
            args.push(format!("{i}:1000"));
        }
        if allow {
            args.push("--allow-blocking-power".into());
        }
        let out = std::process::Command::new(bin())
            .args(&args)
            .output()
            .expect("run genesis init");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout),
        )
    };

    for powers in [[2u64, 1, 1, 1], [3, 2, 2, 2]] {
        let (ok, said) = found(&powers, false);
        assert!(!ok, "{powers:?}: one validator at a third or more must be refused: {said}");
        assert!(said.contains("validator 0 holds") && said.contains("--allow-blocking-power"), "{said}");
        assert!(!genesis_file.exists(), "a refused founding writes no genesis");
    }
    let (ok, said) = found(&[2, 1, 1, 1], true);
    assert!(ok && genesis_file.exists(), "the ceremony may found it so, in words: {said}");
    let (ok, said) = found(&[3, 2, 2, 3], false);
    assert!(ok, "every validator below a third founds without the flag: {said}");
    let _ = std::fs::remove_dir_all(&home);
}

/// **`genesis init` founds no chain a wallet cannot declare**: an id with a
/// trailing space (what `--chain-id "$(cat id.txt)"` makes of a file ending
/// in one), a tab, or past 64 UTF-16 units is refused by name and nothing is
/// written; the wallet's grammar (`attest::declarable_chain_id`). Nothing is
/// booted.
///
/// Mutation that bites: drop the `declarable_chain_id` line from `genesis
/// init`, and the trailing space is founded.
#[test]
fn a_chain_id_no_wallet_can_declare_is_refused_by_the_ceremony() {
    let home = scratch("malachite-federation-chain-id");
    std::fs::create_dir_all(&home).expect("scratch home");
    let genesis_file = home.join("genesis.json");
    let found = |chain_id: &str| {
        let _ = std::fs::remove_file(&genesis_file);
        let mut args: Vec<String> = vec![
            "genesis".into(),
            "init".into(),
            "--chain-id".into(),
            chain_id.into(),
            "--out".into(),
            genesis_file.to_str().unwrap().into(),
        ];
        for i in 0..4 {
            let (secret, member) = ([0xD0 + i as u8; 32], pubkey_of(&member_secret(i)));
            let (ck, proof) = (hex32(&pubkey_of(&secret)), common::founder_proof(&secret, chain_id, &member));
            args.push("--validator".into());
            args.push(format!("{i}:{}:{ck}:1:{proof}", hex32(&member)));
            args.push("--seed-member".into());
            args.push(format!("{i}:1000"));
        }
        let out = std::process::Command::new(bin())
            .args(&args)
            .output()
            .expect("run genesis init");
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned(), genesis_file.exists())
    };
    for bad in ["edet-federation-test ", "edet\tfederation", &"x".repeat(65)] {
        let (ok, said, written) = found(bad);
        assert!(!ok && !written, "{bad:?} must be refused and nothing written: {said}");
        assert!(said.contains("chain id"), "the refusal names the chain id: {said}");
    }
    let (ok, said, written) = found(CHAIN_ID);
    assert!(ok && written, "a declarable id founds: {said}");
    let _ = std::fs::remove_dir_all(&home);
}

/// **`genesis init` says it when a seed member holds half of the seed, on a
/// real chain, and goes on.** The sentence is on standard error, the genesis is
/// written and the exit is zero; four equal seed members found without a word,
/// and a throwaway chain (`--dev`) is not asked. Nothing is booted.
///
/// Mutation that bites: drop the call from `genesis init`, or its `!dev` gate.
#[test]
fn a_founding_seed_member_holding_half_is_warned_by_the_ceremony() {
    let home = scratch("malachite-federation-half");
    std::fs::create_dir_all(&home).expect("scratch home");
    let genesis_file = home.join("genesis.json");
    let found = |seeds: &[u64], dev: bool| {
        let _ = std::fs::remove_file(&genesis_file);
        let mut args: Vec<String> = vec![
            "genesis".into(),
            "init".into(),
            "--chain-id".into(),
            if dev { "edet-dev".into() } else { CHAIN_ID.into() },
            "--out".into(),
            genesis_file.to_str().unwrap().into(),
        ];
        for (i, seed) in seeds.iter().enumerate() {
            let chain = if dev { "edet-dev" } else { CHAIN_ID };
            let (secret, member) = ([0xD0 + i as u8; 32], pubkey_of(&member_secret(i)));
            let (ck, proof) = (hex32(&pubkey_of(&secret)), common::founder_proof(&secret, chain, &member));
            args.push("--validator".into());
            args.push(format!("{i}:{}:{ck}:1:{proof}", hex32(&member)));
            args.push("--seed-member".into());
            args.push(format!("{i}:{seed}"));
        }
        if dev {
            args.push("--dev".into());
        }
        let out = std::process::Command::new(bin())
            .args(&args)
            .output()
            .expect("run genesis init");
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned(), genesis_file.exists())
    };

    let (ok, said, written) = found(&[5000, 100, 100, 100], false);
    assert!(ok && written, "a half is said, never refused: {said}");
    assert!(
        said.contains("seed member 0 declares") && said.contains("half or more"),
        "the ceremony names the member holding half: {said}"
    );
    let (ok, said, written) = found(&[1000, 1000, 1000, 1000], false);
    assert!(ok && written, "{said}");
    assert!(!said.contains("half or more"), "four equal seed members are not warned: {said}");
    let (ok, said, written) = found(&[5000, 100, 100, 100], true);
    assert!(ok && written, "{said}");
    assert!(!said.contains("half or more"), "a throwaway chain is not asked: {said}");
    let _ = std::fs::remove_dir_all(&home);
}

/// A home written by `init` is one `resolve_peer_names` accepts and the loaders
/// read — checked without booting anything, so it says so in a second.
#[test]
fn a_ceremony_home_is_readable_without_booting_it() {
    let home = scratch("malachite-federation-readback");
    std::fs::create_dir_all(&home).expect("scratch home");
    let key = home.join("key.json");
    let hex = public_hex(&run_cli_out(&["malachite", "keygen", "--out", key.to_str().unwrap()]));
    let genesis_file = home.join("genesis.json");
    let mut args: Vec<String> = vec![
        "genesis".into(),
        "init".into(),
        "--chain-id".into(),
        CHAIN_ID.into(),
        "--out".into(),
        genesis_file.to_str().unwrap().into(),
    ];
    // Four validators even though only one home is written: the BFT floor is
    // what `genesis init` checks, and this probe boots nothing.
    for i in 0..NODES {
        args.push("--validator".into());
        let member = pubkey_of(&member_secret(i));
        let (ck, proof) = if i == 0 {
            (hex.clone(), common::prove_founder(&key, CHAIN_ID, &member))
        } else {
            let secret = [0xB0 + i as u8; 32];
            (hex32(&pubkey_of(&secret)), common::founder_proof(&secret, CHAIN_ID, &member))
        };
        args.push(format!("{i}:{}:{ck}:1:{proof}", hex32(&member)));
    }
    for i in 0..NODES {
        args.push("--seed-member".into());
        args.push(format!("{i}:1000"));
    }
    run_cli(&args.iter().map(String::as_str).collect::<Vec<_>>());

    let id = |i: usize| peer_id_of_public(&pubkey_of(&[0xB0 + i as u8; 32])).expect("a key");
    let peers = format!("/ip4/127.0.0.1/tcp/27021/p2p/{},/dns4/localhost/tcp/27022/p2p/{}", id(1), id(2));
    run_cli(&[
        "malachite",
        "init",
        "--home",
        home.join("0").to_str().unwrap(),
        "--genesis",
        genesis_file.to_str().unwrap(),
        "--key",
        key.to_str().unwrap(),
        "--listen",
        "/ip4/127.0.0.1/tcp/27020",
        "--peers",
        &peers,
        "--moniker",
        "arno",
    ]);

    let raw = std::fs::read_to_string(home.join("0/config/config.toml")).expect("config written");
    assert!(raw.contains("arno"), "the moniker is the operator's: {raw}");
    assert!(
        raw.contains(&format!("/dns4/localhost/tcp/27022/p2p/{}", id(2))),
        "a named peer is written as given: {raw}"
    );

    let config = load_home(&home.join("0"));
    // The name is resolved, the node dials exactly the peers above its own
    // id, and it names the rest to the gate by their id alone.
    let own = peer_id_of_public(&unhex32(&hex).expect("64 hex")).expect("a key");
    let listed = [(1usize, 27021u16), (2, 27022)];
    let want: Vec<String> = listed
        .iter()
        .filter(|&&(i, _)| id(i) > own)
        .map(|&(i, port)| format!("/ip4/127.0.0.1/tcp/{port}/p2p/{}", id(i)))
        .chain(
            listed
                .iter()
                .filter(|&&(i, _)| id(i) < own)
                .map(|&(i, _)| format!("/p2p/{}", id(i))),
        )
        .collect();
    let got: Vec<String> = config.consensus.p2p.persistent_peers.iter().map(|p| p.to_string()).collect();
    assert_eq!(got, want, "resolved literals where it dials, ids alone for the rest");
    assert!(config.consensus.p2p.persistent_peers_only, "only the peers it names are let in");
    assert!(!config.consensus.p2p.discovery.enabled);

    let _ = std::fs::remove_dir_all(&home);
}

/// **The ceremony prints the roll every founder checks** (G1): `genesis
/// init` and each operator's `malachite init` name, from the genesis as it
/// loads, every seed member with its address, its seed and its share of the
/// roll, every validator with its power and share, the term, the floor and
/// the sealing, and `init` asks each founder to check its own line; `genesis
/// init` says the file goes to the operators alone. Nothing is booted.
///
/// Mutation that bites: drop the roll from either command's output, or the
/// line on the file.
#[test]
fn the_ceremony_prints_the_roll_every_founder_checks() {
    let home = scratch("malachite-federation-roll");
    std::fs::create_dir_all(&home).expect("scratch home");
    let key = home.join("key.json");
    let hex = public_hex(&run_cli_out(&["malachite", "keygen", "--out", key.to_str().unwrap()]));
    let genesis_file = home.join("genesis.json");
    let mut args: Vec<String> = vec![
        "genesis".into(),
        "init".into(),
        "--chain-id".into(),
        CHAIN_ID.into(),
        "--out".into(),
        genesis_file.to_str().unwrap().into(),
        "--term".into(),
        "60".into(),
    ];
    let seeds = [5000u64, 2000, 2000, 1000];
    for (i, seed) in seeds.iter().enumerate() {
        let member = pubkey_of(&member_secret(i));
        let (ck, proof) = if i == 0 {
            (hex.clone(), common::prove_founder(&key, CHAIN_ID, &member))
        } else {
            let secret = [0xB0 + i as u8; 32];
            (hex32(&pubkey_of(&secret)), common::founder_proof(&secret, CHAIN_ID, &member))
        };
        args.push("--validator".into());
        args.push(format!("{i}:{}:{ck}:1:{proof}", hex32(&member)));
        args.push("--seed-member".into());
        args.push(format!("{i}:{seed}"));
    }
    let founded = run_cli_out(&args.iter().map(String::as_str).collect::<Vec<_>>());
    let joined = run_cli_out(&[
        "malachite",
        "init",
        "--home",
        home.join("0").to_str().unwrap(),
        "--genesis",
        genesis_file.to_str().unwrap(),
        "--key",
        key.to_str().unwrap(),
        "--listen",
        "/ip4/127.0.0.1/tcp/27030",
    ]);
    for (who, said) in [("genesis init", &founded), ("malachite init", &joined)] {
        assert!(said.contains("the roll, 4 seed member(s) declaring 10000 between them"), "{who}: {said}");
        for (i, (seed, share)) in seeds.iter().zip(["50.00", "20.00", "20.00", "10.00"]).enumerate() {
            let address: String = edet_state::State::address_of(CHAIN_ID, &pubkey_of(&member_secret(i)))
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let line = format!("member {i} at {address}: seed {seed}, {share}% of the roll");
            assert!(said.contains(&line), "{who} names {line:?}: {said}");
            assert!(said.contains(&format!("member {i}: power 1, 25.00% of the power")), "{who}: {said}");
        }
        assert!(
            said.contains("the term: 60 epochs; the validator floor: 4") && said.contains("amounts SEALED"),
            "{who}: {said}"
        );
    }
    assert!(joined.contains("check your own line and the whole roll"), "{joined}");
    // The file goes to the operators alone: it carries the state-root salt.
    assert!(founded.contains("to the operators alone") && founded.contains("Publish only its sha256sum"), "{founded}");
    let _ = std::fs::remove_dir_all(&home);
}

fn load_home(home: &Path) -> edet_node::engine_node::EdetConfig {
    edet_node::engine_node::EdetApp::at(home.to_path_buf(), None)
        .load_config()
        .expect("config loads")
}

/// **A founding consensus key is named only as its holder proved it.** On a
/// real chain `genesis init` refuses an entry whose key carries no proof of
/// possession, naming the command that makes one, and refuses a proof made
/// for another member; with every key proved the file carries each proof.
/// `keygen --prove --member-key` and `malachite prove` print the same proof
/// for one key. Each operator's `malachite init` loads the genesis as a start
/// would: a tampered proof is refused, and entries with no proof are said
/// and joined. The harness chain (`--dev`) asks for none. Nothing is booted.
///
/// Mutations that bite: drop the `genesis init` refusal (the unproved entry
/// is founded); drop `init`'s load (the tampered proof joins), or its warning.
#[test]
fn a_founding_consensus_key_is_named_only_as_its_holder_proved_it() {
    let home = scratch("malachite-federation-proof");
    std::fs::create_dir_all(&home).expect("scratch home");
    let genesis_file = home.join("genesis.json");
    let member = |i: usize| pubkey_of(&member_secret(i));
    let key = |i: usize| home.join(format!("key{i}.json"));

    // One key minted with its proof, three proved after the fact; the two
    // commands agree on a key.
    let minted = run_cli_out(&[
        "malachite",
        "keygen",
        "--out",
        key(0).to_str().unwrap(),
        "--prove",
        "--chain-id",
        CHAIN_ID,
        "--member-key",
        &hex32(&member(0)),
    ]);
    let mut keys = vec![public_hex(&minted)];
    for i in 1..NODES {
        keys.push(public_hex(&run_cli_out(&["malachite", "keygen", "--out", key(i).to_str().unwrap()])));
    }
    let proofs: Vec<String> = (0..NODES)
        .map(|i| common::prove_founder(&key(i), CHAIN_ID, &member(i)))
        .collect();
    assert!(minted.contains(&proofs[0]), "keygen --prove and prove print one proof for one key: {minted}");

    let found = |proof_of: &dyn Fn(usize) -> String| {
        let _ = std::fs::remove_file(&genesis_file);
        let mut args: Vec<String> = vec![
            "genesis".into(),
            "init".into(),
            "--chain-id".into(),
            CHAIN_ID.into(),
            "--out".into(),
            genesis_file.to_str().unwrap().into(),
        ];
        for (i, ck) in keys.iter().enumerate() {
            args.push("--validator".into());
            args.push(format!("{i}:{}:{ck}:1:{}", hex32(&member(i)), proof_of(i)));
            args.push("--seed-member".into());
            args.push(format!("{i}:5000"));
        }
        let out = std::process::Command::new(bin())
            .args(&args)
            .output()
            .expect("run genesis init");
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (ok, said) = found(&|i| if i == 2 { String::new() } else { proofs[i].clone() });
    assert!(!ok && !genesis_file.exists(), "an unproved key founds nothing: {said}");
    assert!(
        said.contains("no proof of possession")
            && said.contains(&format!(
                "malachite prove --key FILE --chain-id {CHAIN_ID} --member-key {}",
                hex32(&member(2))
            )),
        "the refusal names the command: {said}"
    );
    let (ok, said) = found(&|i| if i == 2 { proofs[3].clone() } else { proofs[i].clone() });
    assert!(!ok && said.contains("genesis entry 2") && said.contains("does not prove"), "another member's: {said}");
    let (ok, said) = found(&|i| proofs[i].clone());
    assert!(ok, "every key proved: {said}");
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&genesis_file).expect("the genesis")).expect("json");
    for (i, proof) in proofs.iter().enumerate() {
        assert_eq!(written["validators"][i]["consensus_proof"].as_str(), Some(proof.as_str()), "entry {i}");
    }

    // Each operator's init loads it as a start would.
    let init = |genesis: &Path, dir: &str| {
        let out = std::process::Command::new(bin())
            .args([
                "malachite",
                "init",
                "--home",
                home.join(dir).to_str().unwrap(),
                "--genesis",
                genesis.to_str().unwrap(),
                "--key",
                key(0).to_str().unwrap(),
                "--listen",
                "/ip4/127.0.0.1/tcp/27010",
            ])
            .output()
            .expect("run init");
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (ok, said) = init(&genesis_file, "proved");
    assert!(ok && !said.contains("no proof"), "a proved genesis joins without a word: {said}");
    let rewrite = |name: &str, edit: &dyn Fn(&mut serde_json::Value)| {
        let mut g = written.clone();
        edit(&mut g);
        let path = home.join(name);
        std::fs::write(&path, serde_json::to_string(&g).expect("json")).expect("write");
        path
    };
    let tampered = rewrite("tampered.json", &|g| {
        let flipped = proofs[1].replacen(&proofs[1][..1], if &proofs[1][..1] == "0" { "1" } else { "0" }, 1);
        g["validators"][1]["consensus_proof"] = flipped.into();
    });
    let (ok, said) = init(&tampered, "tampered");
    assert!(!ok && said.contains("does not prove"), "a tampered proof is refused: {said}");
    let stripped = rewrite("stripped.json", &|g| {
        for i in 1..NODES {
            g["validators"][i].as_object_mut().expect("an entry").remove("consensus_proof");
        }
    });
    let (ok, said) = init(&stripped, "stripped");
    assert!(ok && said.contains("no proof of possession (entries 1, 2, 3)"), "said and joined: {said}");

    // The harness chain asks for none.
    let dev = home.join("dev.json");
    let mut args: Vec<String> = ["genesis", "init", "--chain-id", "edet-dev", "--dev", "--out", dev.to_str().unwrap()]
        .map(String::from)
        .to_vec();
    for (i, ck) in keys.iter().enumerate() {
        args.extend(["--validator".into(), format!("{i}:{}:{ck}:1", hex32(&member(i)))]);
        args.extend(["--seed-member".into(), format!("{i}:5000")]);
    }
    run_cli(&args.iter().map(String::as_str).collect::<Vec<_>>());
    let _ = std::fs::remove_dir_all(&home);
}
