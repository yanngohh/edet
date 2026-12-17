//! **A payment between two ledgers, over real processes.**
//!
//! Two chains of one validator each, on loopback, each node configured with the
//! other's client URL (`[corridors]` in `config.toml`). Nothing between them
//! but the corridor: each ledger records the other's validator set, each node
//! reads the other's attested views and puts what it reads into transactions
//! (`corridor.rs`), and the ledgers verify the evidence again where they apply
//! it (`edet_state::corridor`).
//!
//! Walked end to end:
//!
//!   (a) both founders open the corridor by the two-thirds vote, recording the
//!       other chain's set as it serves it;
//!   (b) a member of A pays 100.00 to a member of B (the corridor row on B
//!       is paid in kind and then staked by that member's own send), and a
//!       second 100.00 to a key with no row on B: B's node opens the mirror,
//!       the key signs it through the pending pool, and the ledger seats it on
//!       the corridor row's reach; A's sends settle as mirrored;
//!   (c) a payment to a key nobody signs for and B's own payment to a key
//!       nobody signs for, three calendar days on (the clock of both nodes
//!       moved, `EDET_CLOCK_SKEW_SECS`): each ledger refuses the other's, each
//!       settles its own send as refunded, and the sender holds its 100.00 again;
//!   (d) the views each ledger serves are the shapes the state reads, read as
//!       the other chain's validator (the crossing is sealed: a send and a
//!       mirror are served to the partner's recorded validators and the
//!       payment's parties only, a settled send's record to its sender in its
//!       own list).
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_corridor
//!
//! Consensus ports 28400 (A) and 28401 (B), clients 7491 and 7492, metrics
//! 29996 and 29997, clear of every other engine harness.
#![cfg(feature = "malachite")]

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ed25519_dalek::{Signer as _, SigningKey};
use edet_kernel::constants::{CORRIDOR_WAIT_DAYS, MAX_TX_LIFETIME_EPOCHS};
use edet_node::block::{counter_nonce, hex32, pubkey_of, sign_tx, tx_digest, unhex32, SignedTx};
use edet_node::engine_context::EdetAddress;
use edet_node::engine_node::{EdetGenesis, EdetGenesisEntry, EdetGenesisSeedMember};
use edet_node::serve::sealed::open_with;
use edet_node::serve::{body_digest, viewer_auth_message, PendingSignReq};
use edet_state::tx::Tx;
use edet_state::types::{Key, Party, ProposalKind};
use serde_json::{json, Value};

mod common;
use common::{
    await_epoch_settled, await_health, heights, node_log, run_cli, run_cli_out, scratch, spawn_env, Budget, Cluster,
};

const CHAIN_A: &str = "edet-corridor-a";
const CHAIN_B: &str = "edet-corridor-b";
const CONSENSUS_A: usize = 28400;
const CONSENSUS_B: usize = 28401;
const CLIENT_A: u16 = 7491;
const CLIENT_B: u16 = 7492;
const METRICS_A: usize = 29996;
const METRICS_B: usize = 29997;
/// The term every chain here is founded with.
const TERM: u64 = 30;
/// Three calendar days ahead, the harness-only shift `malachite_clock.rs` uses.
const SKEW_SECS: u64 = CORRIDOR_WAIT_DAYS * 86_400;

/// A founder's MEMBER key: not `block::dev_secret`, which a real chain refuses.
fn member_secret(i: usize) -> [u8; 32] {
    let mut s = [0xB0u8; 32];
    s[0] = i as u8;
    s
}

fn member_key(i: usize) -> Key {
    pubkey_of(&member_secret(i))
}

fn public_hex(stdout: &str) -> String {
    stdout
        .lines()
        .map(str::trim)
        .find(|l| l.len() == 64 && l.chars().all(|c| c.is_ascii_hexdigit()))
        .expect("keygen prints the public half as a 64-hex line")
        .to_string()
}

/// One chain of the pair: its name, its home, its client port, and its one
/// validator's consensus secret, which the partner records.
struct Side {
    name: &'static str,
    dir: PathBuf,
    port: u16,
    consensus: [u8; 32],
}

impl Side {
    fn node_log(&self) -> String {
        node_log(&self.dir, 0)
    }

    fn start(&self, env: &[(&str, String)]) -> Cluster {
        let port = self.port.to_string();
        spawn_env(&self.dir, &[0], move |_| vec!["--client-port".into(), port.clone()], env)
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
}

/// Found one side: the genesis (one validator, two seed members, one ordinary
/// account), the home, and the `[corridors]` table naming the other side.
fn found(
    base: &Path,
    name: &'static str,
    consensus: usize,
    metrics: usize,
    port: u16,
    seal: f64,
    other: (&str, u16),
) -> Side {
    let dir = base.join(name);
    std::fs::create_dir_all(&dir).expect("a home");
    let key_file = base.join(format!("{name}.key.json"));
    let consensus_key =
        unhex32(&public_hex(&run_cli_out(&["malachite", "keygen", "--out", key_file.to_str().unwrap()])))
            .expect("64 hex");
    // Founder 0 validates and holds most of the seed (so it alone carries the
    // two-thirds class) and founder 1 seeds the rest. An ordinary account is
    // seated by a trade, never by the genesis: a row that holds nothing is
    // retired at the first boundary. A single validator is a harness chain, which `genesis init`
    // would refuse on a real chain id, so the file is written whole, and only
    // the debug node this harness runs founds it (a release build refuses it
    // at boot, `engine_node::genesis_state_for`).
    let validators = (0..2usize)
        .map(|i| EdetGenesisEntry {
            address: EdetAddress(i as u64),
            public_key: member_key(i),
            consensus_key: (i == 0).then_some(consensus_key),
            voting_power: u64::from(i == 0),
            consensus_proof: None,
        })
        .collect();
    let genesis = EdetGenesis {
        validators,
        seed_members: vec![
            EdetGenesisSeedMember { address: EdetAddress(0), seed: 8000.0 },
            EdetGenesisSeedMember { address: EdetAddress(1), seed: 2000.0 },
        ],
        chain_id: name.to_string(),
        root_salt: Some([consensus as u8; 32]),
        min_validators: Some(1),
        seal_amounts: Some(seal),
        term: None,
        allow_blocking_power: false,

        recovery: None,
    };
    let genesis_file = base.join(format!("{name}.genesis.json"));
    std::fs::write(&genesis_file, serde_json::to_string_pretty(&genesis).expect("json")).expect("genesis");
    let home = dir.join("0");
    run_cli(&[
        "malachite",
        "init",
        "--home",
        home.to_str().unwrap(),
        "--genesis",
        genesis_file.to_str().unwrap(),
        "--key",
        key_file.to_str().unwrap(),
        "--listen",
        &format!("/ip4/127.0.0.1/tcp/{consensus}"),
        "--metrics-port",
        &metrics.to_string(),
    ]);
    let config = home.join("config/config.toml");
    let mut text = std::fs::read_to_string(&config).expect("config.toml");
    text.push_str(&format!(
        "\n[corridors]\npoll_secs = 1\n\n[corridors.partners]\n\"{}\" = [\"http://127.0.0.1:{}\"]\n",
        other.0, other.1
    ));
    std::fs::write(&config, text).expect("config.toml with the corridor table");
    let key: edet_node::engine_node::EdetPrivateKeyFile =
        serde_json::from_str(&std::fs::read_to_string(&key_file).expect("the key file")).expect("a key file");
    Side { name, dir, port, consensus: key.secret }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("wall clock after the unix epoch")
        .as_secs()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn nonce() -> [u8; 16] {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    counter_nonce(N.fetch_add(1, Ordering::Relaxed))
}

async fn get(client: &reqwest::Client, side: &Side, path: &str) -> Value {
    let res = client
        .get(side.url(path))
        .send()
        .await
        .unwrap_or_else(|e| panic!("GET {path} on {}: {e}", side.name));
    res.json()
        .await
        .unwrap_or_else(|e| panic!("GET {path} on {} is not JSON: {e}", side.name))
}

/// A GET that may be a 404: `None` for one.
async fn get_opt(client: &reqwest::Client, side: &Side, path: &str) -> Option<Value> {
    let res = client.get(side.url(path)).send().await.ok()?;
    (res.status() == reqwest::StatusCode::OK).then_some(res)?.json().await.ok()
}

/// **A read signed with `secret`**, answered sealed to its key and opened:
/// the member form names the member id, the key form the key itself.
async fn signed_get(client: &reqwest::Client, side: &Side, path: &str, secret: [u8; 32], member: Option<u64>) -> Value {
    let sk = SigningKey::from_bytes(&secret);
    let ts = now_secs();
    let cred_nonce = hex(&nonce());
    let sig = sk.sign(&viewer_auth_message(side.name, "GET", path, &body_digest(b""), ts, &cred_nonce));
    let mut req = client.get(side.url(path));
    req = match member {
        Some(id) => req.header("x-edet-viewer", id.to_string()),
        None => req.header("x-edet-viewer-key", hex32(&sk.verifying_key().to_bytes())),
    };
    let res = req
        .header("x-edet-viewer-sig", hex(&sig.to_bytes()))
        .header("x-edet-viewer-ts", ts.to_string())
        .header("x-edet-viewer-nonce", cred_nonce)
        .send()
        .await
        .unwrap_or_else(|e| panic!("signed GET {path} on {}: {e}", side.name));
    let bytes = res.bytes().await.expect("a body");
    let plain = open_with(side.name, &bytes, &sk).unwrap_or_else(|e| {
        panic!("signed GET {path} on {} did not open ({e:?}): {}", side.name, String::from_utf8_lossy(&bytes))
    });
    serde_json::from_slice(&plain).expect("json inside")
}

/// Wait for `cond`, failing on the two sentences `common::Budget` names: the
/// node's height stopped moving (`stalled`), or it kept moving and the
/// condition never held (`slow`).
async fn until<F, Fut>(what: &str, sides: &[&Side], budget: Budget, mut cond: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let start = Instant::now();
    let mut best = vec![0u64; sides.len()];
    let mut moved: Option<Instant> = None;
    loop {
        if cond().await {
            return;
        }
        let now = Instant::now();
        for (slot, side) in sides.iter().enumerate() {
            let h = heights(&side.dir, &[0])[0];
            if h > best[slot] {
                best[slot] = h;
                moved = Some(now);
            }
        }
        let logs: String = sides
            .iter()
            .map(|s| {
                let log = s.node_log();
                let tail: Vec<&str> = log.lines().rev().take(25).collect();
                format!("--- {} ---\n{}\n", s.name, tail.into_iter().rev().collect::<Vec<_>>().join("\n"))
            })
            .collect();
        if let Some(m) = moved {
            assert!(now.duration_since(m) <= budget.stall, "{what}: stalled at heights {best:?}\n{logs}");
        }
        assert!(
            now.duration_since(start) <= budget.ceiling,
            "{what}: slow, still at heights {best:?} after {:?}\n{logs}",
            now.duration_since(start)
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// **What became of `hash` on `side`, as founder 0 reads it**: an outcome is told
/// to the ones who signed the transaction and to validators (`views::tx_outcome`),
/// and every chain here is founded with member 0 as its validator. A poll as the
/// transaction's first signer would need its member id, which is not its index
/// where the transaction seats it (a newcomer's key is no member before).
async fn outcome(client: &reqwest::Client, side: &Side, hash: &str) -> Value {
    signed_get(client, side, &format!("/tx/outcome/{hash}"), member_secret(0), Some(0)).await
}

/// Sign `tx` for `side` with the named founders, post it and wait for the
/// ledger's verdict: committed ok, or the code it was refused with.
async fn commit(client: &reqwest::Client, side: &Side, tx: Tx, signers: &[usize]) -> Result<(), String> {
    let epoch = get(client, side, "/network").await["epoch"].as_u64().expect("an epoch");
    let secrets: Vec<[u8; 32]> = signers.iter().map(|&i| member_secret(i)).collect();
    let stx: SignedTx = sign_tx(side.name, tx, nonce(), epoch + MAX_TX_LIFETIME_EPOCHS, &secrets).expect("a signed tx");
    let queued: Value = client
        .post(side.url("/tx"))
        .json(&stx)
        .send()
        .await
        .expect("POST /tx")
        .json()
        .await
        .expect("POST /tx returned JSON");
    if queued["queued"].as_bool() != Some(true) {
        return Err(format!("not queued: {queued}"));
    }
    let hash = hex32(&stx.hash().expect("a hash"));
    let start = Instant::now();
    loop {
        let v = outcome(client, side, &hash).await;
        match v["status"].as_str() {
            Some("ok") => return Ok(()),
            Some("rejected") => return Err(format!("rejected: {}", v["code"])),
            _ => {}
        }
        assert!(start.elapsed() < Duration::from_secs(90), "{} never committed {hash}: {v}", side.name);
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// The one entry of `awaiting_me` the node opened for the partner's send `n`.
fn corridor_entry(queue: &Value, partner: &str, n: u64) -> Option<Value> {
    queue["awaiting_me"].as_array()?.iter().find_map(|e| {
        (e["corridor"]["partner"] == partner && e["corridor"]["n"].as_u64() == Some(n)).then(|| e.clone())
    })
}

/// Sign a pending entry as `secret` through `/pending/sign`, as a wallet does:
/// the digest is computed from the entry's own fields.
async fn sign_entry(client: &reqwest::Client, side: &Side, entry: &Value, secret: [u8; 32]) -> Value {
    let tx: Tx = serde_json::from_value(entry["tx"].clone()).expect("a transaction");
    let nonce: [u8; 16] = serde_json::from_value(entry["nonce"].clone()).expect("a nonce");
    let not_after_epoch = entry["not_after_epoch"].as_u64().expect("a window");
    let required: Vec<Party> = serde_json::from_value(entry["required"].clone()).expect("required parties");
    let sk = SigningKey::from_bytes(&secret);
    let digest = tx_digest(side.name, &tx, &nonce, not_after_epoch).expect("a digest");
    let req = PendingSignReq {
        tx,
        nonce,
        not_after_epoch,
        required,
        min_sigs: 1,
        signer: sk.verifying_key().to_bytes(),
        signature: sk.sign(&digest).to_bytes().to_vec(),
        invite: None,
    };
    client
        .post(side.url("/pending/sign"))
        .json(&req)
        .send()
        .await
        .expect("POST /pending/sign")
        .json()
        .await
        .expect("an answer")
}

/// A member's debt, as the node serves it.
async fn debt_of(client: &reqwest::Client, side: &Side, id: u64) -> f64 {
    get(client, side, &format!("/member/{id}")).await["debt"]
        .as_f64()
        .expect("a debt")
}

/// The corridor's row of `/corridors` for `partner`.
async fn corridor_of(client: &reqwest::Client, side: &Side, partner: &str) -> Value {
    get(client, side, "/corridors")
        .await
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["partner"] == partner).cloned())
        .unwrap_or(Value::Null)
}

/// **`path` on `side` read as `reader`'s validator**, a key `side` records for
/// that corridor: answered in the clear, `None` for a 404.
async fn as_partner(client: &reqwest::Client, side: &Side, path: &str, reader: &Side) -> Option<Value> {
    let sk = SigningKey::from_bytes(&reader.consensus);
    let ts = now_secs();
    let cred_nonce = hex(&nonce());
    let sig = sk.sign(&viewer_auth_message(side.name, "GET", path, &body_digest(b""), ts, &cred_nonce));
    let res = client
        .get(side.url(path))
        .header("x-edet-viewer-key", hex32(&sk.verifying_key().to_bytes()))
        .header("x-edet-viewer-sig", hex(&sig.to_bytes()))
        .header("x-edet-viewer-ts", ts.to_string())
        .header("x-edet-viewer-nonce", cred_nonce)
        .send()
        .await
        .ok()?;
    if res.status() != reqwest::StatusCode::OK {
        return None;
    }
    assert!(res.headers().get("x-edet-sealed").is_none(), "{path}: a partner validator reads in the clear");
    res.json().await.ok()
}

/// `status` of this side's send `n` to `reader`'s chain, read as `reader`'s
/// validator, if the view serves one: `sent` while it is in flight, `lost`
/// once it is not (the partner handled it, or it was given up).
async fn send_status(client: &reqwest::Client, side: &Side, reader: &Side, n: u64) -> Option<String> {
    let v = as_partner(client, side, &format!("/corridor/{}/send/{n}", reader.name), reader).await?;
    v["status"].as_str().map(str::to_string)
}

/// **How member `member`'s send `n` to `partner` stands on `side`, as its
/// sender reads it**: the row of its own list (`/corridor/<P>/sends/<member>`,
/// sealed to its key), which carries the record of a settled send as of one
/// in flight.
async fn own_send(
    client: &reqwest::Client,
    side: &Side,
    partner: &str,
    member: u64,
    secret: [u8; 32],
    n: u64,
) -> Option<Value> {
    let list = signed_get(client, side, &format!("/corridor/{partner}/sends/{member}"), secret, Some(member)).await;
    list.as_array()?.iter().find(|s| s["n"].as_u64() == Some(n)).cloned()
}

/// The status of member `member`'s send `n`, as its sender reads it.
async fn own_status(
    client: &reqwest::Client,
    side: &Side,
    partner: &str,
    member: u64,
    secret: [u8; 32],
    n: u64,
) -> Option<String> {
    own_send(client, side, partner, member, secret, n).await?["status"]
        .as_str()
        .map(str::to_string)
}

/// Propose the corridor and assent, as the vote that opens it carries (founder
/// 0 holds more than two thirds of the seed).
async fn open_corridor(client: &reqwest::Client, side: &Side, other: &Side) {
    let set: Vec<(Key, u64)> = get(client, other, "/network/validators").await["validators"]
        .as_array()
        .expect("the partner's set")
        .iter()
        .map(|v| {
            (unhex32(v["consensus_key"].as_str().expect("a key")).expect("hex"), v["power"].as_u64().expect("power"))
        })
        .collect();
    let height = get(client, other, "/head").await["height"].as_u64().expect("a height");
    // The partner's unit, its `v_base` in its own minor units.
    let v_base = get(client, other, "/params").await["v_base"]
        .as_f64()
        .expect("the partner's v_base");
    let kind = ProposalKind::OpenCorridor {
        partner_chain_id: other.name.into(),
        partner_set: set,
        partner_height: height,
        partner_unit: edet_state::state::State::to_minor(v_base),
        forwarding: false,
    };
    commit(client, side, Tx::Propose { author: 0, kind }, &[0])
        .await
        .expect("the proposal commits");
    let proposals = get(client, side, "/proposals").await;
    let id = proposals["proposals"][0]["id"].as_u64().expect("the proposal's id");
    commit(client, side, Tx::Assent { member: 0, proposal: id }, &[0])
        .await
        .expect("the assent commits");
}

#[tokio::test]
async fn a_payment_crosses_a_corridor_by_evidence_and_a_refused_one_comes_back() {
    let base = scratch("malachite-corridor");
    std::fs::create_dir_all(&base).expect("scratch");
    // A reads open amounts, B seals them: the corridor row is read exact on
    // both, and the difference is the policy's one exception.
    let a = found(&base, CHAIN_A, CONSENSUS_A, METRICS_A, CLIENT_A, 0.0, (CHAIN_B, CLIENT_B));
    let b = found(&base, CHAIN_B, CONSENSUS_B, METRICS_B, CLIENT_B, 1.0, (CHAIN_A, CLIENT_A));
    let client = common::client();
    let (mut run_a, mut run_b) = (a.start(&[]), b.start(&[]));
    await_health(&client, &[CLIENT_A, CLIENT_B], Duration::from_secs(90)).await;
    for side in [&a, &b] {
        await_epoch_settled(&client, side.port, Duration::from_secs(120)).await;
    }
    let both = [&a, &b];

    // (a) The corridor, opened on each side by the two-thirds vote.
    open_corridor(&client, &a, &b).await;
    open_corridor(&client, &b, &a).await;
    for (side, partner) in [(&a, CHAIN_B), (&b, CHAIN_A)] {
        until("the corridor opens", &both, Budget::within(120), || async {
            corridor_of(&client, side, partner).await["status"] == "open"
        })
        .await;
    }
    let row_a = corridor_of(&client, &a, CHAIN_B).await["row"].as_u64().expect("A's row");
    let row_b = corridor_of(&client, &b, CHAIN_A).await["row"].as_u64().expect("B's row");
    let validators_b = get(&client, &b, "/network/validators").await;
    assert_eq!(
        corridor_of(&client, &a, CHAIN_B).await["fingerprint"],
        hex32(&edet_node::attest::set_fingerprint(
            &validators_b["validators"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| (unhex32(v["consensus_key"].as_str().unwrap()).unwrap(), v["power"].as_u64().unwrap()))
                .collect::<Vec<_>>()
        )),
        "A records the set B serves"
    );
    let row_view = get(&client, &b, &format!("/member/{row_b}")).await;
    assert_eq!(row_view["corridor"], CHAIN_A, "the row says which corridor it is: {row_view}");

    // A's account for key 2 earns standing: founder 0 lends to it, which seats
    // its row, and it repays, which is the one way a member comes to carry
    // cover.
    commit(
        &client,
        &a,
        Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Key(member_key(2)),
            amount: 1000.0,
            maturity_epochs: TERM,
            arb: None,
        },
        &[0, 2],
    )
    .await
    .expect("the loan commits");
    let m2 = signed_get(&client, &a, &format!("/whois/{}", hex32(&member_key(2))), member_secret(0), Some(0)).await
        ["member"]
        .as_u64()
        .expect("the loan seated a row for the key");
    commit(&client, &a, Tx::repayment(m2, 0, 1000.0), &[2, 0])
        .await
        .expect("the repayment commits");
    assert_eq!(debt_of(&client, &a, m2).await, 0.0, "member 2 owes nothing before it sends");

    // (b) The first payment: A's member 2 to B's member 1, whose key B already
    // knows. B's node opens the mirror for member 1; member 1 signs it.
    let send = |beneficiary: Key| Tx::CorridorSend {
        sender: m2,
        partner: CHAIN_B.into(),
        beneficiary,
        amount: 100.0,
        maturity_epochs: TERM,
        route: Vec::new(),
    };
    let a_status = |n: u64| own_status(&client, &a, CHAIN_B, m2, member_secret(2), n);
    commit(&client, &a, send(member_key(1)), &[2])
        .await
        .expect("the first send commits");
    assert_eq!(send_status(&client, &a, &b, 0).await.as_deref(), Some("sent"));
    until("B opens the mirror for member 1", &both, Budget::within(120), || async {
        let queue = signed_get(&client, &b, "/pending/1", member_secret(1), Some(1)).await;
        corridor_entry(&queue, CHAIN_A, 0).is_some()
    })
    .await;
    let queue = signed_get(&client, &b, "/pending/1", member_secret(1), Some(1)).await;
    let entry = corridor_entry(&queue, CHAIN_A, 0).expect("the entry");
    assert_eq!(entry["initiator"].as_u64(), Some(row_b), "the corridor row is the one that buys: {entry}");
    assert_eq!(entry["min_sigs"], 1);
    let answer = sign_entry(&client, &b, &entry, member_secret(1)).await;
    assert_eq!(answer["completed"], true, "{answer}");
    assert_eq!(answer["queued"], true, "{answer}");
    until("A's first send settles as mirrored", &both, Budget::within(120), || async {
        a_status(0).await.as_deref() == Some("mirrored")
    })
    .await;
    assert_eq!(send_status(&client, &a, &b, 0).await.as_deref(), Some("lost"), "no longer in flight on the line");
    assert_eq!(corridor_of(&client, &b, CHAIN_A).await["next_mirror"], 1);
    assert_eq!(
        get(&client, &b, &format!("/member/{row_b}")).await["debt"].as_f64(),
        Some(100.0),
        "B's corridor row owes member 1 what it was paid, read exact on a sealed chain"
    );

    // B's member 1 now pays the row down by sending the same 100.00 back
    // across: funded by netting the row's IOU, which stakes the row on member
    // 1 and gives the row the reach to seat a stranger. Its beneficiary is a
    // key nobody will sign for on A.
    let nobody_a = member_key(8);
    commit(
        &client,
        &b,
        Tx::CorridorSend {
            sender: 1,
            partner: CHAIN_A.into(),
            beneficiary: nobody_a,
            amount: 100.0,
            maturity_epochs: TERM,
            route: Vec::new(),
        },
        &[1],
    )
    .await
    .expect("member 1's send is funded by the netting");
    assert_eq!(get(&client, &b, &format!("/member/{row_b}")).await["debt"].as_f64(), Some(0.0));

    // The second payment, to a key with no row on B: the mirror seats it on
    // the row's reach. The key reads its own queue by key and signs.
    let key9 = member_secret(9);
    commit(&client, &a, send(member_key(9)), &[2])
        .await
        .expect("the second send commits");
    let path9 = format!("/pending/key/{}", hex32(&member_key(9)));
    until("B opens the mirror for the stranger", &both, Budget::within(120), || async {
        let queue = signed_get(&client, &b, &path9, key9, None).await;
        corridor_entry(&queue, CHAIN_A, 1).is_some()
    })
    .await;
    let queue = signed_get(&client, &b, &path9, key9, None).await;
    let entry = corridor_entry(&queue, CHAIN_A, 1).expect("the entry");
    assert_eq!(entry["required"], json!([{ "Key": member_key(9) }]), "{entry}");
    let seated_before = get(&client, &b, "/members").await.as_array().map_or(0, Vec::len);
    let answer = sign_entry(&client, &b, &entry, key9).await;
    assert_eq!((answer["completed"].clone(), answer["queued"].clone()), (json!(true), json!(true)), "{answer}");
    until("the stranger is paid on B and A's second send settles", &both, Budget::within(120), || async {
        a_status(1).await.as_deref() == Some("mirrored")
    })
    .await;
    assert_eq!(corridor_of(&client, &b, CHAIN_A).await["next_mirror"], 2);
    let seated_after = get(&client, &b, "/members").await.as_array().map_or(0, Vec::len);
    assert_eq!(seated_after, seated_before + 1, "the mirror seated the key");
    let whois = signed_get(&client, &b, &format!("/whois/{}", hex32(&member_key(9))), key9, None).await;
    let id9 = whois["member"].as_u64().expect("the key has a row now");
    let held = signed_get(&client, &b, &format!("/member/{id9}"), key9, None).await;
    // Paid in negative debt where the row's cover carries it, an IOU on the
    // row for what it does not: the two together are the 100.00.
    let iou: f64 = held["owed"]
        .as_array()
        .map_or(0.0, |rows| rows.iter().filter_map(|r| r["uncovered"].as_f64()).sum());
    let paid = held["balance"].as_f64().unwrap_or(0.0);
    assert_eq!(iou + paid, 100.0, "B's ledger shows the key paid 100.00 (negative debt or an IOU on the row): {held}");
    assert_eq!(
        get(&client, &b, &format!("/member/{row_b}")).await["debt"].as_f64(),
        Some(100.0),
        "the row owes the stranger what the partner sent"
    );
    assert_eq!(debt_of(&client, &a, m2).await, 200.0, "member 2 owes the community the cover of two sends");

    // (c) A third payment to a key nobody signs for. Its entry waits on B.
    let nobody_b = member_key(10);
    commit(&client, &a, send(nobody_b), &[2]).await.expect("the third send commits");
    assert_eq!(debt_of(&client, &a, m2).await, 300.0);
    let path10 = format!("/pending/key/{}", hex32(&nobody_b));
    until("B opens the mirror nobody will sign", &both, Budget::within(120), || async {
        let queue = signed_get(&client, &b, &path10, member_secret(10), None).await;
        corridor_entry(&queue, CHAIN_A, 2).is_some()
    })
    .await;
    until("A opens the mirror of B's send for a key nobody will sign", &both, Budget::within(120), || async {
        let queue =
            signed_get(&client, &a, &format!("/pending/key/{}", hex32(&nobody_a)), member_secret(8), None).await;
        corridor_entry(&queue, CHAIN_B, 0).is_some()
    })
    .await;
    assert_eq!(send_status(&client, &a, &b, 2).await.as_deref(), Some("sent"));

    // Both nodes restarted three calendar days ahead: the wait is over on
    // each ledger, and each refuses what the other sent.
    drop(run_a);
    drop(run_b);
    let skew = [("EDET_CLOCK_SKEW_SECS", SKEW_SECS.to_string())];
    run_a = a.start(&skew);
    run_b = b.start(&skew);
    // A fresh client: the pooled connections went with the processes.
    let client = common::client();
    await_health(&client, &[CLIENT_A, CLIENT_B], Duration::from_secs(90)).await;
    until("B refuses what nobody signed for", &both, Budget::within(180), || async {
        as_partner(&client, &b, &format!("/corridor/{CHAIN_A}/mirror/2"), &a)
            .await
            .is_some_and(|v| v["status"] == "refused")
    })
    .await;
    until("A refuses what nobody signed for", &both, Budget::within(180), || async {
        as_partner(&client, &a, &format!("/corridor/{CHAIN_B}/mirror/0"), &b)
            .await
            .is_some_and(|v| v["status"] == "refused")
    })
    .await;
    let b_status = |n: u64| own_status(&client, &b, CHAIN_A, 1, member_secret(1), n);
    let a_status = |n: u64| own_status(&client, &a, CHAIN_B, m2, member_secret(2), n);
    until("each ledger settles its own send as refunded", &both, Budget::within(180), || async {
        a_status(2).await.as_deref() == Some("refunded") && b_status(0).await.as_deref() == Some("refunded")
    })
    .await;
    assert_eq!(debt_of(&client, &a, m2).await, 200.0, "the refund paid the sender back what the third send cost it");

    // (d) The views, after all of it, on both ledgers.
    let on_a = corridor_of(&client, &a, CHAIN_B).await;
    let on_b = corridor_of(&client, &b, CHAIN_A).await;
    assert_eq!(on_a["row"].as_u64(), Some(row_a));
    assert_eq!(
        (
            on_a["status"].clone(),
            on_a["next_send"].clone(),
            on_a["next_mirror"].clone(),
            on_a["sends_in_flight"].clone()
        ),
        (json!("open"), json!(3), json!(1), json!(0)),
        "{on_a}"
    );
    assert_eq!(
        (
            on_b["status"].clone(),
            on_b["next_send"].clone(),
            on_b["next_mirror"].clone(),
            on_b["sends_in_flight"].clone()
        ),
        (json!("open"), json!(1), json!(3), json!(0)),
        "{on_b}"
    );
    for (side, partner, other) in [(&a, CHAIN_B, &b), (&b, CHAIN_A, &a)] {
        let row = corridor_of(&client, side, partner).await;
        let set = get(&client, other, "/network/validators").await;
        assert_eq!(set["chain_id"], other.name);
        let network = get(&client, other, "/network").await;
        assert_eq!(
            row["fingerprint"], network["validator_set_fingerprint"],
            "{} records the set {} serves",
            side.name, other.name
        );
    }
    // A settled send's record is its sender's, on its own list; on the line
    // the partner reads, a number no longer in flight names nobody.
    let first = own_send(&client, &a, CHAIN_B, m2, member_secret(2), 0).await.expect("listed");
    assert_eq!(
        first,
        json!({
            "n": 0, "status": "mirrored", "amount_minor": 10_000, "day": first["day"],
            "beneficiary": hex32(&member_key(1)), "route": [], "forwarded_from": null,
        })
    );
    let third = own_send(&client, &a, CHAIN_B, m2, member_secret(2), 2).await.expect("listed");
    assert_eq!((third["status"].clone(), third["beneficiary"].clone()), (json!("refunded"), json!(hex32(&nobody_b))));
    let line = as_partner(&client, &a, &format!("/corridor/{CHAIN_B}/send/0"), &b)
        .await
        .expect("served");
    assert_eq!(
        line,
        json!({
            "partner": CHAIN_B, "chain_id": CHAIN_A, "n": 0, "sender": 0, "beneficiary": "", "amount_minor": 0,
            "day": 0, "status": "lost", "route": [], "forwarded_from": null,
        })
    );
    assert_eq!(
        as_partner(&client, &b, &format!("/corridor/{CHAIN_A}/mirror/0"), &a)
            .await
            .expect("served"),
        json!({ "chain_id": CHAIN_B, "partner": CHAIN_A, "n": 0, "status": "mirrored" })
    );
    for (n, status) in [(2, "refused"), (3, "pending")] {
        let path = format!("/corridor/{CHAIN_A}/mirror/{n}");
        assert_eq!(as_partner(&client, &b, &path, &a).await.expect("served")["status"], status);
    }
    assert_eq!(a_status(1).await.as_deref(), Some("mirrored"));
    assert_eq!(b_status(0).await.as_deref(), Some("refunded"));
    assert!(get_opt(&client, &a, &format!("/corridor/{CHAIN_B}/send/0")).await.is_none(), "an anonymous read is a 404");
    assert!(
        as_partner(&client, &a, &format!("/corridor/{CHAIN_B}/send/3"), &b)
            .await
            .is_none(),
        "no such send is a 404"
    );
    assert_eq!(
        get(&client, &a, &format!("/member/{row_a}")).await["balance"].as_f64(),
        Some(200.0),
        "A's corridor row holds what two mirrored sends paid it"
    );

    drop(run_a);
    drop(run_b);
    let _ = std::fs::remove_dir_all(&base);
}
