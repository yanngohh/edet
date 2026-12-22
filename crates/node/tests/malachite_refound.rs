//! **A chain whose set lost half its power for good, founded again from the
//! last state that set certified.**
//!
//! A commit needs more than two thirds of the voting power, and so does every
//! change to the set, whose enacting block the old set must commit: with two
//! of four equal validators gone, nothing on the chain can ever seat another.
//! The recovery is an off-chain act (`edet_node::recovery`): an operator
//! exports the last snapshot with every certified block above it, the tool
//! prints the request the seed members' wallets sign, the assents come back as
//! codes, and the tool writes a genesis for a NEW chain id whose state is the
//! old one's, copied whole, under a new set. Every node checks all of it again
//! at boot.
//!
//! Walked here end to end over real processes: the old chain founded by the
//! ceremony and halted for good; the request printed and read back; a recovery
//! the seed refuses at two thirds and founds at more than half three terms
//! later; the new chain booted on new hosts for two members, resuming the day
//! after its last with the days between paused; the old chain's row on its
//! book; a signature for one ledger refused on the other.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_refound
//!
//! Consensus ports 28200–28203 (the old chain) and 28204–28207 (the new),
//! metrics 29950–29957, client ports 7481 (old node 0) and 7482 (new node 0),
//! clear of every other engine harness.
#![cfg(feature = "malachite")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use ed25519_dalek::{Signer as _, SigningKey};
use edet_kernel::constants::{epoch_at, epoch_start, LEVY_FRANCHISE_TERMS, MAX_TX_LIFETIME_EPOCHS};
use edet_node::attest::{parse_recovery_request, recovery_assent_code, RecoveryAssent, RecoveryRequest};
use edet_node::block::{counter_nonce, hex32, pubkey_of, sign_tx, unhex32, SignedTx};
use edet_node::engine_node::peer_id_of_public;
use edet_node::recovery::date_of_day;
use edet_state::tx::Tx;
use edet_state::types::Party;

mod common;
use common::{
    await_epoch_settled, await_health, await_height, height_at, heights, node_log, run_cli, run_cli_out, scratch,
    spawn_env, Budget, Patience, HANG,
};

const OLD_CHAIN: &str = "edet-refound-old";
const NEW_CHAIN: &str = "edet-refound-new";
const OLD_CONSENSUS: usize = 28200;
const NEW_CONSENSUS: usize = 28204;
const METRICS: usize = 29950;
const OLD_CLIENT: u16 = 7481;
const NEW_CLIENT: u16 = 7482;
/// A snapshot every eight blocks rather than every 128: a probe that halts a
/// chain past a snapshot cannot wait for the default. Harness-only.
const SNAPSHOT_INTERVAL: u64 = 8;
/// Members 0..=3 validate; member 4 seeds and runs no validator on the old
/// chain.
const SEEDS: [u64; 5] = [5000, 5000, 4000, 4000, 6000];
/// The new chain's clocks run ahead (`EDET_CLOCK_SKEW_SECS`, the harness-only
/// shift `malachite_clock.rs` uses; the debug binary honours it on a real
/// chain id) to the second the recovery's day opens, as the voters' own clocks
/// reach it on a real chain: the first block of a recovered chain is dated on
/// or after the recovery's day, so the chain commits nothing before. The days
/// between the halt and then are a halt the new chain records.
const OPENING_MARGIN_SECS: u64 = 120;
/// The old chain's term, `genesis init`'s default.
const TERM: u64 = 30;

/// The founders' MEMBER keys: not `block::dev_secret`, which a real chain
/// refuses, and not the federation's either.
fn member_secret(i: usize) -> [u8; 32] {
    let mut s = [0xB0u8; 32];
    s[0] = i as u8;
    s
}

/// The 64-hex line `keygen` prints, read without pinning its prose.
fn public_hex(stdout: &str) -> String {
    stdout
        .lines()
        .map(str::trim)
        .find(|l| l.len() == 64 && l.chars().all(|c| c.is_ascii_hexdigit()))
        .expect("keygen prints the public half as a 64-hex line")
        .to_string()
}

fn keygen(path: &Path) -> [u8; 32] {
    unhex32(&public_hex(&run_cli_out(&["malachite", "keygen", "--out", path.to_str().unwrap()]))).expect("64 hex")
}

/// `malachite init` for one home of `genesis`, listening on `port`, naming
/// `peers` (port and consensus key) as every operator does.
fn init(dir: &Path, genesis: &Path, key: &Path, port: usize, peers: &[(usize, [u8; 32])], metrics: usize) {
    let peers: Vec<String> = peers
        .iter()
        .map(|&(p, k)| format!("/ip4/127.0.0.1/tcp/{p}/p2p/{}", peer_id_of_public(&k).expect("a key")))
        .collect();
    run_cli(&[
        "malachite",
        "init",
        "--home",
        dir.to_str().unwrap(),
        "--genesis",
        genesis.to_str().unwrap(),
        "--key",
        key.to_str().unwrap(),
        "--listen",
        &format!("/ip4/127.0.0.1/tcp/{port}"),
        "--peers",
        &peers.join(","),
        "--metrics-port",
        &metrics.to_string(),
    ]);
}

/// Run `edet-node` and hand back whether it succeeded, and what it printed
/// on each stream.
fn cli(args: &[String]) -> (bool, String, String) {
    let out = Command::new(common::bin()).args(args).output().expect("run edet-node");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("wall clock after the unix epoch")
        .as_secs()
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

async fn post_tx(client: &reqwest::Client, port: u16, tx: &SignedTx) -> serde_json::Value {
    client
        .post(format!("http://127.0.0.1:{port}/tx"))
        .json(tx)
        .send()
        .await
        .expect("POST /tx")
        .json()
        .await
        .expect("POST /tx returned non-JSON")
}

/// Poll `/tx/outcome/<hash>` of `chain`'s node until it reports a commit
/// outcome, as founder 0, who signed the sales this harness commits: an outcome
/// is told to the ones who signed the transaction and to validators
/// (`views::tx_outcome`).
async fn await_committed(client: &reqwest::Client, port: u16, chain: &str, hash: &str) -> Option<String> {
    let mut patience = Patience::within(90);
    loop {
        let v = common::outcome_as(client, port, chain, 0, &member_secret(0), hash).await;
        match v.get("status").and_then(|s| s.as_str()) {
            Some("ok") => return Some("ok".into()),
            Some("rejected") => return Some(format!("rejected: {}", v.get("code").cloned().unwrap_or_default())),
            _ => {}
        }
        if let Some(why) = patience.spent(&[height_at(client, port).await]) {
            eprintln!("{hash} on :{port}: {why}");
            return None;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// A `Sale` 0 → 1 of 10.0, signed by both founders for `chain`.
fn sale(chain: &str, nonce: u64, not_after_epoch: u64) -> SignedTx {
    let tx = Tx::Sale {
        seller: Party::Member(0),
        buyer: Party::Member(1),
        amount: 10.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    sign_tx(chain, tx, counter_nonce(nonce), not_after_epoch, &[member_secret(0), member_secret(1)])
        .expect("a sale signs")
}

/// **Wait for a height the export starts from the latest snapshot at**: every
/// node past the first snapshot, and the highest two to four blocks past one.
/// A pair that loses its peers in flight may still commit the height they were
/// voting on, so a halt here leaves a certified block above the latest
/// snapshot whichever of the next heights the pair reaches, and the harness
/// walks one path every run. A chain stopped AT a snapshot's height is
/// exported from the snapshot before it
/// (`a_chain_stopped_at_a_snapshot_is_exported_from_the_snapshot_before_it`).
fn await_halt_point(home: &Path, live: &[usize]) -> u64 {
    await_height(home, live, SNAPSHOT_INTERVAL + 2, Budget::within(240))
        .unwrap_or_else(|why| panic!("the old chain never committed past its first snapshot: {why}"));
    let mut patience = Patience::within(120);
    loop {
        let top = heights(home, live).into_iter().max().unwrap_or(0);
        if (2..=4).contains(&(top % SNAPSHOT_INTERVAL)) {
            return top;
        }
        if let Some(why) = patience.spent(&[top]) {
            panic!("the old chain stopped advancing: {why}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[tokio::test]
async fn a_chain_halted_for_good_is_founded_again_from_its_last_certified_state() {
    let home = scratch("malachite-refound");
    let old = home.join("old");
    let new = home.join("new");
    std::fs::create_dir_all(&old).expect("old homes");
    std::fs::create_dir_all(&new).expect("new homes");
    let key_file = |name: &str| -> PathBuf { home.join(format!("{name}.json")) };
    let client = common::client();

    // (a) The old chain's ceremony: four validators at power 1 and a fifth
    // seed member that runs none.
    let keys: Vec<[u8; 32]> = (0..4).map(|i| keygen(&key_file(&format!("key{i}")))).collect();
    let old_genesis = home.join("old.json");
    let mut args: Vec<String> = vec![
        "genesis".into(),
        "init".into(),
        "--chain-id".into(),
        OLD_CHAIN.into(),
        "--out".into(),
        old_genesis.to_str().unwrap().into(),
    ];
    for (i, ck) in keys.iter().enumerate() {
        let member = pubkey_of(&member_secret(i));
        let proof = common::prove_founder(&key_file(&format!("key{i}")), OLD_CHAIN, &member);
        args.push("--validator".into());
        args.push(format!("{i}:{}:{}:1:{proof}", hex32(&member), hex32(ck)));
    }
    args.push("--validator".into());
    args.push(format!("4:{}::0", hex32(&pubkey_of(&member_secret(4)))));
    for (i, seed) in SEEDS.iter().enumerate() {
        args.push("--seed-member".into());
        args.push(format!("{i}:{seed}"));
    }
    run_cli(&args.iter().map(String::as_str).collect::<Vec<_>>());

    // (b) Four homes, run as two pairs so a pair can be lost at once.
    for i in 0..4 {
        let peers: Vec<(usize, [u8; 32])> = (0..4).filter(|&j| j != i).map(|j| (OLD_CONSENSUS + j, keys[j])).collect();
        init(
            &old.join(i.to_string()),
            &old_genesis,
            &key_file(&format!("key{i}")),
            OLD_CONSENSUS + i,
            &peers,
            METRICS + i,
        );
    }
    let tight = [("EDET_SNAPSHOT_INTERVAL", SNAPSHOT_INTERVAL.to_string())];
    let client_on = |port: u16| {
        move |i: usize| if i == 0 { vec!["--client-port".to_string(), port.to_string()] } else { Vec::new() }
    };
    let first = spawn_env(&old, &[0, 1], client_on(OLD_CLIENT), &tight);
    let second = spawn_env(&old, &[2, 3], |_| Vec::new(), &tight);
    await_health(&client, &[OLD_CLIENT]).await;
    let epoch = await_epoch_settled(&client, OLD_CLIENT).await;
    let first_sale = sale(OLD_CHAIN, 1, epoch + MAX_TX_LIFETIME_EPOCHS);
    let queued = post_tx(&client, OLD_CLIENT, &first_sale).await;
    assert_eq!(queued["queued"].as_bool(), Some(true), "the old chain refused a signed Sale: {queued}");
    let hash = hex32(&first_sale.hash().expect("a hash"));
    assert_eq!(
        await_committed(&client, OLD_CLIENT, OLD_CHAIN, &hash).await.as_deref(),
        Some("ok"),
        "the old chain never committed the founders' obligation"
    );
    let all = [0usize, 1, 2, 3];
    await_halt_point(&old, &all);

    // (c) Half the power gone for good: the set is frozen, and nothing the
    // chain could commit would seat another.
    drop(second);
    std::thread::sleep(Duration::from_secs(3));
    let stopped = heights(&old, &[0, 1]);
    std::thread::sleep(Duration::from_secs(15));
    assert_eq!(heights(&old, &[0, 1]), stopped, "half the power commits nothing");
    drop(first);

    // (d) The last snapshot and every certified block above it, and what the
    // tool prints from them. The new hosts' keys first: the request names the
    // new set.
    let bundle = home.join("old.bundle");
    run_cli(&[
        "malachite",
        "export-snapshot",
        "--home",
        old.join("0").to_str().unwrap(),
        "--out",
        bundle.to_str().unwrap(),
    ]);
    let certified = edet_node::engine_malachite::certified_state(
        &edet_node::engine_malachite::SnapshotBundle::decode(&std::fs::read(&bundle).expect("the bundle"))
            .expect("a bundle"),
    )
    .expect("the bundle certifies the old chain's last state");
    let halt = certified.halt_day;

    // (e) Member 3 lost its host and brings a new key, which the recovery
    // registers; member 4 runs a validator for the first time; member 2 is
    // gone for good and never assents.
    let key3 = keygen(&key_file("key3new"));
    let key4 = keygen(&key_file("key4"));
    // Every key of the new set is proved for the new chain and the address the
    // copied ledger holds (fixed on the old one), the kept keys of members 0 and
    // 1 beside the two new ones: the proof is its operator's consent to a chain
    // it may never have heard of.
    let address = |m: usize| edet_state::State::address_of(OLD_CHAIN, &pubkey_of(&member_secret(m)));
    let proof = |name: &str, m: usize| common::prove_member(&key_file(name), NEW_CHAIN, &address(m));
    let new_set = [
        (0usize, keys[0], Some(proof("key0", 0))),
        (1, keys[1], Some(proof("key1", 1))),
        (3, key3, Some(proof("key3new", 3))),
        (4, key4, Some(proof("key4", 4))),
    ];
    // `assents` are appended as given: `--assent CODE` pairs, or `--assents FILE`.
    // `withheld` names the members whose proof is left off their entry.
    let recover_with =
        |withheld: &[usize], day: u64, assents: &[String], out: Option<&Path>| -> (bool, String, String) {
            let mut args: Vec<String> = vec![
                "genesis".into(),
                "recover".into(),
                "--from".into(),
                bundle.to_str().unwrap().into(),
                "--chain-id".into(),
                NEW_CHAIN.into(),
                "--day".into(),
                date_of_day(day),
            ];
            for (member, ck, proof) in &new_set {
                let proof = proof
                    .as_ref()
                    .filter(|_| !withheld.contains(member))
                    .map_or_else(String::new, |p| format!(":{p}"));
                args.push("--validator".into());
                args.push(format!("{member}:{}:{}:1{proof}", hex32(&pubkey_of(&member_secret(*member))), hex32(ck)));
            }
            args.extend(assents.iter().cloned());
            if let Some(out) = out {
                args.push("--out".into());
                args.push(out.to_str().unwrap().into());
            }
            cli(&args)
        };
    let recover = |day: u64, assents: &[String], out: Option<&Path>| recover_with(&[], day, assents, out);
    // A new key with no proof of possession is refused by name, with the
    // command that proves it for the new chain and the member's address.
    let (ok, _, stderr) = recover_with(&[3], halt, &[], None);
    let addr3: String = address(3).iter().map(|b| format!("{b:02x}")).collect();
    assert!(
        !ok && stderr.contains("validator 3") && stderr.contains("no proof") && stderr.contains(&addr3),
        "an unproved new key is refused, the proving command named: {stderr}"
    );
    // So is a kept one: the ledger already holds member 0's key, and the
    // re-founding still asks its operator to prove it for the new chain.
    let (ok, _, stderr) = recover_with(&[0], halt, &[], None);
    let addr0: String = address(0).iter().map(|b| format!("{b:02x}")).collect();
    assert!(
        !ok && stderr.contains("validator 0")
            && stderr.contains("already holds")
            && stderr.contains("no proof")
            && stderr.contains(&addr0),
        "an unproved kept key is refused too, the proving command named: {stderr}"
    );
    let (ok, stdout, stderr) = recover(halt, &[], None);
    assert!(ok, "the request is printed: {stdout}{stderr}");
    let code = stdout
        .lines()
        .find(|l| l.starts_with("edet://recovery?"))
        .expect("the request code on a line");
    let request = parse_recovery_request(code).expect("the code reads back");
    let mut set: Vec<([u8; 32], u64)> = new_set.iter().map(|(_, ck, _)| (*ck, 1)).collect();
    set.sort_by_key(|&(key, _)| key);
    let fingerprint = edet_node::attest::set_fingerprint(&set);
    assert_eq!(
        request,
        RecoveryRequest {
            from_chain_id: OLD_CHAIN.into(),
            height: certified.height,
            app_hash: certified.app_hash,
            to_chain_id: NEW_CHAIN.into(),
            fingerprint,
            set,
            day: halt,
        },
        "the request names the old chain's last certified state, the new chain and its set, each validator \
         with its power"
    );
    // What a wallet does on a phone: the digest computed from the request,
    // signed with the member's own key.
    let assent = |member: usize, day: u64| -> String {
        let request = RecoveryRequest { day, ..request.clone() };
        let signer = SigningKey::from_bytes(&member_secret(member));
        recovery_assent_code(&RecoveryAssent {
            member: member as u64,
            key: signer.verifying_key().to_bytes(),
            signature: signer.sign(&request.digest(member as u64)).to_bytes(),
            to_chain_id: NEW_CHAIN.into(),
        })
    };

    // (f) 14,000 of 24,000 is 58%: under two thirds on the halt day, more than
    // half once the chain has stood still three terms. The codes come on the
    // command line the first time and in a file, one a line, the second.
    let new_genesis = home.join("new.json");
    let assents: Vec<String> = [0, 1, 3]
        .iter()
        .flat_map(|&m| ["--assent".to_string(), assent(m, halt)])
        .collect();
    let (ok, stdout, stderr) = recover(halt, &assents, Some(&new_genesis));
    let said = format!("{stdout}{stderr}");
    assert!(!ok, "58% of the live roll is under two thirds: {said}");
    assert!(said.contains("14000 of the live roll's 24000") && said.contains("two thirds"), "the bar is named: {said}");
    assert!(!new_genesis.exists(), "a refused recovery writes nothing");
    let later = halt + LEVY_FRANCHISE_TERMS * TERM + 1;
    let codes: Vec<String> = [0, 1, 3].iter().map(|&m| assent(m, later)).collect();
    let listed = home.join("assents.txt");
    std::fs::write(&listed, format!("{}\n\n", codes.join("\n"))).expect("the assents file");
    let assents = ["--assents".to_string(), listed.to_str().unwrap().to_string()];
    let (ok, stdout, stderr) = recover(later, &assents, Some(&new_genesis));
    assert!(ok && new_genesis.exists(), "more than half, three terms on: {stdout}{stderr}");
    assert!(stdout.contains("which meets the bar") && stdout.contains("more than half"), "{stdout}");
    assert!(stderr.contains("WARNING") && stderr.contains("after today"), "a day after today is said: {stderr}");

    // (g) The new chain: members 0 and 1 on the keys they kept, member 3 on
    // its new host, member 4 on its first.
    let hosts = [(0usize, "key0", keys[0]), (1, "key1", keys[1]), (2, "key3new", key3), (3, "key4", key4)];
    for &(slot, name, _) in &hosts {
        let peers: Vec<(usize, [u8; 32])> = hosts
            .iter()
            .filter(|h| h.0 != slot)
            .map(|h| (NEW_CONSENSUS + h.0, h.2))
            .collect();
        init(
            &new.join(slot.to_string()),
            &new_genesis,
            &key_file(name),
            NEW_CONSENSUS + slot,
            &peers,
            METRICS + 4 + slot,
        );
    }
    // **The recovery's day has not come by the voters' clocks**: the new
    // chain is started with clocks at today's, 91 days before the day it is
    // dated, and its voters refuse the first block live, whoever proposes it.
    // Nothing commits, and the log says why. The same homes are started again
    // with clocks at the day.
    let early = spawn_env(&new, &all, client_on(NEW_CLIENT), &[]);
    await_health(&client, &[NEW_CLIENT]).await;
    // Watched for 25 s, and for as long as it takes a voter to have refused.
    let refusals = || {
        (0..4)
            .filter(|&i| node_log(&new, i).contains("this chain is recovered from day"))
            .count()
    };
    let waited = Instant::now();
    while waited.elapsed() < Duration::from_secs(25) || (refusals() == 0 && waited.elapsed() < HANG) {
        assert_eq!(heights(&new, &all), vec![0; 4], "a chain recovered from a day to come commits nothing");
        std::thread::sleep(Duration::from_millis(500));
    }
    let refusals = refusals();
    assert!(refusals > 0, "a voter says why it refused height 1: {}", node_log(&new, 0));
    drop(early);
    std::thread::sleep(Duration::from_secs(3));

    let skew = epoch_start(later) + OPENING_MARGIN_SECS - now_secs();
    let resumed_day = epoch_at(now_secs() + skew);
    let skewed = [("EDET_CLOCK_SKEW_SECS", skew.to_string())];
    let recovered = spawn_env(&new, &all, client_on(NEW_CLIENT), &skewed);
    await_health(&client, &[NEW_CLIENT]).await;
    await_height(&new, &all, 3, Budget::within(240))
        .unwrap_or_else(|why| panic!("the recovered chain never committed: {why}\n{}", node_log(&new, 0)));

    // (h) The day after its last, the days between paused, the old row on
    // the book, member 3 voting with the key the recovery registered.
    let network = get_json(&client, NEW_CLIENT, "/network").await;
    assert_eq!(network["chain_id"], NEW_CHAIN, "{network}");
    assert_eq!(network["recovered_from"]["chain_id"], OLD_CHAIN, "{network}");
    assert_eq!(network["recovered_from"]["height"].as_u64(), Some(certified.height), "{network}");
    assert_eq!(network["recovered_from"]["app_hash"], hex32(&certified.app_hash), "{network}");
    assert_eq!(network["recovered_from"]["day"].as_u64(), Some(later), "{network}");
    // Two days ahead of a chain that had caught up with its day pauses one
    // day (`cal_now − cal_prev − 1`); a run that straddles a UTC midnight
    // moves the figures by the day it crossed.
    let paused = resumed_day - halt - 1;
    assert_eq!(
        network["pauses"],
        serde_json::json!([{ "from_epoch": certified.state.epoch + 1, "days": paused }]),
        "{network}"
    );
    if resumed_day == later {
        assert_eq!(paused, later - halt - 1, "the days between the halt and the recovery's day are paused: {network}");
    }
    let crossed = epoch_at(now_secs() + skew) - resumed_day;
    assert_eq!(
        network["epoch"].as_u64(),
        Some(certified.state.epoch + 1 + crossed),
        "the day after its last: {network}"
    );
    let rows = get_json(&client, NEW_CLIENT, "/contracts").await;
    let rows = rows.as_array().cloned().unwrap_or_default();
    assert_eq!(rows.len(), 1, "the old chain's one row: {rows:?}");
    assert_eq!(rows[0]["status"].as_str(), Some("active"), "{rows:?}");
    let voting = format!("validator 3 votes with consensus key {}", hex32(&key3));
    assert!(node_log(&new, 2).contains(&voting), "member 3's new host votes: {}", node_log(&new, 2));

    // (i) A signature does not replay across the two ledgers: a Sale signed
    // for the new chain commits, the same one signed for the old is refused.
    let epoch = network["epoch"].as_u64().expect("an epoch");
    let fresh = sale(NEW_CHAIN, 2, epoch + MAX_TX_LIFETIME_EPOCHS);
    let queued = post_tx(&client, NEW_CLIENT, &fresh).await;
    assert_eq!(queued["queued"].as_bool(), Some(true), "the new chain refused its own signed Sale: {queued}");
    let hash = hex32(&fresh.hash().expect("a hash"));
    assert_eq!(
        await_committed(&client, NEW_CLIENT, NEW_CHAIN, &hash).await.as_deref(),
        Some("ok"),
        "the recovered chain never committed a new obligation"
    );
    let replayed = post_tx(&client, NEW_CLIENT, &sale(OLD_CHAIN, 2, epoch + MAX_TX_LIFETIME_EPOCHS)).await;
    assert_eq!(replayed["queued"].as_bool(), Some(false), "a signature for the old chain is not one here: {replayed}");

    drop(recovered);
    let _ = std::fs::remove_dir_all(&home);
}
