//! **A payment across two corridors, over real processes: a hub forwards.**
//!
//! Three chains of one validator each, on loopback: A and C each joined to
//! B, and B a HUB, its corridor to C opened with the forwarding dial on. Each
//! node is configured with its partners' client URLs (`[corridors]` in
//! `config.toml`); nothing joins A and C but B.
//!
//! Walked end to end:
//!
//!   (a) a member of A pays a member of C with the route `[C]`: B's node
//!       reads A's send, sees the route go on and FORWARDS it (no mirror
//!       entry on B), B's inbound row buying from its outbound row and B
//!       recording a send of its own toward C that names A's number; C's
//!       node offers the mirror to the beneficiary, who signs; C's record
//!       says mirrored, B settles its onward send on reading it, B's word on
//!       A's number turns mirrored, and A settles its send as mirrored;
//!   (b) a payment to a key nobody on C signs for, forwarded the same way:
//!       three calendar days on (`EDET_CLOCK_SKEW_SECS` on every node) C
//!       refuses it, B settles its onward send refunded (its outbound row
//!       pays its inbound row back), B's word on A's number turns refused,
//!       and A refunds the sender;
//!   (c) a payment routed to a chain B holds no corridor to: B's node says
//!       it cannot carry it (`ET-COR-015`, said once), and B refuses it
//!       once its wait is over, and A refunds it;
//!   (d) the stale cap: a member of A whose two sends to silent members of B
//!       were taken while fresh is refused a third two calendar days on,
//!       when both are more than a day old (`ET-COR-012`);
//!   (e) three sends to one member of B, mirrored on B while A is down: A
//!       settles all three by one page of B's record, their statuses moving
//!       together.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_corridor_hop
//!
//! Consensus ports 28430 (A), 28431 (B) and 28432 (C), clients 7511–7513,
//! metrics 29980–29982, clear of every other engine harness.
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

const CHAIN_A: &str = "edet-hop-a";
const CHAIN_B: &str = "edet-hop-b";
const CHAIN_C: &str = "edet-hop-c";
const NOWHERE: &str = "edet-hop-nowhere";
const CONSENSUS: [usize; 3] = [28430, 28431, 28432];
const CLIENT: [u16; 3] = [7511, 7512, 7513];
const METRICS: [usize; 3] = [29980, 29981, 29982];
/// The term every chain here is founded with.
const TERM: u64 = 30;
/// Two calendar days ahead: past a day, short of the wait.
const STALE_SKEW_SECS: u64 = 2 * 86_400;
/// Three calendar days ahead, the harness-only shift `malachite_clock.rs` uses.
const WAIT_SKEW_SECS: u64 = CORRIDOR_WAIT_DAYS * 86_400;
/// What each payment carries.
const AMOUNT: f64 = 100.0;

/// A founder's MEMBER key: not `block::dev_secret`, which a real chain
/// refuses. The same secret is a key on every chain: founder 1 of C is the
/// beneficiary a member of A pays through B.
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

/// One chain of the three: its name, its home, its client port, and its one
/// validator's consensus secret, which its partners record.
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

/// Found one chain: the genesis (one validator, two seed members), the home,
/// and the `[corridors]` table naming its partners. Polled every two seconds:
/// three services read each other over one loopback address, and the read
/// budget a source holds is the node's to keep.
fn found(base: &Path, i: usize, name: &'static str, partners: &[(&str, u16)]) -> Side {
    let dir = base.join(name);
    std::fs::create_dir_all(&dir).expect("a home");
    let key_file = base.join(format!("{name}.key.json"));
    let consensus_key =
        unhex32(&public_hex(&run_cli_out(&["malachite", "keygen", "--out", key_file.to_str().unwrap()])))
            .expect("64 hex");
    // Founder 0 validates and holds most of the seed (so it alone carries the
    // two-thirds class) and founder 1 seeds the rest. A single validator is a
    // harness chain, which `genesis init` would refuse on a real chain id, so
    // the file is written whole, and only the debug node founds it (a release
    // build refuses it at boot, `engine_node::genesis_state_for`).
    let validators = (0..2usize)
        .map(|f| EdetGenesisEntry {
            address: EdetAddress(f as u64),
            public_key: member_key(f),
            consensus_key: (f == 0).then_some(consensus_key),
            voting_power: u64::from(f == 0),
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
        root_salt: Some([CONSENSUS[i] as u8; 32]),
        min_validators: Some(1),
        seal_amounts: Some(0.0),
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
        &format!("/ip4/127.0.0.1/tcp/{}", CONSENSUS[i]),
        "--metrics-port",
        &METRICS[i].to_string(),
    ]);
    let config = home.join("config/config.toml");
    let mut text = std::fs::read_to_string(&config).expect("config.toml");
    text.push_str("\n[corridors]\npoll_secs = 2\n\n[corridors.partners]\n");
    for (partner, port) in partners {
        text.push_str(&format!("\"{partner}\" = [\"http://127.0.0.1:{port}\"]\n"));
    }
    std::fs::write(&config, text).expect("config.toml with the corridor table");
    let key: edet_node::engine_node::EdetPrivateKeyFile =
        serde_json::from_str(&std::fs::read_to_string(&key_file).expect("the key file")).expect("a key file");
    Side { name, dir, port: CLIENT[i], consensus: key.secret }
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

/// A GET, retried while the source's read budget is spent: the harness and
/// the three services all read over loopback from one address.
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

/// A read of `path` signed with `sk` (by member id where one is named, by
/// the key otherwise), retried while the budget is spent.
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

/// **`path` on `side` read as `reader`'s validator**, a key `side` records for
/// that corridor: answered in the clear, `None` for a 404.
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

/// How `side` handled `reader`'s number `n` (`/corridor/<reader>/mirror/<n>`),
/// read as `reader`'s validator.
async fn handled(client: &reqwest::Client, side: &Side, reader: &Side, n: u64) -> Option<String> {
    let v = as_partner(client, side, &format!("/corridor/{}/mirror/{n}", reader.name), reader).await?;
    v["status"].as_str().map(str::to_string)
}

/// `side`'s row of `/corridors/<partner>`, `null` where it holds none.
async fn corridor_of(client: &reqwest::Client, side: &Side, partner: &str) -> Value {
    let res = get_res(client, &side.url(&format!("/corridors/{partner}"))).await;
    if res.status() != reqwest::StatusCode::OK {
        return Value::Null;
    }
    res.json().await.unwrap_or(Value::Null)
}

/// A member's (or a row's) figure as the node serves it, exact on these
/// chains, which seal nothing.
async fn member_figure(client: &reqwest::Client, side: &Side, id: u64, field: &str) -> f64 {
    get(client, side, &format!("/member/{id}")).await[field]
        .as_f64()
        .unwrap_or_else(|| panic!("member {id} on {} serves no {field}", side.name))
}

/// **Member `member`'s sends to `partner` on `side`, as its sender reads them**:
/// its own list (`/corridor/<P>/sends/<member>`, sealed to its key), the
/// record of each, in flight or settled.
async fn own_sends(client: &reqwest::Client, side: &Side, partner: &str, member: u64, secret: [u8; 32]) -> Vec<Value> {
    let list = signed_get(client, side, &format!("/corridor/{partner}/sends/{member}"), secret, Some(member)).await;
    list.as_array().cloned().unwrap_or_default()
}

/// The status of one of them, by its number.
async fn own_status(
    client: &reqwest::Client,
    side: &Side,
    partner: &str,
    member: u64,
    secret: [u8; 32],
    n: u64,
) -> Option<String> {
    own_sends(client, side, partner, member, secret)
        .await
        .into_iter()
        .find(|s| s["n"].as_u64() == Some(n))
        .and_then(|s| s["status"].as_str().map(str::to_string))
}

/// Wait for `cond`, failing on the two sentences `common::Budget` names: the
/// nodes' heights stopped moving (`stalled`), or they kept moving and the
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

/// Sign `tx` for `side` with `secrets`, post it and wait for the ledger's
/// verdict: committed ok, or the code it was refused with.
async fn commit_as(client: &reqwest::Client, side: &Side, tx: Tx, secrets: &[[u8; 32]]) -> Result<(), String> {
    let epoch = get(client, side, "/network").await["epoch"].as_u64().expect("an epoch");
    let stx: SignedTx = sign_tx(side.name, tx, nonce(), epoch + MAX_TX_LIFETIME_EPOCHS, secrets).expect("a signed tx");
    let queued = post_json(client, &side.url("/tx"), &stx).await;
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
        assert!(start.elapsed() < Duration::from_secs(120), "{} never committed {hash}: {v}", side.name);
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// `commit_as` signed by the named founders.
async fn commit(client: &reqwest::Client, side: &Side, tx: Tx, signers: &[usize]) -> Result<(), String> {
    let secrets: Vec<[u8; 32]> = signers.iter().map(|&i| member_secret(i)).collect();
    commit_as(client, side, tx, &secrets).await
}

/// Propose the corridor and assent, as the vote that opens it carries (founder
/// 0 holds more than two thirds of the seed), with the forwarding dial as
/// given.
async fn open_corridor(client: &reqwest::Client, side: &Side, other: &Side, forwarding: bool) {
    let set: Vec<(Key, u64)> = get(client, other, "/network/validators").await["validators"]
        .as_array()
        .expect("the partner's set")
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
        forwarding,
    };
    let before = get(client, side, "/proposals").await["proposals"]
        .as_array()
        .map_or(0, Vec::len);
    commit(client, side, Tx::Propose { author: 0, kind }, &[0])
        .await
        .expect("the proposal commits");
    let proposals = get(client, side, "/proposals").await;
    let id = proposals["proposals"]
        .as_array()
        .and_then(|all| all.iter().find(|p| p["kind"]["partner_chain_id"] == other.name))
        .and_then(|p| p["id"].as_u64())
        .unwrap_or_else(|| panic!("the proposal is listed ({before} before): {proposals}"));
    commit(client, side, Tx::Assent { member: 0, proposal: id }, &[0])
        .await
        .expect("the assent commits");
}

/// **Seat key `i` as a member of `side` with standing**: founder 0 lends to it,
/// which seats its row, and it repays, the one way a member comes to carry
/// cover. Its member id.
async fn seat_with_standing(client: &reqwest::Client, side: &Side, i: usize, amount: f64) -> u64 {
    commit(
        client,
        side,
        Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Key(member_key(i)),
            amount,
            maturity_epochs: TERM,
            arb: None,
        },
        &[0, i],
    )
    .await
    .expect("the loan commits");
    let id = signed_get(client, side, &format!("/whois/{}", hex32(&member_key(i))), member_secret(0), Some(0)).await
        ["member"]
        .as_u64()
        .expect("the loan seated a row for the key");
    commit(client, side, Tx::repayment(id, 0, amount), &[i, 0])
        .await
        .expect("the repayment commits");
    id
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
    post_json(client, &side.url("/pending/sign"), &req).await
}

/// Wait for `side`'s node to offer founder `member` the mirror of `partner`'s
/// send `n`, and sign it.
async fn mirror_signed(client: &reqwest::Client, sides: &[&Side], side: &Side, member: u64, partner: &str, n: u64) {
    let path = format!("/pending/{member}");
    let secret = member_secret(member as usize);
    until(
        &format!("{} offers member {member} the mirror of {partner}'s send {n}", side.name),
        sides,
        Budget::within(180),
        || async { corridor_entry(&signed_get(client, side, &path, secret, Some(member)).await, partner, n).is_some() },
    )
    .await;
    let queue = signed_get(client, side, &path, secret, Some(member)).await;
    let entry = corridor_entry(&queue, partner, n).expect("the entry");
    let answer = sign_entry(client, side, &entry, secret).await;
    assert_eq!((answer["completed"].clone(), answer["queued"].clone()), (json!(true), json!(true)), "{answer}");
}

/// Start the three chains with `env`, and wait until each serves.
async fn start_all(sides: &[&Side; 3], env: &[(&str, String)]) -> Vec<Cluster> {
    let runs: Vec<Cluster> = sides.iter().map(|s| s.start(env)).collect();
    await_health(&common::client(), &CLIENT, Duration::from_secs(90)).await;
    runs
}

#[tokio::test]
async fn a_hub_forwards_a_payment_across_two_corridors_and_a_refusal_comes_back_the_same_way() {
    let base = scratch("malachite-corridor-hop");
    std::fs::create_dir_all(&base).expect("scratch");
    let a = found(&base, 0, CHAIN_A, &[(CHAIN_B, CLIENT[1])]);
    let b = found(&base, 1, CHAIN_B, &[(CHAIN_A, CLIENT[0]), (CHAIN_C, CLIENT[2])]);
    let c = found(&base, 2, CHAIN_C, &[(CHAIN_B, CLIENT[1])]);
    let all = [&a, &b, &c];
    let mut runs = start_all(&all, &[]).await;
    let client = common::client();
    for side in all {
        await_epoch_settled(&client, side.port, Duration::from_secs(120)).await;
        let network = get(&client, side, "/network").await;
        assert_eq!(network["protocol"].as_u64(), Some(u64::from(edet_state::codec::PROTOCOL_VERSION)), "{network}");
    }

    // The corridors, by the two-thirds vote on each side: A and B, and B and
    // C, B's corridor to C with the forwarding dial on.
    open_corridor(&client, &a, &b, false).await;
    open_corridor(&client, &b, &a, false).await;
    open_corridor(&client, &b, &c, true).await;
    open_corridor(&client, &c, &b, false).await;
    for (side, partner) in [(&a, CHAIN_B), (&b, CHAIN_A), (&b, CHAIN_C), (&c, CHAIN_B)] {
        until("the corridors open", &all, Budget::within(120), || async {
            corridor_of(&client, side, partner).await["status"] == "open"
        })
        .await;
    }
    let to_c = corridor_of(&client, &b, CHAIN_C).await;
    assert_eq!(
        (to_c["forwarding"].clone(), corridor_of(&client, &b, CHAIN_A).await["forwarding"].clone()),
        (json!(true), json!(false))
    );
    let b_in = corridor_of(&client, &b, CHAIN_A).await["row"].as_u64().expect("B's row for A");
    let b_out = to_c["row"].as_u64().expect("B's row for C");
    let c_row = corridor_of(&client, &c, CHAIN_B).await["row"].as_u64().expect("C's row for B");

    // The members: on A, member 2 who pays through B and member 3 whose sends
    // go stale; on B, member 2, whose payment to A funds B's inbound row.
    let m2 = seat_with_standing(&client, &a, 2, 1000.0).await;
    let m3 = seat_with_standing(&client, &a, 3, 500.0).await;
    let bm = seat_with_standing(&client, &b, 2, 2000.0).await;

    // B's inbound row is funded: B's member pays 600.00 to A's founder 1, who
    // signs on A. The row was paid at once, and holds what it was paid.
    commit(
        &client,
        &b,
        Tx::CorridorSend {
            sender: bm,
            partner: CHAIN_A.into(),
            beneficiary: member_key(1),
            amount: 600.0,
            maturity_epochs: TERM,
            route: Vec::new(),
        },
        &[2],
    )
    .await
    .expect("B's member pays across to A");
    assert_eq!(member_figure(&client, &b, b_in, "balance").await, 600.0, "the inbound row holds what it was paid");
    mirror_signed(&client, &all, &a, 1, CHAIN_B, 0).await;
    until("B's funding send settles as mirrored", &all, Budget::within(180), || async {
        own_status(&client, &b, CHAIN_A, bm, member_secret(2), 0).await.as_deref() == Some("mirrored")
    })
    .await;

    let send = |sender: u64, beneficiary: Key, route: &[&str]| Tx::CorridorSend {
        sender,
        partner: CHAIN_B.into(),
        beneficiary,
        amount: AMOUNT,
        maturity_epochs: TERM,
        route: route.iter().map(|s| s.to_string()).collect(),
    };

    // (e) first, while B's inbound row holds enough for everything after it:
    // three sends to B's founder 1, offered on B, A taken down, signed and
    // mirrored on B while A is down.
    for _ in 0..3 {
        commit(&client, &a, send(m2, member_key(1), &[]), &[2])
            .await
            .expect("a send to B");
    }
    let offered = |n: u64| {
        let client = client.clone();
        let b = &b;
        async move {
            corridor_entry(&signed_get(&client, b, "/pending/1", member_secret(1), Some(1)).await, CHAIN_A, n).is_some()
        }
    };
    until("B offers its founder the three mirrors", &all, Budget::within(180), || async {
        offered(0).await && offered(1).await && offered(2).await
    })
    .await;
    drop(std::mem::replace(&mut runs[0], Cluster(Vec::new())));
    let queue = signed_get(&client, &b, "/pending/1", member_secret(1), Some(1)).await;
    for n in 0..3 {
        let entry = corridor_entry(&queue, CHAIN_A, n).expect("the entry");
        let answer = sign_entry(&client, &b, &entry, member_secret(1)).await;
        assert_eq!(answer["queued"], true, "{answer}");
    }
    until("B mirrors the three while A is down", &[&b, &c], Budget::within(120), || async {
        corridor_of(&client, &b, CHAIN_A).await["next_mirror"] == 3
    })
    .await;
    runs[0] = a.start(&[]);
    await_health(&client, &[CLIENT[0]], Duration::from_secs(90)).await;
    // The first read that finds any of them settled finds all three: one
    // page of B's record settled them in one transition.
    let together = std::sync::Mutex::new(Vec::<String>::new());
    until("A settles the three", &all, Budget::within(180), || async {
        let sends = own_sends(&client, &a, CHAIN_B, m2, member_secret(2)).await;
        let statuses: Vec<String> = sends.iter().filter_map(|s| s["status"].as_str().map(str::to_string)).collect();
        let moved = statuses.iter().any(|s| s != "sent");
        *together.lock().unwrap() = statuses;
        moved
    })
    .await;
    assert_eq!(*together.lock().unwrap(), ["mirrored", "mirrored", "mirrored"], "one page settled all three at once");
    assert_eq!(corridor_of(&client, &a, CHAIN_B).await["sends_in_flight"], 0);
    assert_eq!(member_figure(&client, &b, b_in, "balance").await, 300.0, "the mirrors were paid from the row");

    // (a) Member 2 of A pays founder 1 of C through B.
    let n_a = 3;
    commit(&client, &a, send(m2, member_key(1), &[CHAIN_C]), &[2])
        .await
        .expect("the routed send");
    until("B forwards A's send toward C", &all, Budget::within(180), || async {
        corridor_of(&client, &b, CHAIN_C).await["next_send"] == 1
    })
    .await;
    assert_eq!(handled(&client, &b, &a, n_a).await.as_deref(), Some("pending"), "forwarded: pending on C's word");
    let onward = as_partner(&client, &b, &format!("/corridor/{CHAIN_C}/send/0"), &c)
        .await
        .expect("B's onward send, read as C's validator");
    assert_eq!(
        onward,
        json!({
            "partner": CHAIN_C, "chain_id": CHAIN_B, "n": 0, "sender": b_in,
            "beneficiary": hex32(&member_key(1)), "amount_minor": 10_000, "day": onward["day"], "status": "sent",
            "route": [], "forwarded_from": { "partner": CHAIN_A, "n": n_a },
        }),
        "the inbound row sends, naming A's number"
    );
    assert!(
        corridor_entry(&signed_get(&client, &b, "/pending/1", member_secret(1), Some(1)).await, CHAIN_A, n_a).is_none(),
        "a routed send is no mirror entry on B"
    );
    assert_eq!(
        (member_figure(&client, &b, b_in, "balance").await, member_figure(&client, &b, b_out, "balance").await),
        (200.0, 100.0),
        "B's inbound row bought from its outbound row"
    );
    mirror_signed(&client, &all, &c, 1, CHAIN_B, 0).await;
    until("C mirrors, B settles, A settles", &all, Budget::within(240), || async {
        own_status(&client, &a, CHAIN_B, m2, member_secret(2), n_a).await.as_deref() == Some("mirrored")
    })
    .await;
    assert_eq!(handled(&client, &c, &b, 0).await.as_deref(), Some("mirrored"));
    assert_eq!(handled(&client, &b, &a, n_a).await.as_deref(), Some("mirrored"), "B's word on A's number");
    assert_eq!(corridor_of(&client, &b, CHAIN_C).await["sends_in_flight"], 0, "B settled its onward send");
    assert_eq!(member_figure(&client, &c, c_row, "debt").await, AMOUNT, "C's row paid founder 1 the 100.00");

    // (b) To a key nobody on C signs for: forwarded, and left waiting.
    let n_b = 4;
    commit(&client, &a, send(m2, member_key(10), &[CHAIN_C]), &[2])
        .await
        .expect("the silent routed send");
    until("B forwards the silent send", &all, Budget::within(180), || async {
        corridor_of(&client, &b, CHAIN_C).await["next_send"] == 2
    })
    .await;
    assert_eq!(handled(&client, &b, &a, n_b).await.as_deref(), Some("pending"));

    // (c) Routed to a chain B holds no corridor to.
    let n_c = 5;
    commit(&client, &a, send(m2, member_key(11), &[NOWHERE]), &[2])
        .await
        .expect("the send routed nowhere");
    let carried_not = format!("send {n_c} is not forwarded: the ledger refused it at commit: ET-COR-015");
    until("B says it cannot carry it", &all, Budget::within(180), || async { b.node_log().contains(&carried_not) })
        .await;
    assert_eq!(handled(&client, &b, &a, n_c).await.as_deref(), Some("pending"), "it waits its wait");

    // (d) Two sends to silent members of B, taken while fresh.
    for key in [12, 13] {
        commit(&client, &a, send(m3, member_key(key), &[]), &[3])
            .await
            .expect("a fresh send is taken");
    }
    let (n_d, m_d) = (6, 7);

    // Two calendar days on: m3's two are more than a day old, short of the
    // wait, and a third is refused. What B's node said while it could not
    // carry (c) is read first: once, a restart being a node that has said
    // nothing yet.
    let said = b.node_log().matches(&carried_not).count();
    assert_eq!(said, 1, "the forward B could not carry is said once, retried quietly");
    drop(runs);
    let stale = [("EDET_CLOCK_SKEW_SECS", STALE_SKEW_SECS.to_string())];
    runs = start_all(&all, &stale).await;
    let client = common::client();
    let third = commit(&client, &a, send(m3, member_key(14), &[]), &[3]).await;
    assert!(third.as_ref().is_err_and(|e| e.contains("ET-COR-012")), "the stale cap: {third:?}");
    assert_eq!(handled(&client, &b, &a, n_d).await.as_deref(), Some("pending"), "short of the wait");

    // Three calendar days on: every wait is over.
    let before =
        (member_figure(&client, &b, b_in, "balance").await, member_figure(&client, &b, b_out, "balance").await);
    drop(runs);
    let waited = [("EDET_CLOCK_SKEW_SECS", WAIT_SKEW_SECS.to_string())];
    runs = start_all(&all, &waited).await;
    let client = common::client();
    // (b) C refuses, B settles its onward send refunded, A refunds.
    until("C refuses B's onward send", &all, Budget::within(240), || async {
        handled(&client, &c, &b, 1).await.as_deref() == Some("refused")
    })
    .await;
    until("B's word on A's number turns refused", &all, Budget::within(240), || async {
        handled(&client, &b, &a, n_b).await.as_deref() == Some("refused")
    })
    .await;
    // (c) and (d): B refuses what it could not carry and what nobody signed.
    for n in [n_c, n_d, m_d] {
        until(&format!("B refuses A's send {n}"), &all, Budget::within(240), || async {
            handled(&client, &b, &a, n).await.as_deref() == Some("refused")
        })
        .await;
    }
    until("A refunds every one of them", &all, Budget::within(240), || async {
        corridor_of(&client, &a, CHAIN_B).await["sends_in_flight"] == 0
    })
    .await;
    for (member, secret, n) in [(m2, 2, n_b), (m2, 2, n_c), (m3, 3, n_d), (m3, 3, m_d)] {
        assert_eq!(
            own_status(&client, &a, CHAIN_B, member, member_secret(secret), n)
                .await
                .as_deref(),
            Some("refunded"),
            "send {n}"
        );
    }
    let after = (member_figure(&client, &b, b_in, "balance").await, member_figure(&client, &b, b_out, "balance").await);
    assert_eq!(
        (after.0 - before.0, after.1 - before.1),
        (AMOUNT, -AMOUNT),
        "B's outbound row paid its inbound row back the refused onward send"
    );
    assert_eq!(corridor_of(&client, &b, CHAIN_C).await["sends_in_flight"], 0);
    assert_eq!(corridor_of(&client, &b, CHAIN_A).await["forwards_pending"], 0);

    drop(runs);
    let _ = std::fs::remove_dir_all(&base);
}
