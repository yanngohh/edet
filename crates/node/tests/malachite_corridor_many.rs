//! **A corridor to a partner of three validators, one of them lying and one
//! answering behind the others, over real processes.**
//!
//! Chain A of one validator and chain B of three validators of equal power, on
//! loopback; A's node is configured with the client URLs of all three of B's
//! nodes, and B's first node with A's (`[corridors]` in `config.toml`). B's
//! third node serves another body for every corridor send and mirror view
//! (`EDET_CORRIDOR_LIE`), its attestation valid over what it served; B's second
//! node is restarted to attest four blocks below its head
//! (`EDET_ATTEST_LAG_BLOCKS`), as a node catching up answers. Both overrides
//! are the harness's, refused by a release build of a real chain.
//!
//! Walked end to end:
//!
//!   (1) and (2) A's sends settle, and B's send is mirrored on A, on the
//!       evidence of B's two honest nodes POOLED ACROSS HEIGHTS: one of three
//!       is not more than a third, the liar's body is never pooled, and the
//!       mirror A's node offers carries the two honest attestations at two
//!       heights and the amount the honest ones served;
//!   (3) a beneficiary on B declines the mirror through `/pending/decline`;
//!       the number is not offered again, and three calendar days on
//!       (`EDET_CLOCK_SKEW_SECS` on every node) B refuses it and A refunds it;
//!   (4) one of B's validators rotates its consensus key (`SetConsensusKey`):
//!       A's service reads B's changed set, attested by the two others and by
//!       the rotated one under the key A records (`x-edet-attest-prior`), and
//!       A's ledger records it, a new fingerprint at a higher partner height,
//!       the record dated at the later epoch it landed (`recorded_epoch`), the
//!       two validators that kept their keys standing behind the new set;
//!   (5) B votes its corridor's rate to two (`CorridorRate`, the ordinary bar):
//!       50.00 sent from A pays 100.00 on B;
//!   (6) A re-denominates by 4/5 (`Redenominate`, inside the band): B's
//!       service reads A's unit, B's ledger records it and divides the rate
//!       to 2.5, and 40.00 in A's new unit pays 100.00 on B;
//!   (7) the crossing is sealed: an anonymous read of A's send is a 404, B's
//!       validators read it in the clear (a settled number names nobody on the
//!       line), a key of B's replaced set reads nothing, and A's sender reads
//!       its own sends, their records rescaled with A's unit, sealed to its
//!       key.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_corridor_many
//!
//! Consensus ports 28410 (A) and 28411–28413 (B), clients 7493 (A) and
//! 7494–7496 (B), metrics 29985 (A) and 29986–29988 (B), clear of every other
//! engine harness.
#![cfg(feature = "malachite")]

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ed25519_dalek::{Signer as _, SigningKey};
use edet_kernel::constants::{CORRIDOR_WAIT_DAYS, MAX_TX_LIFETIME_EPOCHS};
use edet_node::block::{counter_nonce, hex32, pubkey_of, sign_tx, tx_digest, unhex32, SignedTx};
use edet_node::engine_context::EdetAddress;
use edet_node::engine_node::{
    peer_id_of_public, EdetGenesis, EdetGenesisEntry, EdetGenesisSeedMember, EdetPrivateKeyFile,
};
use edet_node::serve::pending::decline_message;
use edet_node::serve::sealed::open_with;
use edet_node::serve::{body_digest, viewer_auth_message, PendingDeclineReq, PendingSignReq};
use edet_state::tx::Tx;
use edet_state::types::{Key, Party, ProposalKind};
use serde_json::{json, Value};

mod common;
use common::{
    await_epoch_settled, await_health, heights, node_log, run_cli, run_cli_out, scratch, spawn_env, Budget, Cluster,
};

const CHAIN_A: &str = "edet-many-a";
const CHAIN_B: &str = "edet-many-b";
const CONSENSUS_A: u16 = 28410;
const CONSENSUS_B: u16 = 28411;
const CLIENT_A: u16 = 7493;
const CLIENT_B: [u16; 3] = [7494, 7495, 7496];
const METRICS_A: u16 = 29985;
const METRICS_B: u16 = 29986;
/// The term every chain here is founded with.
const TERM: u64 = 30;
/// Three calendar days ahead, the harness-only shift `malachite_clock.rs` uses.
const SKEW_SECS: u64 = CORRIDOR_WAIT_DAYS * 86_400;
/// How far below its head B's second node attests.
const LAG_BLOCKS: u64 = 4;
/// B's node that lies, and B's node that lags.
const LIAR: usize = 2;
const LAGGARD: usize = 1;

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

/// A fresh consensus key at `file`: its secret, as the node reads it.
fn keygen(file: &Path) -> [u8; 32] {
    public_hex(&run_cli_out(&["malachite", "keygen", "--out", file.to_str().unwrap()]));
    let key: EdetPrivateKeyFile =
        serde_json::from_str(&std::fs::read_to_string(file).expect("the key file")).expect("a key file");
    key.secret
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("wall clock after the unix epoch")
        .as_secs()
}

fn nonce() -> [u8; 16] {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    counter_nonce(N.fetch_add(1, Ordering::Relaxed))
}

/// One chain: its name, its home, its nodes' client ports and their consensus
/// secrets, in node order.
struct Chain {
    name: &'static str,
    dir: PathBuf,
    ports: Vec<u16>,
    consensus: Vec<[u8; 32]>,
}

impl Chain {
    fn url(&self, path: &str) -> String {
        self.url_at(0, path)
    }

    fn url_at(&self, i: usize, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.ports[i])
    }

    fn consensus_key(&self, i: usize) -> Key {
        SigningKey::from_bytes(&self.consensus[i]).verifying_key().to_bytes()
    }

    /// Start node `i`, with `env`; B's nodes gossip transactions to each other.
    fn start(&self, i: usize, env: &[(&str, String)]) -> Cluster {
        let port = self.ports[i].to_string();
        let peers: Vec<String> = self.ports.iter().map(|p| format!("http://127.0.0.1:{p}")).collect();
        let peers = peers.join(",");
        let several = self.ports.len() > 1;
        spawn_env(
            &self.dir,
            &[i],
            move |_| {
                let mut args = vec!["--client-port".to_string(), port.clone()];
                if several {
                    args.extend(["--client-peers".to_string(), peers.clone()]);
                }
                args
            },
            env,
        )
    }
}

/// Found a chain: the genesis (`validators` of power one, the first seed
/// member holding 8,000 of the seed so it alone carries the two-thirds class,
/// one more seed member on a chain of one validator), each node's home, and
/// the `[corridors]` table on node 0 naming every node of `other`.
fn found(
    base: &Path,
    name: &'static str,
    consensus: u16,
    metrics: u16,
    ports: &[u16],
    seal: f64,
    other: (&str, &[u16]),
) -> Chain {
    let dir = base.join(name);
    std::fs::create_dir_all(&dir).expect("a home");
    let n = ports.len();
    let secrets: Vec<[u8; 32]> = (0..n).map(|i| keygen(&base.join(format!("{name}.key{i}.json")))).collect();
    let keys: Vec<Key> = secrets
        .iter()
        .map(|s| SigningKey::from_bytes(s).verifying_key().to_bytes())
        .collect();
    let founders = n.max(2);
    let validators = (0..founders)
        .map(|i| EdetGenesisEntry {
            address: EdetAddress(i as u64),
            public_key: member_key(i),
            consensus_key: keys.get(i).copied(),
            voting_power: u64::from(i < n),
            consensus_proof: None,
        })
        .collect();
    let rest = 2000.0 / (founders - 1) as f64;
    let seed_members = (0..founders)
        .map(|i| EdetGenesisSeedMember { address: EdetAddress(i as u64), seed: if i == 0 { 8000.0 } else { rest } })
        .collect();
    let genesis = EdetGenesis {
        validators,
        seed_members,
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
    for i in 0..n {
        let home = dir.join(i.to_string());
        let peers: Vec<String> = (0..n)
            .filter(|&j| j != i)
            .map(|j| {
                let id = peer_id_of_public(&keys[j]).expect("a key");
                format!("/ip4/127.0.0.1/tcp/{}/p2p/{id}", consensus as usize + j)
            })
            .collect();
        let key_file = base.join(format!("{name}.key{i}.json"));
        let listen = format!("/ip4/127.0.0.1/tcp/{}", consensus as usize + i);
        let metrics = (metrics as usize + i).to_string();
        let joined = peers.join(",");
        let mut args = vec![
            "malachite",
            "init",
            "--home",
            home.to_str().unwrap(),
            "--genesis",
            genesis_file.to_str().unwrap(),
            "--key",
            key_file.to_str().unwrap(),
            "--listen",
            &listen,
            "--metrics-port",
            &metrics,
        ];
        if !peers.is_empty() {
            args.extend(["--peers", joined.as_str()]);
        }
        run_cli(&args);
    }
    // The service runs on node 0, which is where the harness's members read
    // and sign: the partner's URLs are every node of it.
    let config = dir.join("0/config/config.toml");
    let mut text = std::fs::read_to_string(&config).expect("config.toml");
    let urls: Vec<String> = other.1.iter().map(|p| format!("\"http://127.0.0.1:{p}\"")).collect();
    text.push_str(&format!(
        "\n[corridors]\npoll_secs = 1\n\n[corridors.partners]\n\"{}\" = [{}]\n",
        other.0,
        urls.join(", ")
    ));
    std::fs::write(&config, text).expect("config.toml with the corridor table");
    Chain { name, dir, ports: ports.to_vec(), consensus: secrets }
}

/// A GET on node 0, retried while the source's read budget is spent (the
/// harness and the partner's service share loopback).
async fn get_res(client: &reqwest::Client, url: &str) -> reqwest::Response {
    for _ in 0..20 {
        let res = client.get(url).send().await.unwrap_or_else(|e| panic!("GET {url}: {e}"));
        if res.status() != reqwest::StatusCode::TOO_MANY_REQUESTS {
            return res;
        }
        tokio::time::sleep(Duration::from_millis(1000)).await;
    }
    panic!("GET {url}: the read budget never had room");
}

async fn get(client: &reqwest::Client, chain: &Chain, path: &str) -> Value {
    get_res(client, &chain.url(path))
        .await
        .json()
        .await
        .unwrap_or_else(|e| panic!("GET {path} on {} is not JSON: {e}", chain.name))
}

/// A GET that may be a 404: `None` for one.
async fn get_opt(client: &reqwest::Client, chain: &Chain, path: &str) -> Option<Value> {
    let res = get_res(client, &chain.url(path)).await;
    (res.status() == reqwest::StatusCode::OK).then_some(res)?.json().await.ok()
}

/// The headers of a read of `path` on `chain` signed with `sk`: by the member
/// id where one is named, by the key otherwise.
fn credential(
    mut req: reqwest::RequestBuilder,
    chain: &Chain,
    path: &str,
    sk: &SigningKey,
    member: Option<u64>,
) -> reqwest::RequestBuilder {
    let ts = now_secs();
    let cred_nonce = hex(&nonce());
    let sig = sk.sign(&viewer_auth_message(chain.name, "GET", path, &body_digest(b""), ts, &cred_nonce));
    req = match member {
        Some(id) => req.header("x-edet-viewer", id.to_string()),
        None => req.header("x-edet-viewer-key", hex32(&sk.verifying_key().to_bytes())),
    };
    req.header("x-edet-viewer-sig", hex(&sig.to_bytes()))
        .header("x-edet-viewer-ts", ts.to_string())
        .header("x-edet-viewer-nonce", cred_nonce)
}

/// A read of `path` on node 0 signed with `sk`, a fresh credential each try,
/// retried while the source's read budget is spent.
async fn send_signed(
    client: &reqwest::Client,
    chain: &Chain,
    path: &str,
    sk: &SigningKey,
    member: Option<u64>,
) -> reqwest::Response {
    for _ in 0..20 {
        let res = credential(client.get(chain.url(path)), chain, path, sk, member)
            .send()
            .await
            .unwrap_or_else(|e| panic!("signed GET {path} on {}: {e}", chain.name));
        if res.status() != reqwest::StatusCode::TOO_MANY_REQUESTS {
            return res;
        }
        tokio::time::sleep(Duration::from_millis(1000)).await;
    }
    panic!("signed GET {path} on {}: the read budget never had room", chain.name);
}

/// **A read signed with `secret`**, answered sealed to its key and opened.
async fn signed_get(
    client: &reqwest::Client,
    chain: &Chain,
    path: &str,
    secret: [u8; 32],
    member: Option<u64>,
) -> Value {
    let sk = SigningKey::from_bytes(&secret);
    let res = send_signed(client, chain, path, &sk, member).await;
    assert_eq!(res.status(), reqwest::StatusCode::OK, "signed GET {path} on {}", chain.name);
    assert!(res.headers().get("x-edet-sealed").is_some(), "{path}: a signed read is answered sealed");
    let bytes = res.bytes().await.expect("a body");
    let plain = open_with(chain.name, &bytes, &sk).unwrap_or_else(|e| {
        panic!("signed GET {path} on {} did not open ({e:?}): {}", chain.name, String::from_utf8_lossy(&bytes))
    });
    serde_json::from_slice(&plain).expect("json inside")
}

/// **`path` on `chain` read as the holder of consensus `secret`**: a partner
/// validator's read, answered in the clear, `None` for a 404.
async fn as_validator(client: &reqwest::Client, chain: &Chain, path: &str, secret: &[u8; 32]) -> Option<Value> {
    let sk = SigningKey::from_bytes(secret);
    let res = send_signed(client, chain, path, &sk, None).await;
    if res.status() != reqwest::StatusCode::OK {
        assert_eq!(res.status(), reqwest::StatusCode::NOT_FOUND, "{path}: refused as absent, never otherwise");
        return None;
    }
    assert!(res.headers().get("x-edet-sealed").is_none(), "{path}: a partner validator reads in the clear");
    res.json().await.ok()
}

/// Wait for `cond`, failing on the two sentences `common::Budget` names: no
/// node's height moved (`stalled`), or heights moved and the condition never
/// held (`slow`).
async fn until<F, Fut>(what: &str, chains: &[&Chain], budget: Budget, mut cond: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let start = Instant::now();
    let nodes: Vec<(&Chain, usize)> = chains.iter().flat_map(|c| (0..c.ports.len()).map(move |i| (*c, i))).collect();
    let mut best = vec![0u64; nodes.len()];
    let mut moved: Option<Instant> = None;
    loop {
        if cond().await {
            return;
        }
        let now = Instant::now();
        for (slot, (chain, i)) in nodes.iter().enumerate() {
            let h = heights(&chain.dir, &[*i])[0];
            if h > best[slot] {
                best[slot] = h;
                moved = Some(now);
            }
        }
        let logs: String = nodes
            .iter()
            .map(|(c, i)| {
                let log = node_log(&c.dir, *i);
                let tail: Vec<&str> = log.lines().rev().take(20).collect();
                format!("--- {} node {i} ---\n{}\n", c.name, tail.into_iter().rev().collect::<Vec<_>>().join("\n"))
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

/// **What became of `hash` on `chain`, as founder 0 reads it**: an outcome is told
/// to the ones who signed the transaction and to validators (`views::tx_outcome`),
/// and every chain here is founded with member 0 as its validator. A poll as the
/// transaction's first signer would need its member id, which is not its index
/// where the transaction seats it (a newcomer's key is no member before).
async fn outcome(client: &reqwest::Client, chain: &Chain, hash: &str) -> Value {
    signed_get(client, chain, &format!("/tx/outcome/{hash}"), member_secret(0), Some(0)).await
}

/// Sign `tx` for `chain` with the named founders' member keys (or `secrets`),
/// post it to node 0 and wait for the ledger's verdict.
async fn commit_with(client: &reqwest::Client, chain: &Chain, tx: Tx, secrets: &[[u8; 32]]) -> Result<(), String> {
    let epoch = get(client, chain, "/network").await["epoch"].as_u64().expect("an epoch");
    let stx: SignedTx = sign_tx(chain.name, tx, nonce(), epoch + MAX_TX_LIFETIME_EPOCHS, secrets).expect("a signed tx");
    let queued: Value = client
        .post(chain.url("/tx"))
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
        let v = outcome(client, chain, &hash).await;
        match v["status"].as_str() {
            Some("ok") => return Ok(()),
            Some("rejected") => return Err(format!("rejected: {}", v["code"])),
            _ => {}
        }
        assert!(start.elapsed() < Duration::from_secs(120), "{} never committed {hash}: {v}", chain.name);
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

async fn commit(client: &reqwest::Client, chain: &Chain, tx: Tx, signers: &[usize]) -> Result<(), String> {
    let secrets: Vec<[u8; 32]> = signers.iter().map(|&i| member_secret(i)).collect();
    commit_with(client, chain, tx, &secrets).await
}

/// Propose `kind` as founder 0 and assent, founder 0 carrying every bar here.
async fn vote(client: &reqwest::Client, chain: &Chain, kind: ProposalKind) {
    commit(client, chain, Tx::Propose { author: 0, kind }, &[0])
        .await
        .expect("the proposal commits");
    let proposals = get(client, chain, "/proposals").await;
    let id = proposals["proposals"][0]["id"].as_u64().expect("the proposal's id");
    commit(client, chain, Tx::Assent { member: 0, proposal: id }, &[0])
        .await
        .expect("the assent commits");
}

/// The chain's validator set as it serves it.
async fn served_set(client: &reqwest::Client, chain: &Chain) -> Vec<(Key, u64)> {
    get(client, chain, "/network/validators").await["validators"]
        .as_array()
        .expect("the set")
        .iter()
        .map(|v| {
            (unhex32(v["consensus_key"].as_str().expect("a key")).expect("hex"), v["power"].as_u64().expect("power"))
        })
        .collect()
}

/// Open the corridor from `side` to `other` by the two-thirds vote, recording
/// the set, height and unit `other` serves.
async fn open_corridor(client: &reqwest::Client, side: &Chain, other: &Chain) {
    let set = served_set(client, other).await;
    let height = get(client, other, "/head").await["height"].as_u64().expect("a height");
    let v_base = get(client, other, "/params").await["v_base"]
        .as_f64()
        .expect("the partner's v_base");
    let kind = ProposalKind::OpenCorridor {
        forwarding: false,
        partner_chain_id: other.name.into(),
        partner_set: set,
        partner_height: height,
        partner_unit: edet_state::state::State::to_minor(v_base),
    };
    vote(client, side, kind).await;
}

/// The corridor's row of `/corridors` for `partner`.
async fn corridor_of(client: &reqwest::Client, chain: &Chain, partner: &str) -> Value {
    get(client, chain, "/corridors")
        .await
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["partner"] == partner).cloned())
        .unwrap_or(Value::Null)
}

/// The entry of `member`'s queue on node 0 the node opened for the partner's
/// send `n`.
async fn entry_for(client: &reqwest::Client, chain: &Chain, member: usize, partner: &str, n: u64) -> Option<Value> {
    let queue =
        signed_get(client, chain, &format!("/pending/{member}"), member_secret(member), Some(member as u64)).await;
    queue["awaiting_me"].as_array()?.iter().find_map(|e| {
        (e["corridor"]["partner"] == partner && e["corridor"]["n"].as_u64() == Some(n)).then(|| e.clone())
    })
}

/// Sign a pending entry as `secret` through `/pending/sign`, as a wallet does.
async fn sign_entry(client: &reqwest::Client, chain: &Chain, entry: &Value, secret: [u8; 32]) -> Value {
    let tx: Tx = serde_json::from_value(entry["tx"].clone()).expect("a transaction");
    let nonce: [u8; 16] = serde_json::from_value(entry["nonce"].clone()).expect("a nonce");
    let not_after_epoch = entry["not_after_epoch"].as_u64().expect("a window");
    let required: Vec<Party> = serde_json::from_value(entry["required"].clone()).expect("required parties");
    let sk = SigningKey::from_bytes(&secret);
    let digest = tx_digest(chain.name, &tx, &nonce, not_after_epoch).expect("a digest");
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
        .post(chain.url("/pending/sign"))
        .json(&req)
        .send()
        .await
        .expect("POST /pending/sign")
        .json()
        .await
        .expect("an answer")
}

/// Decline a pending entry as `secret` through `/pending/decline`.
async fn decline_entry(client: &reqwest::Client, chain: &Chain, entry: &Value, secret: [u8; 32]) -> Value {
    let digest = unhex32(entry["digest"].as_str().expect("a digest")).expect("hex");
    let sk = SigningKey::from_bytes(&secret);
    let req = PendingDeclineReq {
        digest: hex32(&digest),
        signer: sk.verifying_key().to_bytes(),
        signature: sk.sign(&decline_message(&digest)).to_bytes().to_vec(),
    };
    client
        .post(chain.url("/pending/decline"))
        .json(&req)
        .send()
        .await
        .expect("POST /pending/decline")
        .json()
        .await
        .expect("an answer")
}

/// A corridor row's position, exact on every chain: what it owes less what it
/// holds. A mirror paying P moves it by P, from the row's balance or as an IOU.
async fn row_owes(client: &reqwest::Client, chain: &Chain, row: u64) -> f64 {
    let v = get(client, chain, &format!("/member/{row}")).await;
    v["debt"].as_f64().expect("a debt") - v["balance"].as_f64().expect("a balance")
}

/// `status` of A's send `n` on the line, read as B's first validator: `sent`
/// while it is in flight, `lost` once it is not.
async fn send_status(client: &reqwest::Client, a: &Chain, b: &Chain, n: u64) -> Option<String> {
    let v = as_validator(client, a, &format!("/corridor/{}/send/{n}", b.name), &b.consensus[0]).await?;
    v["status"].as_str().map(str::to_string)
}

/// The status of A's member `member`'s send `n` to B (its key member 2's), as
/// its sender reads it.
async fn own_status(client: &reqwest::Client, a: &Chain, member: u64, n: u64) -> Option<String> {
    let row = own_send(client, a, CHAIN_B, member, member_secret(2), n).await?;
    row["status"].as_str().map(str::to_string)
}

/// **Member `member`'s send `n` to `partner` on `chain`, as its sender reads
/// it**: the row of its own list (`/corridor/<P>/sends/<member>`, sealed to
/// its key), the record of a settled send as of one in flight.
async fn own_send(
    client: &reqwest::Client,
    chain: &Chain,
    partner: &str,
    member: u64,
    secret: [u8; 32],
    n: u64,
) -> Option<Value> {
    let list = signed_get(client, chain, &format!("/corridor/{partner}/sends/{member}"), secret, Some(member)).await;
    list.as_array()?.iter().find(|s| s["n"].as_u64() == Some(n)).cloned()
}

/// The mirror of the partner's send `n` waiting on `member` of `chain`, signed;
/// asserts what it says it pays here.
async fn mirror_through(
    client: &reqwest::Client,
    chain: &Chain,
    member: usize,
    partner: &Chain,
    n: u64,
    paid: u64,
) -> Value {
    until(
        &format!("{} opens the mirror of {}'s send {n}", chain.name, partner.name),
        &[chain, partner],
        Budget::within(180),
        || async { entry_for(client, chain, member, partner.name, n).await.is_some() },
    )
    .await;
    let entry = entry_for(client, chain, member, partner.name, n).await.expect("the entry");
    assert_eq!(entry["corridor"]["amount_paid_minor"].as_u64(), Some(paid), "what the mirror pays here: {entry}");
    let answer = sign_entry(client, chain, &entry, member_secret(member)).await;
    assert_eq!((answer["completed"].clone(), answer["queued"].clone()), (json!(true), json!(true)), "{answer}");
    entry
}

#[tokio::test]
async fn a_corridor_to_three_validators_pools_heights_outvotes_a_liar_and_follows_set_rate_and_unit() {
    let base = scratch("malachite-corridor-many");
    std::fs::create_dir_all(&base).expect("scratch");
    let a = found(&base, CHAIN_A, CONSENSUS_A, METRICS_A, &[CLIENT_A], 0.0, (CHAIN_B, &CLIENT_B));
    let b = found(&base, CHAIN_B, CONSENSUS_B, METRICS_B, &CLIENT_B, 1.0, (CHAIN_A, &[CLIENT_A]));
    let both = [&a, &b];
    let lie = ("EDET_CORRIDOR_LIE", "1".to_string());
    let lag = ("EDET_ATTEST_LAG_BLOCKS", LAG_BLOCKS.to_string());
    let skew = ("EDET_CLOCK_SKEW_SECS", SKEW_SECS.to_string());
    // What each of B's nodes runs with: the liar lies from its first block.
    let env_b = |i: usize, skewed: bool, lagging: bool| {
        let mut env = Vec::new();
        if i == LIAR {
            env.push(lie.clone());
        }
        if i == LAGGARD && lagging {
            env.push(lag.clone());
        }
        if skewed {
            env.push(skew.clone());
        }
        env
    };
    let mut run_a = a.start(0, &[]);
    let mut run_b: Vec<Cluster> = (0..3).map(|i| b.start(i, &env_b(i, false, false))).collect();
    let client = common::client();
    let mut ports = vec![CLIENT_A];
    ports.extend(CLIENT_B);
    await_health(&client, &ports, Duration::from_secs(90)).await;
    for chain in [&a, &b] {
        await_epoch_settled(&client, chain.ports[0], Duration::from_secs(120)).await;
    }
    for chain in [&a, &b] {
        let network = get(&client, chain, "/network").await;
        assert_eq!(network["protocol"].as_u64(), Some(u64::from(edet_state::codec::PROTOCOL_VERSION)), "{network}");
    }

    // The corridor, opened on each side by the two-thirds vote.
    open_corridor(&client, &a, &b).await;
    open_corridor(&client, &b, &a).await;
    for (chain, partner) in [(&a, CHAIN_B), (&b, CHAIN_A)] {
        until("the corridor opens", &both, Budget::within(120), || async {
            corridor_of(&client, chain, partner).await["status"] == "open"
        })
        .await;
    }
    let row_a = corridor_of(&client, &a, CHAIN_B).await["row"].as_u64().expect("A's row");
    let row_b = corridor_of(&client, &b, CHAIN_A).await["row"].as_u64().expect("B's row");
    let opened_b = corridor_of(&client, &a, CHAIN_B).await;
    assert_eq!(
        opened_b["fingerprint"],
        hex32(&edet_node::attest::set_fingerprint(&served_set(&client, &b).await)),
        "A records the set B serves"
    );

    // B's second node is restarted to answer four blocks behind the others.
    // B stands still while it is down: three of three are its quorum.
    drop(std::mem::replace(&mut run_b[LAGGARD], Cluster(Vec::new())));
    run_b[LAGGARD] = b.start(LAGGARD, &env_b(LAGGARD, false, true));
    await_health(&client, &[CLIENT_B[LAGGARD]], Duration::from_secs(90)).await;

    // A's account for key 2 earns standing: founder 0 lends to it and it
    // repays, the one way a member comes to carry cover.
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
    let send = |beneficiary: Key, amount: f64| Tx::CorridorSend {
        sender: m2,
        partner: CHAIN_B.into(),
        beneficiary,
        amount,
        maturity_epochs: TERM,
        route: Vec::new(),
    };

    // (1) and (2), A to B: member 2 pays B's member 1, who signs on B; A's
    // send settles as mirrored on B's two honest nodes, one of them behind,
    // while the liar serves "refused".
    commit(&client, &a, send(member_key(1), 100.0), &[2])
        .await
        .expect("A's send 0 commits");
    mirror_through(&client, &b, 1, &a, 0, 10_000).await;
    until("A's send 0 settles as mirrored, the liar outvoted", &both, Budget::within(180), || async {
        own_status(&client, &a, m2, 0).await.as_deref() == Some("mirrored")
    })
    .await;
    assert_eq!(get(&client, &b, &format!("/member/{row_b}")).await["debt"].as_f64(), Some(100.0));

    // (1) and (2), B to A: B's member 1 pays the row down by sending the same
    // 100.00 to A's founder 1. A's node reads B's send from all three nodes:
    // the liar serves the amount doubled, and neither honest node is more
    // than a third alone.
    commit(
        &client,
        &b,
        Tx::CorridorSend {
            sender: 1,
            partner: CHAIN_A.into(),
            beneficiary: member_key(1),
            amount: 100.0,
            maturity_epochs: TERM,
            route: Vec::new(),
        },
        &[1],
    )
    .await
    .expect("B's member 1's send is funded by the netting");
    let entry = mirror_through(&client, &a, 1, &b, 0, 10_000).await;
    let tx: Tx = serde_json::from_value(entry["tx"].clone()).expect("a transaction");
    let Tx::CorridorMirror { evidence, .. } = tx else { panic!("a mirror: {entry}") };
    let honest = [b.consensus_key(0), b.consensus_key(LAGGARD)];
    let heights_counted: std::collections::BTreeSet<u64> = evidence.attestations.iter().map(|&(_, h, _)| h).collect();
    assert_eq!(evidence.attestations.len(), 2, "the smallest prefix over a third: {evidence:?}");
    assert!(
        evidence.attestations.iter().all(|(k, _, _)| honest.contains(k)),
        "the honest two and never the liar: {evidence:?}"
    );
    assert_eq!(heights_counted.len(), 2, "pooled across two heights: {heights_counted:?}");
    // The evidence is a page of B's line; the row of the number is what the
    // honest two served, and not the liar's doubled amount.
    let body: Value = serde_json::from_slice(&evidence.body).expect("the body");
    let row = body["sends"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["n"] == 0))
        .unwrap_or_else(|| panic!("the page carries send 0: {body}"));
    assert_eq!((row["amount_minor"].as_u64(), row["status"].as_str()), (Some(10_000), Some("sent")), "{body}");
    until("A mirrors B's send and B settles it", &both, Budget::within(180), || async {
        corridor_of(&client, &a, CHAIN_B).await["next_mirror"] == 1
            && corridor_of(&client, &b, CHAIN_A).await["sends_in_flight"] == 0
    })
    .await;
    assert_eq!(get(&client, &b, &format!("/member/{row_b}")).await["debt"].as_f64(), Some(0.0));

    // (3) A declining seller: B's member 2 says no to the mirror of A's send 1.
    commit(&client, &a, send(member_key(2), 100.0), &[2])
        .await
        .expect("A's send 1 commits");
    until("B opens the mirror for member 2", &both, Budget::within(180), || async {
        entry_for(&client, &b, 2, CHAIN_A, 1).await.is_some()
    })
    .await;
    let entry = entry_for(&client, &b, 2, CHAIN_A, 1).await.expect("the entry");
    let declined = decline_entry(&client, &b, &entry, member_secret(2)).await;
    assert_eq!(declined["ok"], true, "{declined}");
    // Longer than the half minute the service gives an entry gone from the
    // pool to land as a mirror: the number is not offered again.
    let quiet = Instant::now();
    while quiet.elapsed() < Duration::from_secs(45) {
        assert!(entry_for(&client, &b, 2, CHAIN_A, 1).await.is_none(), "a declined mirror is offered again");
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    assert_eq!(corridor_of(&client, &b, CHAIN_A).await["next_mirror"], 1, "and nothing handled it");
    assert_eq!(send_status(&client, &a, &b, 1).await.as_deref(), Some("sent"));

    // Every node three calendar days ahead: B refuses, A refunds.
    drop(run_a);
    drop(run_b);
    run_a = a.start(0, std::slice::from_ref(&skew));
    run_b = (0..3).map(|i| b.start(i, &env_b(i, true, true))).collect();
    let client = common::client();
    await_health(&client, &ports, Duration::from_secs(90)).await;
    until("B refuses the declined number", &both, Budget::within(240), || async {
        as_validator(&client, &b, &format!("/corridor/{CHAIN_A}/mirror/1"), &a.consensus[0])
            .await
            .is_some_and(|v| v["status"] == "refused")
    })
    .await;
    until("A refunds it", &both, Budget::within(240), || async {
        own_status(&client, &a, m2, 1).await.as_deref() == Some("refunded")
    })
    .await;
    // A's sender reads its own send, sealed to its key.
    let own = own_send(&client, &a, CHAIN_B, m2, member_secret(2), 1).await.expect("listed");
    assert_eq!(
        (own["status"].as_str(), own["beneficiary"].as_str()),
        (Some("refunded"), Some(&*hex32(&member_key(2)))),
        "{own}"
    );

    // (4) B's second validator rotates its consensus key under its running
    // node. A follows: the two others and the rotated one, under the key A
    // records, attest B's new set.
    let before = corridor_of(&client, &a, CHAIN_B).await;
    let rotated = keygen(&b.dir.join(LAGGARD.to_string()).join("config/next_validator_key.json"));
    let rotated_key = SigningKey::from_bytes(&rotated).verifying_key().to_bytes();
    // The registration carries the key's own proof, for this member on this chain.
    let proof = edet_state::possession::prove_consensus_key(
        &rotated,
        CHAIN_B,
        &edet_state::State::address_of(CHAIN_B, &member_key(LAGGARD)),
    );
    commit(&client, &b, Tx::SetConsensusKey { member: LAGGARD as u64, key: Some(rotated_key), proof }, &[LAGGARD])
        .await
        .expect("the rotation commits");
    until("B's set names the rotated key", &both, Budget::within(120), || async {
        served_set(&client, &b).await.iter().any(|(k, _)| *k == rotated_key)
    })
    .await;
    let new_fingerprint = hex32(&edet_node::attest::set_fingerprint(&served_set(&client, &b).await));
    until("A records B's new set", &both, Budget::within(240), || async {
        corridor_of(&client, &a, CHAIN_B).await["fingerprint"] == new_fingerprint
    })
    .await;
    let after = corridor_of(&client, &a, CHAIN_B).await;
    assert!(
        after["partner_height"].as_u64() > before["partner_height"].as_u64(),
        "a higher partner height: {before} then {after}"
    );
    assert!(
        after["recorded_epoch"].as_u64() > before["recorded_epoch"].as_u64(),
        "the update dated the record at a later epoch: {before} then {after}"
    );

    // (5) The rate: B votes two of its units for one of A's.
    vote(&client, &b, ProposalKind::CorridorRate { partner_chain_id: CHAIN_A.into(), rate_ppb: 2_000_000_000 }).await;
    until("B's rate is two", &both, Budget::within(120), || async {
        corridor_of(&client, &b, CHAIN_A).await["rate_ppb"] == 2_000_000_000u64
    })
    .await;
    let owed = row_owes(&client, &b, row_b).await;
    commit(&client, &a, send(member_key(1), 50.0), &[2])
        .await
        .expect("A's send 2 commits");
    mirror_through(&client, &b, 1, &a, 2, 10_000).await;
    until("50.00 from A pays 100.00 on B", &both, Budget::within(180), || async {
        own_status(&client, &a, m2, 2).await.as_deref() == Some("mirrored")
    })
    .await;
    assert_eq!(row_owes(&client, &b, row_b).await - owed, 100.0, "B's row paid 100.00 for 50.00");

    // (6) The unit: A re-denominates by 4/5. B reads A's new unit and divides
    // the rate by A's factor.
    let unit_before = corridor_of(&client, &b, CHAIN_A).await;
    assert_eq!(unit_before["partner_unit"], 100_000u64, "{unit_before}");
    vote(&client, &a, ProposalKind::Redenominate { num: 4, den: 5 }).await;
    until("A's unit is 800.00", &both, Budget::within(120), || async {
        get(&client, &a, "/params").await["v_base"].as_f64() == Some(800.0)
    })
    .await;
    until("B records A's unit and the rate follows it", &both, Budget::within(180), || async {
        let row = corridor_of(&client, &b, CHAIN_A).await;
        row["partner_unit"] == 80_000u64 && row["rate_ppb"] == 2_500_000_000u64
    })
    .await;
    let unit_after = corridor_of(&client, &b, CHAIN_A).await;
    assert!(unit_after["unit_height"].as_u64() > unit_before["unit_height"].as_u64(), "{unit_after}");
    let owed = row_owes(&client, &b, row_b).await;
    commit(&client, &a, send(member_key(1), 40.0), &[2])
        .await
        .expect("A's send 3 commits");
    mirror_through(&client, &b, 1, &a, 3, 10_000).await;
    until("40.00 in A's new unit pays 100.00 on B", &both, Budget::within(180), || async {
        own_status(&client, &a, m2, 3).await.as_deref() == Some("mirrored")
    })
    .await;
    assert_eq!(row_owes(&client, &b, row_b).await - owed, 100.0, "B's row paid 100.00 for 40.00");

    // (7) The crossing is sealed.
    let path = format!("/corridor/{CHAIN_B}/send/0");
    assert!(get_opt(&client, &a, &path).await.is_none(), "an anonymous read of a send is a 404");
    let read = as_validator(&client, &a, &path, &b.consensus[0])
        .await
        .expect("B's validator reads it");
    assert_eq!(
        (read["status"].as_str(), read["sender"].as_u64()),
        (Some("lost"), Some(0)),
        "settled, it names nobody: {read}"
    );
    let record = own_send(&client, &a, CHAIN_B, m2, member_secret(2), 0).await.expect("listed");
    assert_eq!(
        (record["status"].as_str(), record["amount_minor"].as_u64()),
        (Some("mirrored"), Some(8_000)),
        "its record, rescaled with A's unit: {record}"
    );
    assert!(as_validator(&client, &a, &path, &rotated).await.is_some(), "the rotated validator, by its new key");
    assert!(
        as_validator(&client, &a, &path, &b.consensus[LAGGARD]).await.is_none(),
        "a key of the set A replaced reads nothing"
    );
    let stranger = SigningKey::from_bytes(&[0x5a; 32]).to_bytes();
    assert!(as_validator(&client, &a, &path, &stranger).await.is_none(), "a stranger's key reads nothing");
    let sends = signed_get(&client, &a, &format!("/corridor/{CHAIN_B}/sends/{m2}"), member_secret(2), Some(m2)).await;
    let statuses: Vec<&str> = sends
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|s| s["status"].as_str())
        .collect();
    assert_eq!(statuses, ["mirrored", "refunded", "mirrored", "mirrored"], "{sends}");
    assert!(get_opt(&client, &a, &format!("/corridor/{CHAIN_B}/sends/{m2}")).await.is_none(), "not anonymously");

    // The two corridors, after all of it.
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
        (json!("open"), json!(4), json!(1), json!(0)),
        "{on_a}"
    );
    assert_eq!(on_a["rate_ppb"], 800_000_000u64, "A's own rate moved with its unit: {on_a}");
    assert_eq!(on_a["fingerprint"], new_fingerprint);
    assert_eq!(
        (
            on_b["status"].clone(),
            on_b["next_send"].clone(),
            on_b["next_mirror"].clone(),
            on_b["sends_in_flight"].clone()
        ),
        (json!("open"), json!(1), json!(4), json!(0)),
        "{on_b}"
    );
    assert_eq!((on_b["rate_ppb"].clone(), on_b["partner_unit"].clone()), (json!(2_500_000_000u64), json!(80_000u64)));
    let lied = node_log(&b.dir, LIAR);
    assert!(
        lied.contains("corridor_lie: true"),
        "the liar said it lies:\n{}",
        lied.lines().take(30).collect::<Vec<_>>().join("\n")
    );

    drop(run_a);
    drop(run_b);
    let _ = std::fs::remove_dir_all(&base);
}
