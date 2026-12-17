//! **A route of three chains past the partner, over real processes: a search
//! finds it, three hubs forward it, and a route of four is refused.**
//!
//! Five chains of one validator each, on loopback, in a line: A, B, C, D and
//! E, a corridor between each neighbour (A and B, B and C, C and D, D and E),
//! and the forwarding dial ON on the hubs' outbound corridors (B to C, C to D,
//! D to E) and off everywhere else. Each node is configured with its
//! neighbours' client URLs and no others (`[corridors.partners]`); nothing
//! joins A and E but the three hubs between them.
//!
//! Walked end to end:
//!
//!   (a) the search: A's `/corridor/route?to=<D>` finds no way (B holds no
//!       corridor to D); at `&hops=2` it finds the one way two partners deep,
//!       partner B and next C, B's own node having found that C forwards to
//!       D; and `to=<E>` at two hops finds none (nobody two partners from A
//!       reaches E: that is the hub hint's job);
//!   (b) the payment: each hub's inbound row funded (a member of the hub pays
//!       across to the previous chain's founder 1, who signs), then a member
//!       of A pays founder 1 of E 100.00 with the route `[C, D, E]` through
//!       partner B. B forwards (its inbound row buys from its outbound row,
//!       its onward send names A's number and the route `[D, E]`), C forwards
//!       the same (route `[E]`, naming B's number), D forwards (route `[]`,
//!       naming C's number); E's node offers the mirror to its founder 1, who
//!       signs; the settlement walks back, D's onward send mirrored, then C's,
//!       then B's, and A's member reads its send mirrored;
//!   (c) a route of four is refused at the ledger (`ET-COR-016`): the same
//!       send with one chain more comes back from the commit rejected.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_corridor_route
//!
//! Consensus ports 28440 (A) to 28444 (E), clients 7521–7525, metrics
//! 29991–29995, clear of every other engine harness.
#![cfg(feature = "malachite")]

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ed25519_dalek::{Signer as _, SigningKey};
use edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS;
use edet_node::block::{counter_nonce, hex32, pubkey_of, sign_tx, tx_digest, unhex32, SignedTx};
use edet_node::engine_context::EdetAddress;
use edet_node::engine_node::{EdetGenesis, EdetGenesisEntry, EdetGenesisSeedMember};
use edet_node::serve::sealed::open_with;
use edet_node::serve::{body_digest, viewer_auth_message, PendingSignReq};
use edet_state::corridor::RATE_ONE_PPB;
use edet_state::tx::Tx;
use edet_state::types::{Key, Party, ProposalKind};
use serde_json::{json, Value};

mod common;
use common::{
    await_epoch_settled, await_health, heights, node_log, run_cli, run_cli_out, scratch, spawn_env, Budget, Cluster,
};

const CHAIN_A: &str = "edet-route-a";
const CHAIN_B: &str = "edet-route-b";
const CHAIN_C: &str = "edet-route-c";
const CHAIN_D: &str = "edet-route-d";
const CHAIN_E: &str = "edet-route-e";
const NOWHERE: &str = "edet-route-nowhere";
const CONSENSUS: [usize; 5] = [28440, 28441, 28442, 28443, 28444];
const CLIENT: [u16; 5] = [7521, 7522, 7523, 7524, 7525];
const METRICS: [usize; 5] = [29991, 29992, 29993, 29994, 29995];
/// The term every chain here is founded with.
const TERM: u64 = 30;
/// The funding each hub's inbound row is paid.
const FUNDING: f64 = 600.0;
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

/// One chain of the five: its name, its home, its client port, and its one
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
/// five services read each other over one loopback address, and the read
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

/// A row's standing: what the community owes it in kind less what it owes the
/// community. A hub's outbound row is paid down before it is paid up (the
/// funding of the next hub's inbound row was mirrored out of it), so the
/// purchase moves its debt first and its balance after: the net moves by the
/// amount either way.
async fn net_figure(client: &reqwest::Client, side: &Side, id: u64) -> f64 {
    member_figure(client, side, id, "balance").await - member_figure(client, side, id, "debt").await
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

/// Start the five chains, and wait until each serves.
async fn start_all(sides: &[&Side]) -> Vec<Cluster> {
    let runs: Vec<Cluster> = sides.iter().map(|s| s.start(&[])).collect();
    await_health(&common::client(), &CLIENT, Duration::from_secs(90)).await;
    runs
}

/// **A hub's inbound row, funded**: a member of `hub` (key 2, seated with
/// standing) pays `FUNDING` across to `prev`'s founder 1, who signs on `prev`.
/// The row was paid at once, and holds what it was paid.
async fn fund_inbound(client: &reqwest::Client, all: &[&Side], hub: &Side, prev: &Side, row: u64) {
    let member = seat_with_standing(client, hub, 2, 2000.0).await;
    commit(
        client,
        hub,
        Tx::CorridorSend {
            sender: member,
            partner: prev.name.into(),
            beneficiary: member_key(1),
            amount: FUNDING,
            maturity_epochs: TERM,
            route: Vec::new(),
        },
        &[2],
    )
    .await
    .unwrap_or_else(|e| panic!("{}'s member pays across to {}: {e}", hub.name, prev.name));
    assert_eq!(
        member_figure(client, hub, row, "balance").await,
        FUNDING,
        "{}'s inbound row holds what it was paid",
        hub.name
    );
    mirror_signed(client, all, prev, 1, hub.name, 0).await;
    until(&format!("{}'s funding send settles as mirrored", hub.name), all, Budget::within(180), || async {
        own_status(client, hub, prev.name, member, member_secret(2), 0).await.as_deref() == Some("mirrored")
    })
    .await;
}

/// `side`'s search for a route to `to`, at `hops` partners deep (one where
/// `None`, the query a node answers with no `hops` at all).
async fn route(client: &reqwest::Client, side: &Side, to: &str, hops: Option<u8>) -> Value {
    let query = hops.map_or(String::new(), |h| format!("&hops={h}"));
    get(client, side, &format!("/corridor/route?to={to}{query}")).await
}

#[tokio::test]
async fn a_route_of_three_chains_past_the_partner_is_found_forwarded_and_a_fourth_is_refused() {
    let started = Instant::now();
    let base = scratch("malachite-corridor-route");
    std::fs::create_dir_all(&base).expect("scratch");
    let a = found(&base, 0, CHAIN_A, &[(CHAIN_B, CLIENT[1])]);
    let b = found(&base, 1, CHAIN_B, &[(CHAIN_A, CLIENT[0]), (CHAIN_C, CLIENT[2])]);
    let c = found(&base, 2, CHAIN_C, &[(CHAIN_B, CLIENT[1]), (CHAIN_D, CLIENT[3])]);
    let d = found(&base, 3, CHAIN_D, &[(CHAIN_C, CLIENT[2]), (CHAIN_E, CLIENT[4])]);
    let e = found(&base, 4, CHAIN_E, &[(CHAIN_D, CLIENT[3])]);
    let all = [&a, &b, &c, &d, &e];
    let runs = start_all(&all).await;
    let client = common::client();
    for side in all {
        await_epoch_settled(&client, side.port, Duration::from_secs(120)).await;
        let network = get(&client, side, "/network").await;
        assert_eq!(network["protocol"].as_u64(), Some(u64::from(edet_state::codec::PROTOCOL_VERSION)), "{network}");
    }

    // The corridors, by the two-thirds vote on each side, the forwarding dial
    // on the hubs' outbound ones.
    let links: [(&Side, &Side, bool); 8] = [
        (&a, &b, false),
        (&b, &a, false),
        (&b, &c, true),
        (&c, &b, false),
        (&c, &d, true),
        (&d, &c, false),
        (&d, &e, true),
        (&e, &d, false),
    ];
    for (side, other, forwarding) in links {
        open_corridor(&client, side, other, forwarding).await;
    }
    for (side, other, forwarding) in links {
        until(&format!("{}'s corridor to {} opens", side.name, other.name), &all, Budget::within(120), || async {
            corridor_of(&client, side, other.name).await["status"] == "open"
        })
        .await;
        assert_eq!(
            corridor_of(&client, side, other.name).await["forwarding"],
            json!(forwarding),
            "{}'s forwarding dial toward {}",
            side.name,
            other.name
        );
    }

    // (a) The search, from A.
    let plain = route(&client, &a, CHAIN_D, None).await;
    assert_eq!((plain["direct"].clone(), plain["via"].clone()), (json!(false), json!([])), "one partner deep: {plain}");
    until("A finds the way to D two partners deep", &all, Budget::within(120), || async {
        route(&client, &a, CHAIN_D, Some(2)).await["via"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
    })
    .await;
    let deep = route(&client, &a, CHAIN_D, Some(2)).await;
    assert_eq!(deep["direct"], json!(false), "{deep}");
    let via = deep["via"].as_array().expect("a via list");
    assert_eq!(via.len(), 1, "the one way: {deep}");
    assert_eq!(
        (via[0]["partner"].clone(), via[0]["next"].clone(), via[0]["rate_ppb"].clone()),
        (json!(CHAIN_B), json!(CHAIN_C), json!(RATE_ONE_PPB)),
        "partner B, next C, one to one: {deep}"
    );
    let far = route(&client, &a, CHAIN_E, Some(2)).await;
    assert_eq!(
        (far["direct"].clone(), far["via"].clone()),
        (json!(false), json!([])),
        "E is three partners off: {far}"
    );

    // The rows: each hub's inbound row (its corridor to the previous chain)
    // and its outbound row (to the next).
    let hubs: [(&Side, &Side, &Side, &[&str]); 3] =
        [(&b, &a, &c, &[CHAIN_D, CHAIN_E]), (&c, &b, &d, &[CHAIN_E]), (&d, &c, &e, &[])];
    let mut rows = Vec::new();
    for (hub, prev, next, _) in hubs {
        let inbound = corridor_of(&client, hub, prev.name).await["row"]
            .as_u64()
            .expect("an inbound row");
        let outbound = corridor_of(&client, hub, next.name).await["row"]
            .as_u64()
            .expect("an outbound row");
        rows.push((inbound, outbound));
    }
    let e_row = corridor_of(&client, &e, CHAIN_D).await["row"].as_u64().expect("E's row for D");

    // (b) Each hub's inbound row is funded, then member 2 of A pays founder 1
    // of E through B, C and D.
    for ((hub, prev, _, _), (inbound, _)) in hubs.iter().zip(&rows) {
        fund_inbound(&client, &all, hub, prev, *inbound).await;
    }
    let sender = seat_with_standing(&client, &a, 2, 1000.0).await;
    let send = |route: &[&str]| Tx::CorridorSend {
        sender,
        partner: CHAIN_B.into(),
        beneficiary: member_key(1),
        amount: AMOUNT,
        maturity_epochs: TERM,
        route: route.iter().map(|s| s.to_string()).collect(),
    };
    let mut before = Vec::new();
    for ((hub, ..), (inbound, outbound)) in hubs.iter().zip(&rows) {
        before.push((net_figure(&client, hub, *inbound).await, net_figure(&client, hub, *outbound).await));
    }
    commit(&client, &a, send(&[CHAIN_C, CHAIN_D, CHAIN_E]), &[2])
        .await
        .expect("the routed send of three chains past the partner");

    // Each hub forwards, naming the previous hop's number 0, with what is left
    // of the route; its inbound row buys from its outbound row.
    for (((hub, prev, next, route), (inbound, outbound)), before) in hubs.iter().zip(&rows).zip(&before) {
        until(&format!("{} forwards toward {}", hub.name, next.name), &all, Budget::within(240), || async {
            corridor_of(&client, hub, next.name).await["next_send"] == 1
        })
        .await;
        let onward = as_partner(&client, hub, &format!("/corridor/{}/send/0", next.name), next)
            .await
            .unwrap_or_else(|| panic!("{}'s onward send, read as {}'s validator", hub.name, next.name));
        assert_eq!(
            onward,
            json!({
                "partner": next.name, "chain_id": hub.name, "n": 0, "sender": inbound,
                "beneficiary": hex32(&member_key(1)), "amount_minor": 10_000, "day": onward["day"], "status": "sent",
                "route": route, "forwarded_from": { "partner": prev.name, "n": 0 },
            }),
            "{}: the inbound row sends, naming {}'s number and what is left of the route",
            hub.name,
            prev.name
        );
        assert_eq!(
            handled(&client, hub, prev, 0).await.as_deref(),
            Some("pending"),
            "{}: forwarded, pending on the next word",
            hub.name
        );
        assert_eq!(
            (net_figure(&client, hub, *inbound).await - before.0, net_figure(&client, hub, *outbound).await - before.1),
            (-AMOUNT, AMOUNT),
            "{}'s inbound row bought from its outbound row",
            hub.name
        );
    }

    // E offers the mirror to its founder 1, who signs; the settlement walks back.
    mirror_signed(&client, &all, &e, 1, CHAIN_D, 0).await;
    until("D, C and B settle and A's member reads mirrored", &all, Budget::within(300), || async {
        own_status(&client, &a, CHAIN_B, sender, member_secret(2), 0).await.as_deref() == Some("mirrored")
    })
    .await;
    for (side, reader) in [(&e, &d), (&d, &c), (&c, &b), (&b, &a)] {
        assert_eq!(
            handled(&client, side, reader, 0).await.as_deref(),
            Some("mirrored"),
            "{}'s word on {}'s number 0",
            side.name,
            reader.name
        );
    }
    for (hub, _, next, _) in hubs {
        assert_eq!(
            corridor_of(&client, hub, next.name).await["sends_in_flight"],
            0,
            "{} settled its onward send",
            hub.name
        );
    }
    assert_eq!(corridor_of(&client, &a, CHAIN_B).await["sends_in_flight"], 0);
    assert_eq!(member_figure(&client, &e, e_row, "debt").await, AMOUNT, "E's row paid founder 1 the 100.00");

    // (c) A route of four is refused at the ledger.
    let four = commit(&client, &a, send(&[CHAIN_C, CHAIN_D, CHAIN_E, NOWHERE]), &[2]).await;
    assert!(four.as_ref().is_err_and(|why| why.contains("ET-COR-016")), "a route of four: {four:?}");

    eprintln!("malachite_corridor_route: walked in {:?}", started.elapsed());
    drop(runs);
    let _ = std::fs::remove_dir_all(&base);
}
