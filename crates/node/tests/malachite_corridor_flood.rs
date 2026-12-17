//! **A flood across a corridor, over real processes: the window holds.**
//!
//! Two chains of one validator each, on loopback, A's node configured with
//! B's client URL and B's with A's (`[corridors]` in `config.toml`), the
//! corridor opened both ways by the two-thirds vote. A has `SENDERS` members
//! with standing and `SILENT_SENDERS` more; B has `LIVE` members whose
//! wallets sign every mirror offered them (the harness signs for them through
//! `/pending/sign`, as a wallet does) and `SILENT` members who never sign.
//!
//! Walked end to end:
//!
//!   (a) the first numbers of A's line are sends to B's silent members: nobody
//!       on B signs them, so each holds its own place in B's window;
//!   (b) `WAVES` waves of sends from every live sender to live beneficiaries,
//!       two a sender a wave, follow them: each wave is mirrored on B around
//!       the silent sends, out of the partner's order, and settled on A as
//!       mirrored a page of B's record at a time, B's watermark standing on
//!       the first silent number while `handled_ahead` counts every number
//!       behind it, and A's row holding what the waves paid it;
//!   (c) both nodes restarted `CORRIDOR_WAIT_DAYS` calendar days ahead
//!       (`EDET_CLOCK_SKEW_SECS`): B refuses the silent sends after their
//!       wait, a page at a time, the watermark passes the whole line, and A
//!       refunds the silent senders.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_corridor_flood
//!
//! Consensus ports 28420 (A) and 28421 (B), clients 7497 and 7498, metrics
//! 29983 and 29984, clear of every other engine harness.
#![cfg(feature = "malachite")]

use std::collections::HashSet;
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
use serde_json::Value;

mod common;
use common::{
    await_epoch_settled, await_health, heights, node_log, run_cli, run_cli_out, scratch, spawn_env, Budget, Cluster,
};

const CHAIN_A: &str = "edet-flood-a";
const CHAIN_B: &str = "edet-flood-b";
const CONSENSUS_A: usize = 28420;
const CONSENSUS_B: usize = 28421;
const CLIENT_A: u16 = 7497;
const CLIENT_B: u16 = 7498;
const METRICS_A: usize = 29983;
const METRICS_B: usize = 29984;
/// The term every chain here is founded with.
const TERM: u64 = 30;
/// Three calendar days ahead, the harness-only shift `malachite_clock.rs` uses.
const SKEW_SECS: u64 = CORRIDOR_WAIT_DAYS * 86_400;
/// Members of A that pay across, two sends in flight each a wave.
const SENDERS: usize = 24;
/// Members of A whose one send each goes to a silent member of B.
const SILENT_SENDERS: usize = 4;
/// Members of B whose wallets sign, and members of B who never do.
const LIVE: usize = 24;
const SILENT: usize = 4;
const WAVES: usize = 3;
/// What every send pays across.
const AMOUNT: f64 = 10.0;
/// What founder 0 lends each member and is repaid: the member's standing.
const STANDING: f64 = 300.0;

/// A founder's MEMBER key: not `block::dev_secret`, which a real chain refuses.
fn member_secret(i: usize) -> [u8; 32] {
    let mut s = [0xB0u8; 32];
    s[0] = i as u8;
    s
}

fn member_key(i: usize) -> Key {
    pubkey_of(&member_secret(i))
}

/// The member key of the `i`th member of a group (`tag`), seated by a trade.
fn extra_secret(tag: u8, i: usize) -> [u8; 32] {
    let mut s = [0xC0u8; 32];
    s[0] = tag;
    s[1] = i as u8;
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

/// Found one side: the genesis (one validator, two seed members), the home,
/// and the `[corridors]` table naming the other side.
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
    // two-thirds class, and its stakes carry the standing of every member
    // seated below) and founder 1 seeds the rest.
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

/// A GET, retried while the source's read budget is spent: the harness, A's
/// service and B's service all read over loopback from one address.
async fn get_res(client: &reqwest::Client, url: &str) -> reqwest::Response {
    for _ in 0..60 {
        let res = client.get(url).send().await.unwrap_or_else(|e| panic!("GET {url}: {e}"));
        if res.status() != reqwest::StatusCode::TOO_MANY_REQUESTS {
            return res;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("GET {url}: the read budget never had room");
}

async fn get(client: &reqwest::Client, side: &Side, path: &str) -> Value {
    get_res(client, &side.url(path))
        .await
        .json()
        .await
        .unwrap_or_else(|e| panic!("GET {path} on {} is not JSON: {e}", side.name))
}

/// A POST of `body`, retried while the source's budget is spent.
async fn post_json<T: serde::Serialize>(client: &reqwest::Client, url: &str, body: &T) -> Value {
    for _ in 0..60 {
        let res = client
            .post(url)
            .json(body)
            .send()
            .await
            .unwrap_or_else(|e| panic!("POST {url}: {e}"));
        if res.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        }
        return res.json().await.unwrap_or_else(|e| panic!("POST {url} returned no JSON: {e}"));
    }
    panic!("POST {url}: the budget never had room");
}

/// A read of `path` signed with `secret` (by member id where one is named,
/// by the key otherwise), retried while the budget is spent.
async fn send_signed(
    client: &reqwest::Client,
    side: &Side,
    path: &str,
    sk: &SigningKey,
    member: Option<u64>,
) -> reqwest::Response {
    for _ in 0..60 {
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
        if res.status() != reqwest::StatusCode::TOO_MANY_REQUESTS {
            return res;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("signed GET {path} on {}: the budget never had room", side.name);
}

/// **A read signed with `secret`**, answered sealed to its key and opened.
async fn signed_get(client: &reqwest::Client, side: &Side, path: &str, secret: [u8; 32], member: Option<u64>) -> Value {
    let sk = SigningKey::from_bytes(&secret);
    let res = send_signed(client, side, path, &sk, member).await;
    assert_eq!(res.status(), reqwest::StatusCode::OK, "signed GET {path} on {}", side.name);
    let bytes = res.bytes().await.expect("a body");
    let plain = open_with(side.name, &bytes, &sk).unwrap_or_else(|e| {
        panic!("signed GET {path} on {} did not open ({e:?}): {}", side.name, String::from_utf8_lossy(&bytes))
    });
    serde_json::from_slice(&plain).expect("json inside")
}

/// **`path` on `side` read as `reader`'s validator**: answered in the clear,
/// `None` for a 404.
async fn as_partner(client: &reqwest::Client, side: &Side, path: &str, reader: &Side) -> Option<Value> {
    let sk = SigningKey::from_bytes(&reader.consensus);
    let res = send_signed(client, side, path, &sk, None).await;
    if res.status() != reqwest::StatusCode::OK {
        assert_eq!(res.status(), reqwest::StatusCode::NOT_FOUND, "{path}: refused as absent, never otherwise");
        return None;
    }
    assert!(res.headers().get("x-edet-sealed").is_none(), "{path}: a partner validator reads in the clear");
    res.json().await.ok()
}

/// `status` of `side`'s send `n` across the corridor to `reader`, read as
/// `reader`'s validator: `sent` while it is in flight, `lost` once it is not.
async fn send_status(client: &reqwest::Client, side: &Side, reader: &Side, n: u64) -> Option<String> {
    let v = as_partner(client, side, &format!("/corridor/{}/send/{n}", reader.name), reader).await?;
    v["status"].as_str().map(str::to_string)
}

/// The corridor's row of `/corridors` for `partner`.
async fn corridor_of(client: &reqwest::Client, side: &Side, partner: &str) -> Value {
    get(client, side, "/corridors")
        .await
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["partner"] == partner).cloned())
        .unwrap_or(Value::Null)
}

async fn debt_of(client: &reqwest::Client, side: &Side, id: u64) -> f64 {
    get(client, side, &format!("/member/{id}")).await["debt"]
        .as_f64()
        .expect("a debt")
}

/// Wait for `cond`, failing on the two sentences `common::Budget` names: the
/// node's height stopped moving (`stalled`), or it kept moving and the
/// condition never held (`slow`). `each` runs before every check: what the
/// harness does for B's wallets meanwhile.
async fn until<F, Fut, E, EFut>(what: &str, sides: &[&Side], budget: Budget, mut each: E, mut cond: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
    E: FnMut() -> EFut,
    EFut: Future<Output = ()>,
{
    let start = Instant::now();
    let mut best = vec![0u64; sides.len()];
    let mut moved: Option<Instant> = None;
    loop {
        each().await;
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
        tokio::time::sleep(Duration::from_millis(700)).await;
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

/// Sign every transaction with its secrets, post them all to `side`, and
/// wait for each to commit: a wave at once, not one at a time.
async fn commit_all(client: &reqwest::Client, side: &Side, txs: Vec<(Tx, Vec<[u8; 32]>)>) {
    let epoch = get(client, side, "/network").await["epoch"].as_u64().expect("an epoch");
    let mut hashes = Vec::with_capacity(txs.len());
    for (tx, secrets) in txs {
        let stx: SignedTx =
            sign_tx(side.name, tx, nonce(), epoch + MAX_TX_LIFETIME_EPOCHS, &secrets).expect("a signed tx");
        let queued = post_json(client, &side.url("/tx"), &stx).await;
        assert_eq!(queued["queued"].as_bool(), Some(true), "{}: not queued: {queued}", side.name);
        hashes.push(hex32(&stx.hash().expect("a hash")));
    }
    let start = Instant::now();
    for hash in hashes {
        loop {
            let v = outcome(client, side, &hash).await;
            match v["status"].as_str() {
                Some("ok") => break,
                Some("rejected") => panic!("{} rejected {hash}: {v}", side.name),
                _ => {}
            }
            assert!(start.elapsed() < Duration::from_secs(180), "{} never committed {hash}: {v}", side.name);
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }
}

async fn commit(client: &reqwest::Client, side: &Side, tx: Tx, signers: &[usize]) {
    let secrets: Vec<[u8; 32]> = signers.iter().map(|&i| member_secret(i)).collect();
    commit_all(client, side, vec![(tx, secrets)]).await;
}

/// Propose the corridor and assent, as the vote that opens it carries (founder
/// 0 holds more than two thirds of the seed).
async fn open_corridor(client: &reqwest::Client, side: &Side, other: &Side) {
    let set: Vec<(Key, u64)> = get(client, other, "/network/validators").await["validators"]
        .as_array()
        .expect("the set")
        .iter()
        .map(|v| {
            (unhex32(v["consensus_key"].as_str().expect("a key")).expect("hex"), v["power"].as_u64().expect("power"))
        })
        .collect();
    let height = get(client, other, "/head").await["height"].as_u64().expect("a height");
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
    commit(client, side, Tx::Propose { author: 0, kind }, &[0]).await;
    let proposals = get(client, side, "/proposals").await;
    let id = proposals["proposals"][0]["id"].as_u64().expect("the proposal's id");
    commit(client, side, Tx::Assent { member: 0, proposal: id }, &[0]).await;
}

/// **Seat `secrets` as members of `side` with standing**: founder 0 sells
/// `STANDING` to each key, which seats its row, and each repays, the one way a
/// member comes to carry cover. The member ids, in the keys' order.
async fn seat_with_standing(client: &reqwest::Client, side: &Side, secrets: &[[u8; 32]]) -> Vec<u64> {
    let sales = secrets
        .iter()
        .map(|s| {
            let tx = Tx::Sale {
                seller: Party::Member(0),
                buyer: Party::Key(pubkey_of(s)),
                amount: STANDING,
                maturity_epochs: TERM,
                arb: None,
            };
            (tx, vec![member_secret(0), *s])
        })
        .collect();
    commit_all(client, side, sales).await;
    let mut ids = Vec::with_capacity(secrets.len());
    for s in secrets {
        let path = format!("/whois/{}", hex32(&pubkey_of(s)));
        let who = signed_get(client, side, &path, member_secret(0), Some(0)).await;
        ids.push(who["member"].as_u64().expect("the sale seated a row for the key"));
    }
    let repayments = ids
        .iter()
        .zip(secrets)
        .map(|(&m, s)| (Tx::repayment(m, 0, STANDING), vec![*s, member_secret(0)]))
        .collect();
    commit_all(client, side, repayments).await;
    for &m in &ids {
        assert_eq!(debt_of(client, side, m).await, 0.0, "{}: member {m} owes nothing before it sends", side.name);
    }
    ids
}

/// Sign a pending entry as `secret` through `/pending/sign`, as a wallet does.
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
    post_json(client, &side.url("/pending/sign"), &req).await
}

/// **B's live wallets**: each reads its own queue and signs every mirror of a
/// send from A the node opened for it, once (by digest). How many it signed.
async fn sign_offered(
    client: &reqwest::Client,
    b: &Side,
    live: &[(u64, [u8; 32])],
    signed: &mut HashSet<String>,
) -> usize {
    let mut count = 0;
    for &(id, secret) in live {
        let queue = signed_get(client, b, &format!("/pending/{id}"), secret, Some(id)).await;
        let Some(entries) = queue["awaiting_me"].as_array() else { continue };
        for e in entries {
            if e["corridor"]["partner"] != CHAIN_A {
                continue;
            }
            let digest = e["digest"].as_str().unwrap_or_default().to_string();
            if !signed.insert(digest) {
                continue;
            }
            let answer = sign_entry(client, b, e, secret).await;
            assert_eq!(answer["queued"].as_bool(), Some(true), "member {id} of B signs: {answer}");
            count += 1;
        }
    }
    count
}

#[tokio::test]
async fn a_flood_crosses_a_corridor_around_the_sends_nobody_signs() {
    let base = scratch("malachite-corridor-flood");
    std::fs::create_dir_all(&base).expect("scratch");
    // A reads open amounts, B seals them: the corridor row is read exact on
    // both, and what a member of A owes is read in the clear.
    let a = found(&base, CHAIN_A, CONSENSUS_A, METRICS_A, CLIENT_A, 0.0, (CHAIN_B, CLIENT_B));
    let b = found(&base, CHAIN_B, CONSENSUS_B, METRICS_B, CLIENT_B, 1.0, (CHAIN_A, CLIENT_A));
    let client = common::client();
    let (mut run_a, mut run_b) = (a.start(&[]), b.start(&[]));
    await_health(&client, &[CLIENT_A, CLIENT_B], Duration::from_secs(90)).await;
    for side in [&a, &b] {
        await_epoch_settled(&client, side.port, Duration::from_secs(120)).await;
    }
    let both = [&a, &b];
    let quiet = || async {};

    // The corridor, opened on each side by the two-thirds vote.
    open_corridor(&client, &a, &b).await;
    open_corridor(&client, &b, &a).await;
    for (side, partner) in [(&a, CHAIN_B), (&b, CHAIN_A)] {
        until("the corridor opens", &both, Budget::within(120), quiet, || async {
            corridor_of(&client, side, partner).await["status"] == "open"
        })
        .await;
    }
    let row_a = corridor_of(&client, &a, CHAIN_B).await["row"].as_u64().expect("A's row");

    // The members: senders and silent senders on A, live and silent
    // beneficiaries on B, each seated with standing.
    let sender_secrets: Vec<[u8; 32]> = (0..SENDERS).map(|i| extra_secret(1, i)).collect();
    let silent_sender_secrets: Vec<[u8; 32]> = (0..SILENT_SENDERS).map(|i| extra_secret(2, i)).collect();
    let live_secrets: Vec<[u8; 32]> = (0..LIVE).map(|i| extra_secret(3, i)).collect();
    let silent_secrets: Vec<[u8; 32]> = (0..SILENT).map(|i| extra_secret(4, i)).collect();
    let on_a: Vec<[u8; 32]> = sender_secrets.iter().chain(&silent_sender_secrets).copied().collect();
    let on_b: Vec<[u8; 32]> = live_secrets.iter().chain(&silent_secrets).copied().collect();
    let ids_a = seat_with_standing(&client, &a, &on_a).await;
    let ids_b = seat_with_standing(&client, &b, &on_b).await;
    let (senders, silent_senders) = ids_a.split_at(SENDERS);
    let (live_ids, _silent_ids) = ids_b.split_at(LIVE);
    let live: Vec<(u64, [u8; 32])> = live_ids.iter().copied().zip(live_secrets.iter().copied()).collect();
    let send = |sender: u64, beneficiary: &[u8; 32]| Tx::CorridorSend {
        sender,
        partner: CHAIN_B.into(),
        beneficiary: pubkey_of(beneficiary),
        amount: AMOUNT,
        maturity_epochs: TERM,
        route: Vec::new(),
    };

    // (a) The first numbers of the line: sends nobody on B will sign for.
    let silent_sends: Vec<(Tx, Vec<[u8; 32]>)> = (0..SILENT)
        .map(|j| (send(silent_senders[j], &silent_secrets[j]), vec![silent_sender_secrets[j]]))
        .collect();
    commit_all(&client, &a, silent_sends).await;
    for n in 0..SILENT as u64 {
        assert_eq!(send_status(&client, &a, &b, n).await.as_deref(), Some("sent"));
    }
    let silent = SILENT as u64;
    let wave_size = (SENDERS * 2) as u64;

    // (b) The waves, each mirrored on B around the silent sends and settled
    // on A while B's watermark stands on the first silent number.
    // What B's wallets signed, by digest, so an entry is signed once; a
    // tokio lock, taken inside the wait's step and nowhere else.
    let signed: tokio::sync::Mutex<HashSet<String>> = tokio::sync::Mutex::new(HashSet::new());
    for wave in 0..WAVES {
        let sends: Vec<(Tx, Vec<[u8; 32]>)> = (0..SENDERS)
            .flat_map(|i| {
                (0..2).map(move |k| {
                    let to = (i + 2 * wave + 5 * k) % LIVE;
                    (i, to)
                })
            })
            .map(|(i, to)| (send(senders[i], &live_secrets[to]), vec![sender_secrets[i]]))
            .collect();
        commit_all(&client, &a, sends).await;
        let what = format!("wave {wave} is mirrored around the silent sends and settled");
        until(
            &what,
            &both,
            Budget::within(300),
            || async {
                let mut signed = signed.lock().await;
                sign_offered(&client, &b, &live, &mut signed).await;
            },
            || async { corridor_of(&client, &a, CHAIN_B).await["sends_in_flight"].as_u64() == Some(silent) },
        )
        .await;
        let on_b = corridor_of(&client, &b, CHAIN_A).await;
        assert_eq!(on_b["next_mirror"].as_u64(), Some(0), "the watermark stands on the first silent send: {on_b}");
        assert_eq!(
            on_b["handled_ahead"].as_u64(),
            Some(wave_size * (wave as u64 + 1)),
            "every send of the waves is handled ahead of it: {on_b}"
        );
    }
    let total = silent + wave_size * WAVES as u64;
    assert_eq!(corridor_of(&client, &a, CHAIN_B).await["next_send"].as_u64(), Some(total));
    assert_eq!(signed.lock().await.len() as u64, wave_size * WAVES as u64, "every live mirror was signed once");
    assert_eq!(send_status(&client, &a, &b, 0).await.as_deref(), Some("sent"), "the silent send waits");
    // Every send of the waves settled, its record on its sender's own list,
    // and the line names nobody for it.
    for i in [0, SENDERS - 1] {
        let path = format!("/corridor/{CHAIN_B}/sends/{}", senders[i]);
        let list = signed_get(&client, &a, &path, sender_secrets[i], Some(senders[i])).await;
        let statuses: Vec<&str> = list
            .as_array()
            .expect("a list")
            .iter()
            .filter_map(|s| s["status"].as_str())
            .collect();
        assert_eq!(statuses, vec!["mirrored"; 2 * WAVES], "sender {i}'s sends: {list}");
    }
    for n in [silent, total - 1] {
        assert_eq!(send_status(&client, &a, &b, n).await.as_deref(), Some("lost"), "settled, off the line: {n}");
    }
    for (n, status) in [(0, "pending"), (silent, "mirrored"), (total - 1, "mirrored"), (total, "pending")] {
        let path = format!("/corridor/{CHAIN_A}/mirror/{n}");
        assert_eq!(as_partner(&client, &b, &path, &a).await.expect("served")["status"], status, "number {n}");
    }
    let paid = AMOUNT * total as f64;
    assert_eq!(
        get(&client, &a, &format!("/member/{row_a}")).await["balance"].as_f64(),
        Some(paid),
        "A's corridor row holds what every send paid it"
    );
    for &m in silent_senders {
        assert_eq!(debt_of(&client, &a, m).await, AMOUNT, "a silent sender owes the community its send's cover");
    }

    // (c) Both nodes restarted three calendar days ahead: the wait of every
    // silent send is over, each is refused on its own, the watermark passes
    // the whole line, and A refunds the silent senders.
    drop(run_a);
    drop(run_b);
    let skew = [("EDET_CLOCK_SKEW_SECS", SKEW_SECS.to_string())];
    run_a = a.start(&skew);
    run_b = b.start(&skew);
    let client = common::client();
    await_health(&client, &[CLIENT_A, CLIENT_B], Duration::from_secs(90)).await;
    until(
        "B refuses the silent sends and the watermark passes the line",
        &both,
        Budget::within(240),
        quiet,
        || async {
            let on_b = corridor_of(&client, &b, CHAIN_A).await;
            on_b["next_mirror"].as_u64() == Some(total) && on_b["handled_ahead"].as_u64() == Some(0)
        },
    )
    .await;
    until("A refunds the silent senders", &both, Budget::within(240), quiet, || async {
        corridor_of(&client, &a, CHAIN_B).await["sends_in_flight"].as_u64() == Some(0)
    })
    .await;
    for (j, (&sender, &secret)) in silent_senders.iter().zip(&silent_sender_secrets).enumerate() {
        let list = signed_get(&client, &a, &format!("/corridor/{CHAIN_B}/sends/{sender}"), secret, Some(sender)).await;
        let statuses: Vec<&str> = list
            .as_array()
            .expect("a list")
            .iter()
            .filter_map(|s| s["status"].as_str())
            .collect();
        assert_eq!(statuses, ["refunded"], "silent sender {j}'s one send: {list}");
    }
    for n in 0..silent {
        let path = format!("/corridor/{CHAIN_A}/mirror/{n}");
        assert_eq!(as_partner(&client, &b, &path, &a).await.expect("served")["status"], "refused", "number {n}");
    }
    for &m in silent_senders {
        assert_eq!(debt_of(&client, &a, m).await, 0.0, "the refund paid the silent sender back");
    }
    assert_eq!(
        get(&client, &a, &format!("/member/{row_a}")).await["balance"].as_f64(),
        Some(paid - AMOUNT * silent as f64),
        "A's row holds what the mirrored sends paid it and no more"
    );
    assert_eq!(
        get(&client, &b, "/network").await["protocol"].as_u64(),
        Some(u64::from(edet_state::codec::PROTOCOL_VERSION))
    );

    drop(run_a);
    drop(run_b);
    let _ = std::fs::remove_dir_all(&base);
}
