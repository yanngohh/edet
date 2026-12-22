//! The client API, over real HTTP against real nodes: the verified ingress,
//! the `/p2p/*` admission by validators' signatures, transaction gossip, the
//! pending-signature pool, authenticated reads and the sealing of their
//! answers, rate limiting and view truncation.
//!
//! None of it needs consensus, and that is why it is still in-process. These
//! tests do not start `serve::serve` against a dev
//! consensus — and several of them asserted on committed state, which meant
//! the surface a browser talks to was gated against a consensus we do not
//! ship. The dev consensus is gone; what remains here is the half that is
//! genuinely independent of who decides blocks, driven against
//! `serve::spawn_client`, the very router a Malachite validator serves.
//!
//! Everything that needs a block to actually COMMIT moved out of process, to
//! `tests/malachite_http.rs`, where it runs against the engine.
//!
//! Runs only under `--features serve`.

use std::sync::Arc;

use ed25519_dalek::{Signer, SigningKey};

use edet_state::tx::Tx;
use edet_state::types::Party;

use crate::block::{counter_nonce, dev_secret, pubkey_of, tx_digest, SignedTx, DEV_CHAIN_ID};

use super::auth::{body_digest, viewer_auth_message};
use super::{dev_genesis, Config, Node};

mod attacks;
mod corridors;
mod credential;
mod gossip;
mod halt;
mod ingress;
mod invite;
mod listener_limits;
mod lock;
mod one_account;
mod pass;
mod pending;
mod reads;
mod sealed;
mod seat;

/// A fresh nonce per call, unique across this whole test binary.
fn next_nonce() -> [u8; 16] {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    counter_nonce(COUNTER.fetch_add(1, Ordering::Relaxed))
}

/// Every genesis here is `dev_genesis` -> `State::default()`, whose epoch is
/// 0 and never advances (nothing commits in these tests), so a fixed generous
/// window is valid everywhere in this file. A node on a live chain needs the
/// window anchored to the chain's CURRENT epoch instead — see
/// `tests/malachite_http.rs::submit_accept_and_await_commit`.
const TEST_NOT_AFTER_EPOCH: u64 = 30;

/// One node's client-API config on `port`, with `peers` as its tx-gossip
/// targets (its own entry included, and skipped by address).
fn cfg(index: usize, port: u16, peers: Vec<String>) -> Config {
    Config {
        index,
        listen_port: port,
        peers,
        allow_unsigned: false,
        data_dir: None,
        snapshot_interval: 0,
        prune_margin_blocks: crate::replica::DEFAULT_PRUNE_MARGIN_BLOCKS,
        bind_all: false,
        cors_ports: vec![],
        trust_forwarded_for: false,
        ipv6_source_prefix: crate::serve::DEFAULT_IPV6_SOURCE_PREFIX,
        ipv6_coarse_factor: crate::serve::COARSE_SOURCE_FACTOR,
        dry_run_permits: crate::serve::default_dry_run_permits(),
        recovered_from: None,
    }
}

fn solo_cfg(port: u16) -> Config {
    cfg(0, port, vec![format!("http://127.0.0.1:{port}")])
}

/// A listener on a port the OS chose. Every test binds its own, so no two
/// tests contend for a port and no server leaked by an earlier run can fail
/// one for a reason that has nothing to do with the code — the engine
/// harnesses need fixed ports, because a testnet's addresses are written into
/// every node's config; nothing here does.
fn free_listener() -> (std::net::TcpListener, u16) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a free port");
    listener.set_nonblocking(true).expect("a non-blocking listener");
    let port = listener.local_addr().expect("the bound address").port();
    (listener, port)
}

/// Build a node and serve its client API on `listener`, returning once it is
/// served — the listener is already bound, so unlike the old dev-cluster
/// harness this needs no "let the listener come up" sleep, and a test that
/// races startup fails loudly instead of flaking.
async fn start_on(listener: std::net::TcpListener, cfg: Config, genesis: edet_state::State) -> Arc<Node> {
    let node = super::build(cfg, genesis).expect("build the node");
    let listener = tokio::net::TcpListener::from_std(listener).expect("adopt the listener");
    super::spawn_client_on(node.clone(), listener, super::ListenerLimits::default()).expect("serve the client API");
    node
}

/// `start_on` under chosen listener limits.
async fn start_limited(limits: super::ListenerLimits) -> (Arc<Node>, u16) {
    let (listener, port) = free_listener();
    let node = super::build(solo_cfg(port), dev_genesis(5)).expect("build the node");
    let listener = tokio::net::TcpListener::from_std(listener).expect("adopt the listener");
    super::spawn_client_on(node.clone(), listener, limits).expect("serve the client API");
    (node, port)
}

/// A single node on a free port, with the port it got.
async fn start_solo(genesis: edet_state::State) -> (Arc<Node>, u16) {
    let (listener, port) = free_listener();
    (start_on(listener, solo_cfg(port), genesis).await, port)
}

/// **How long a test waits for what has to happen before it says it never
/// did.** A bound on a hang and nothing else: far above what a loaded machine
/// takes, and no assertion reads how long the thing took.
const NEVER: std::time::Duration = std::time::Duration::from_secs(120);

/// `f`'s answer, or the test fails naming `what` never came.
async fn within<T>(what: &str, f: impl std::future::Future<Output = T>) -> T {
    match tokio::time::timeout(NEVER, f).await {
        Ok(answer) => answer,
        Err(_) => panic!("{what}: not in {NEVER:?}"),
    }
}

/// Returns once `seen` says so, asked again and again; fails naming `what`
/// where it never does.
async fn eventually(what: &str, mut seen: impl FnMut() -> bool) {
    within(what, async {
        while !seen() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
}

/// `/health`'s status asked from a thread and a runtime of the asker's own, or
/// `None` where no answer came in `NEVER`. For a test that may find the node's
/// own worker held: `within` keeps its bound on the runtime under test, and a
/// runtime whose one worker is held runs no timer, so there the wait would have
/// no end where this one has.
async fn health_from_outside(port: u16) -> Option<u16> {
    tokio::task::spawn_blocking(move || {
        let outside = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime of the asker's own");
        outside.block_on(async {
            let asked = reqwest::get(format!("http://127.0.0.1:{port}/health"));
            let answer = tokio::time::timeout(NEVER, asked).await.ok()?;
            Some(answer.expect("health").status().as_u16())
        })
    })
    .await
    .expect("the asking thread")
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// A fresh 16-byte nonce, hex. Every credential needs one: Ed25519 is
/// deterministic, so without it two identical requests carry one signature and
/// the node's replay cache refuses the honest second.
fn viewer_nonce() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    format!("{:032x}", N.fetch_add(1, Ordering::Relaxed))
}

/// Sign a §Standing header set for founder `member` (dev secret convention) over
/// `method`/`path`/`ts` and no body, which is every read, ready to attach to a
/// `reqwest::RequestBuilder`.
fn viewer_headers(member: u64, secret_id: u8, method: &str, path: &str, ts: u64) -> Vec<(&'static str, String)> {
    viewer_headers_with(member, secret_id, method, path, b"", ts, &viewer_nonce())
}

/// The same over `body`, the bytes the request carries on the wire.
fn viewer_headers_over(
    member: u64,
    secret_id: u8,
    method: &str,
    path: &str,
    body: &[u8],
    ts: u64,
) -> Vec<(&'static str, String)> {
    viewer_headers_with(member, secret_id, method, path, body, ts, &viewer_nonce())
}

fn viewer_headers_with(
    member: u64,
    secret_id: u8,
    method: &str,
    path: &str,
    body: &[u8],
    ts: u64,
    nonce: &str,
) -> Vec<(&'static str, String)> {
    let sk = SigningKey::from_bytes(&dev_secret(secret_id));
    let sig = sk.sign(&viewer_auth_message(crate::block::DEV_CHAIN_ID, method, path, &body_digest(body), ts, nonce));
    let sig_hex: String = sig.to_bytes().iter().map(|b| format!("{b:02x}")).collect();
    vec![
        ("x-edet-viewer", member.to_string()),
        ("x-edet-viewer-sig", sig_hex),
        ("x-edet-viewer-ts", ts.to_string()),
        ("x-edet-viewer-nonce", nonce.to_string()),
    ]
}

async fn get_json(client: &reqwest::Client, port: u16, path: &str) -> serde_json::Value {
    client
        .get(format!("http://127.0.0.1:{port}{path}"))
        .send()
        .await
        .expect("get")
        .json()
        .await
        .expect("json")
}

/// The answer to a read signed with `secret`, opened: it must come back
/// sealed to that key (`super::sealed`), and nothing else may open it.
async fn opened(res: reqwest::Response, secret: &[u8; 32]) -> serde_json::Value {
    assert_eq!(
        res.headers().get(super::sealed::SEALED_HEADER).and_then(|v| v.to_str().ok()),
        Some(super::sealed::SEALED_VERSION),
        "a signed read is answered sealed"
    );
    let raw = res.bytes().await.expect("body");
    let plain = super::sealed::open_with(DEV_CHAIN_ID, &raw, &SigningKey::from_bytes(secret)).expect("it opens");
    serde_json::from_slice(&plain).expect("json inside")
}

async fn post_json(client: &reqwest::Client, port: u16, path: &str, body: &serde_json::Value) -> serde_json::Value {
    client
        .post(format!("http://127.0.0.1:{port}{path}"))
        .json(body)
        .send()
        .await
        .expect("post")
        .json()
        .await
        .expect("json")
}

async fn submit_tx(client: &reqwest::Client, port: u16, stx: &SignedTx) -> serde_json::Value {
    let res = client
        .post(format!("http://127.0.0.1:{port}/tx"))
        .json(stx)
        .send()
        .await
        .expect("post /tx");
    // The per-source limiter answers ahead of the handler with a plain 429:
    // not queued, and not a JSON body to parse. A flood from one address is
    // refused there before the per-signer bucket ever sees it.
    if res.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return serde_json::json!({ "queued": false, "throttled": true });
    }
    res.json().await.expect("json")
}

/// `submit_tx` from a named source address; only meaningful against a node
/// with `trust_forwarded_for` set.
///
/// **The per-IP bucket in front of `/tx` is tighter than the per-signer one**,
/// so a flood from one address never reaches the per-signer bucket at all:
/// 120 read tokens against `1.0 + body_len / 768` — about 2.4 for a
/// two-signature envelope — is ~50 requests of burst, where the per-signer
/// bucket carries 64. Spreading the flood across sources is what leaves the
/// per-signer bucket as the thing under test.
async fn submit_tx_from(client: &reqwest::Client, port: u16, stx: &SignedTx, source: &str) -> serde_json::Value {
    let res = client
        .post(format!("http://127.0.0.1:{port}/tx"))
        .header("x-forwarded-for", source)
        .json(stx)
        .send()
        .await
        .expect("post /tx");
    if res.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return serde_json::json!({ "queued": false, "throttled": true });
    }
    res.json().await.expect("json")
}

/// **Validator `id`'s node**: it holds that validator's dev consensus key and
/// signs its `/p2p/*` posts with it (`Node::gossip_signer`), as `engine_node`
/// wires a validator's key ring.
fn sign_as_validator(node: &Node, id: u8) {
    let sk = SigningKey::from_bytes(&crate::block::dev_consensus_secret(id));
    let public = sk.verifying_key().to_bytes();
    let _ = node.holds_key.set(Box::new(move |asked| *asked == public));
    let _ = node
        .gossip_signer
        .set(Box::new(move |digest| Some((sk.verifying_key().to_bytes(), sk.sign(digest).to_bytes()))));
}

/// The headers of a `/p2p/` post of `body` to `path`, signed with `secret`
/// (a consensus key's secret) on the dev chain, to `to` where named.
fn p2p_headers(secret: [u8; 32], path: &str, body: &[u8], to: Option<[u8; 32]>) -> Vec<(&'static str, String)> {
    let sk = SigningKey::from_bytes(&secret);
    let sign: super::p2p::Signer =
        Box::new(move |digest| Some((sk.verifying_key().to_bytes(), sk.sign(digest).to_bytes())));
    super::p2p::sign_post(&sign, DEV_CHAIN_ID, to.as_ref(), "POST", path, body, now_secs()).expect("signed")
}

/// POST `body` to `path` on `port` with `headers`: the status and the reason
/// code the refusal carries, if any.
async fn post_p2p(
    client: &reqwest::Client,
    port: u16,
    path: &str,
    body: &[u8],
    headers: &[(&'static str, String)],
    forwarded: Option<&str>,
) -> (reqwest::StatusCode, Option<String>) {
    let mut req = client
        .post(format!("http://127.0.0.1:{port}{path}"))
        .header("content-type", "application/json")
        .body(body.to_vec());
    for (name, value) in headers {
        req = req.header(*name, value);
    }
    if let Some(from) = forwarded {
        req = req.header("x-forwarded-for", from);
    }
    let res = req.send().await.expect("post");
    let code = res
        .headers()
        .get(super::P2P_REFUSED_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    (res.status(), code)
}

/// A co-sign request for `member` over a proposal. A co-sign must
/// reproduce the EXACT digest the proposal was opened under — entries are
/// keyed by digest — so `nonce`/`not_after_epoch` are fixed per logical
/// proposal and threaded through every call for it, exactly like a real
/// second device reading them off the `pending` view.
fn sign_pending(member: u8, tx: &Tx, nonce: [u8; 16], not_after_epoch: u64) -> serde_json::Value {
    let digest = tx_digest(DEV_CHAIN_ID, tx, &nonce, not_after_epoch).expect("digest");
    let sk = SigningKey::from_bytes(&dev_secret(member));
    serde_json::json!({
        "tx": tx,
        "nonce": nonce,
        "not_after_epoch": not_after_epoch,
        "required": [{"Member": 0u64}, {"Member": 1u64}],
        "min_sigs": 2,
        "signer": sk.verifying_key().to_bytes(),
        "signature": sk.sign(&digest).to_bytes().to_vec(),
    })
}

fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The inviting member's signed invitation, as the seller's wallet mints it
/// beside its "pay me" QR and the buyer's wallet carries it back.
fn invitation(secret_id: u8, not_after_secs: u64, nonce: [u8; 16]) -> serde_json::Value {
    let sk = SigningKey::from_bytes(&dev_secret(secret_id));
    let key = sk.verifying_key().to_bytes();
    let sig = sk.sign(&super::pending::invite_message(DEV_CHAIN_ID, &key, not_after_secs, &nonce));
    serde_json::json!({
        "key": key,
        "not_after_secs": not_after_secs,
        "nonce": nonce,
        "signature": sig.to_bytes().to_vec(),
    })
}

/// A keyed buyer's request to open a purchase from `seller_id`, carrying
/// `invite`. The buyer signs the envelope digest like any co-signer.
fn keyed_open(
    buyer: &SigningKey,
    tx: &Tx,
    nonce: [u8; 16],
    required: serde_json::Value,
    invite: Option<serde_json::Value>,
) -> serde_json::Value {
    let digest = tx_digest(DEV_CHAIN_ID, tx, &nonce, TEST_NOT_AFTER_EPOCH).expect("digest");
    let mut req = serde_json::json!({
        "tx": tx, "nonce": nonce, "not_after_epoch": TEST_NOT_AFTER_EPOCH,
        "required": required, "min_sigs": 2,
        "signer": buyer.verifying_key().to_bytes(),
        "signature": buyer.sign(&digest).to_bytes().to_vec(),
    });
    if let Some(inv) = invite {
        req["invite"] = inv;
    }
    req
}

fn purchase_from(buyer_key: [u8; 32], seller: Party, amount: f64) -> Tx {
    Tx::Sale { seller, buyer: Party::Key(buyer_key), amount, maturity_epochs: 30, arb: None, offline: None }
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// POST `body` to `path`, sealed to `to` when given, as a wallet sends it.
async fn post_raw(
    client: &reqwest::Client,
    port: u16,
    path: &str,
    body: &[u8],
    sealed: bool,
    headers: Vec<(&'static str, String)>,
) -> reqwest::Response {
    let mut req = client
        .post(format!("http://127.0.0.1:{port}{path}"))
        .header("content-type", "application/json")
        .body(body.to_vec());
    if sealed {
        req = req.header(super::sealed::SEALED_HEADER, super::sealed::SEALED_VERSION);
    }
    for (k, v) in headers {
        req = req.header(k, v);
    }
    req.send().await.expect("post")
}

/// A dry run claiming the most signers an envelope may: the caller's own key,
/// and thirty-one others whose "signatures" are garbage — thirty-one curve
/// operations the node must spend to find that out.
fn thirty_two_claimed_signers() -> SignedTx {
    let mut signers = vec![pubkey_of(&dev_secret(0))];
    signers.extend((1..super::http::MAX_SIGNERS as u8).map(|i| pubkey_of(&dev_secret(100 + i))));
    SignedTx {
        tx: Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 30.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        nonce: next_nonce(),
        not_after_epoch: TEST_NOT_AFTER_EPOCH,
        signers,
        signatures: vec![vec![7u8; 64]; super::http::MAX_SIGNERS],
    }
}

/// A dry run of `stx` as founder 0, its credential signed over the bytes
/// sent.
async fn signed_check(client: &reqwest::Client, port: u16, stx: &SignedTx) -> reqwest::Response {
    let body = serde_json::to_vec(stx).expect("json");
    let headers = viewer_headers_over(0, 0, "POST", "/tx/check", &body, now_secs());
    post_raw(client, port, "/tx/check", &body, false, headers).await
}
