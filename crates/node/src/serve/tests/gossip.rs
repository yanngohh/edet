//! Tests of the gossip perimeter: which peers a node gossips to and accepts from, and what
//! `/p2p/*` admits by a validator's signature.

use std::sync::Arc;
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};

use edet_state::tx::Tx;
use edet_state::types::Party;

use crate::block::{dev_secret, sign_tx, SignedTx, DEV_CHAIN_ID};
use crate::serve::auth::body_digest;
use crate::serve::driver::gossip_targets;
use crate::serve::p2p::Refusal;
use crate::serve::pending::MAX_INVITED_PER_MEMBER;
use crate::serve::{
    dev_genesis, p2p_digest, pending_sign, Node, PendingSignReq, P2P_KEY_HEADER, P2P_NONCE_HEADER, P2P_SIG_HEADER,
    P2P_TO_HEADER, P2P_TS_HEADER,
};

use super::{
    cfg, eventually, free_listener, hex_of, invitation, keyed_open, next_nonce, now_secs, p2p_headers, post_p2p,
    purchase_from, sign_as_validator, sign_pending, solo_cfg, start_on, start_solo, submit_tx, unhex, within, NEVER,
    TEST_NOT_AFTER_EPOCH,
};

// --- the gossip perimeter ---------------------------------------------------

/// The gossip list is a set recognised by address. Indexed by member id, a
/// node whose own entry is not at that position — a validator seated after
/// genesis, or any list after one was retired from the middle — skipped a
/// live peer and posted to itself.
#[test]
fn a_node_skips_its_own_listener_wherever_the_list_puts_it() {
    let own = 7461;
    let peers: Vec<String> = [
        "http://127.0.0.1:7462".to_string(),
        format!("http://127.0.0.1:{own}"),
        format!("http://localhost:{own}/"),
        "http://127.0.0.1:7463".to_string(),
        // TEST-NET-1 is nobody's interface: our port, somebody else's host.
        format!("http://192.0.2.1:{own}"),
    ]
    .into();
    assert_eq!(
        gossip_targets(&peers, own),
        ["http://127.0.0.1:7462", "http://127.0.0.1:7463", "http://192.0.2.1:7461"],
    );
}

/// A signed Sale between founders 0 and 1, and its `/p2p/tx` body.
fn gossip_body() -> (SignedTx, Vec<u8>) {
    let tx = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 30.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let stx =
        sign_tx(DEV_CHAIN_ID, tx, next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(0), dev_secret(1)]).expect("sign");
    let body = serde_json::to_vec(&serde_json::json!({ "kind": "Tx", "tx": stx })).expect("a body");
    (stx, body)
}

/// **`/p2p/` admits a validator's signature and nothing else**, over HTTP,
/// on validator 0's node: no credential is a 401, a key outside the set and
/// this node's own a 403, each naming its reason; a post validator 1 signed is
/// taken and its envelope reaches the mempool, and only it.
///
/// Mutation that bites: admit a post with no credential in `p2p::admit`; the
/// first post is admitted. Put `p2p_guard` on the router's `layer` rather than
/// the gossip routes' `route_layer`; a path nobody serves answers 401.
#[tokio::test]
async fn p2p_admits_a_validators_signature_and_nothing_else() {
    let (node, port) = start_solo(dev_genesis(5)).await;
    sign_as_validator(&node, 0);
    let client = reqwest::Client::new();

    let (unsigned, body) = gossip_body();
    assert_eq!(
        post_p2p(&client, port, "/p2p/tx", &body, &[], None).await,
        (reqwest::StatusCode::UNAUTHORIZED, Some("p2p-no-credential".into()))
    );
    let stranger = p2p_headers([0x5A; 32], "/p2p/tx", &body, None);
    assert_eq!(
        post_p2p(&client, port, "/p2p/tx", &body, &stranger, None).await,
        (reqwest::StatusCode::FORBIDDEN, Some("p2p-not-in-set".into()))
    );
    let own = p2p_headers(crate::block::dev_consensus_secret(0), "/p2p/tx", &body, None);
    assert_eq!(
        post_p2p(&client, port, "/p2p/tx", &body, &own, None).await,
        (reqwest::StatusCode::FORBIDDEN, Some("p2p-own-key".into()))
    );
    assert!(!node.lock().tx_pending(&unsigned.hash().expect("hash")), "nothing refused reached the mempool");

    let peer = p2p_headers(crate::block::dev_consensus_secret(1), "/p2p/tx", &body, None);
    assert_eq!(post_p2p(&client, port, "/p2p/tx", &body, &peer, None).await, (reqwest::StatusCode::OK, None));
    assert!(node.lock().tx_pending(&unsigned.hash().expect("hash")), "a validator's post is taken");
    assert_eq!(
        post_p2p(&client, port, "/p2p/tx", &body, &peer, None).await,
        (reqwest::StatusCode::UNAUTHORIZED, Some("p2p-replayed".into())),
        "and once"
    );
    assert_eq!(node.p2p_refusals.count(Refusal::NoCredential), 1, "each refusal is counted for the log");

    // The admission is the gossip routes', and nothing else's: a path nobody
    // serves is a 404, under /p2p/ or not.
    for path in ["/p2p/propose", "/nowhere"] {
        let r = client
            .post(format!("http://127.0.0.1:{port}{path}"))
            .body("{}")
            .send()
            .await
            .expect("post");
        assert_eq!(r.status(), reqwest::StatusCode::NOT_FOUND, "{path}");
    }
}

/// **Behind a reverse proxy, a source proves nothing and a signature still
/// does.** Every request reaches the node from the proxy, and with
/// `--trust-forwarded-for` from whatever address the header names; neither
/// admits a post, and a validator's signed post is admitted through the
/// proxy as it is directly.
///
/// Mutation that bites: admit a loopback source again (the address
/// admission this replaced); the proxied unsigned post is admitted.
#[tokio::test]
async fn behind_a_reverse_proxy_a_source_proves_nothing_and_a_signature_does() {
    let (listener, port) = free_listener();
    let mut proxied = solo_cfg(port);
    proxied.trust_forwarded_for = true;
    let node = start_on(listener, proxied, dev_genesis(5)).await;
    sign_as_validator(&node, 0);
    let client = reqwest::Client::new();
    let (_, body) = gossip_body();
    assert_eq!(
        post_p2p(&client, port, "/p2p/tx", &body, &[], Some("203.0.113.7")).await.0,
        reqwest::StatusCode::UNAUTHORIZED,
        "a proxied client is not a peer"
    );
    let r = client.get(format!("http://127.0.0.1:{port}/head")).send().await.expect("get");
    assert!(r.status().is_success(), "the client surface beside it is still served");
    let signed = p2p_headers(crate::block::dev_consensus_secret(2), "/p2p/tx", &body, None);
    assert_eq!(
        post_p2p(&client, port, "/p2p/tx", &body, &signed, Some("198.51.100.20"))
            .await
            .0,
        reqwest::StatusCode::OK,
        "a validator's post is admitted through the proxy"
    );
}

/// **An address admits nothing, whatever the peer list says.** A same-host
/// cluster names its peers at 127.0.0.1, and a node with nobody to gossip
/// with shares its host with its own processes: an unsigned post from
/// loopback is refused at both.
///
/// Mutation that bites: admit a source a peer's URL names, or loopback on a
/// node with no peers; one of the posts below is admitted.
#[tokio::test]
async fn an_address_admits_nothing() {
    let client = reqwest::Client::new();
    let (_, body) = gossip_body();
    let (listener, port) = free_listener();
    let (_spare, spare_port) = free_listener();
    let peers = vec![format!("http://127.0.0.1:{port}"), format!("http://127.0.0.1:{spare_port}")];
    let _node = start_on(listener, cfg(0, port, peers), dev_genesis(5)).await;
    assert_eq!(
        post_p2p(&client, port, "/p2p/tx", &body, &[], None).await.0,
        reqwest::StatusCode::UNAUTHORIZED,
        "a peer's configured address is not a credential"
    );
    let (_lone, lone_port) = start_solo(dev_genesis(5)).await;
    assert_eq!(
        post_p2p(&client, lone_port, "/p2p/tx", &body, &[], None).await.0,
        reqwest::StatusCode::UNAUTHORIZED,
        "nor is the host of a node with no peers"
    );
}

/// **A refused invitation costs the inviter nothing.** An opening on a
/// member's invitation is charged to that member's bucket — the one their own
/// co-signatures spend. Charged before the `MAX_INVITED_PER_MEMBER` cap
/// refuses it, a request the pool never takes still spends a token, and
/// whoever holds a captured "pay me" QR keeps the merchant rate-limited out of
/// their own pending pool.
#[tokio::test]
async fn a_request_the_invitation_cap_refuses_does_not_spend_the_inviters_bucket() {
    let node = Node::new(solo_cfg(0), dev_genesis(5));
    // On a moving clock a slow box refills what a refusal would have spent.
    node.lock().freeze_limiters();
    let newcomer = SigningKey::from_bytes(&[0xBF; 32]);
    let key = newcomer.verifying_key().to_bytes();
    let required = serde_json::json!([{ "Member": 0u64 }, { "Key": key }]);
    let invite = invitation(0, now_secs() + 3600, next_nonce());
    let open = |amount: f64| -> PendingSignReq {
        let tx = purchase_from(key, Party::Member(0), amount);
        serde_json::from_value(keyed_open(&newcomer, &tx, next_nonce(), required.clone(), Some(invite.clone())))
            .expect("a request")
    };

    for i in 0..MAX_INVITED_PER_MEMBER {
        let r = pending_sign(&node, open(20.0 + i as f64)).await;
        assert_eq!(r["ok"], true, "purchase {i} within the cap: {r}");
    }
    // Whoever holds the QR keeps asking, and is refused every time.
    for i in 0..200 {
        let r = pending_sign(&node, open(100.0 + i as f64)).await;
        assert_eq!(r["ok"], false, "{r}");
        assert!(r["error"].as_str().is_some_and(|e| e.contains("too many open invitations")), "{r}");
    }
    // The inviter's own requests still go through: the refusals spent nothing.
    for i in 0..16u64 {
        let tx = Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 1.0 + i as f64,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        };
        let req: PendingSignReq =
            serde_json::from_value(sign_pending(0, &tx, next_nonce(), TEST_NOT_AFTER_EPOCH)).expect("a request");
        let r = pending_sign(&node, req).await;
        assert_eq!(r["ok"], true, "the inviter's own request {i}: {r}");
    }
}

/// **A signature the pool already holds spends no token**, as a duplicate
/// envelope spends none at `/tx`. The same valid request posted forty times
/// is one signature and one token; the rest answer `already` uncharged, so a
/// replayed body cannot empty its signer's bucket and lock the signer out of
/// the next co-signature. `/p2p/pending-sign` is the same function.
#[tokio::test]
async fn a_repeated_signature_spends_no_token() {
    let node = Node::new(solo_cfg(0), dev_genesis(5));
    node.lock().freeze_limiters();
    let tx = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 30.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let first: PendingSignReq =
        serde_json::from_value(sign_pending(0, &tx, next_nonce(), TEST_NOT_AFTER_EPOCH)).expect("a request");
    let r = pending_sign(&node, first.clone()).await;
    assert_eq!(r["ok"], true, "{r}");
    assert!(r.get("already").is_none(), "the first signature is news: {r}");
    let mut repeats = Vec::new();
    for _ in 0..40 {
        repeats.push(pending_sign(&node, first.clone()).await);
    }
    // The signer's fresh co-signature is not rate limited by the replays.
    let other = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 31.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let fresh: PendingSignReq =
        serde_json::from_value(sign_pending(0, &other, next_nonce(), TEST_NOT_AFTER_EPOCH)).expect("a request");
    let r = pending_sign(&node, fresh).await;
    assert_eq!(r["ok"], true, "a fresh co-signature after forty replays: {r}");
    for (i, r) in repeats.iter().enumerate() {
        assert_eq!(
            (r["ok"].clone(), r["already"].clone(), r["completed"].clone()),
            (true.into(), true.into(), false.into()),
            "repeat {i}: {r}"
        );
    }
}

/// **A closed entry is refused uncharged too**: the completing signature's
/// replay finds a tombstone, not a bucket, and is still told it is closed.
#[tokio::test]
async fn a_replay_of_a_completed_request_spends_no_token() {
    let node = Node::new(solo_cfg(0), dev_genesis(5));
    node.lock().freeze_limiters();
    let tx = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 30.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let nonce = next_nonce();
    let a: PendingSignReq =
        serde_json::from_value(sign_pending(0, &tx, nonce, TEST_NOT_AFTER_EPOCH)).expect("a request");
    let b: PendingSignReq =
        serde_json::from_value(sign_pending(1, &tx, nonce, TEST_NOT_AFTER_EPOCH)).expect("a request");
    assert_eq!(pending_sign(&node, a.clone()).await["ok"], true);
    let done = pending_sign(&node, b).await;
    assert_eq!(done["completed"], true, "{done}");
    let mut replays = Vec::new();
    for _ in 0..40 {
        replays.push(pending_sign(&node, a.clone()).await);
    }
    let other = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 31.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let fresh: PendingSignReq =
        serde_json::from_value(sign_pending(0, &other, next_nonce(), TEST_NOT_AFTER_EPOCH)).expect("a request");
    let r = pending_sign(&node, fresh).await;
    assert_eq!(r["ok"], true, "a fresh co-signature after forty replays: {r}");
    for (i, r) in replays.iter().enumerate() {
        assert_eq!(r["ok"], false, "replay {i}: {r}");
        assert_eq!(r["error"], "already completed or declined", "replay {i}: {r}");
    }
}

/// **An invitee re-posting its own opening neither drains the inviter nor
/// is itself charged**: the opening it holds a signature on answers
/// `already`, and the inviter's own requests still go through.
#[tokio::test]
async fn an_invitee_reposting_its_opening_spends_no_token() {
    let node = Node::new(solo_cfg(0), dev_genesis(5));
    node.lock().freeze_limiters();
    let newcomer = SigningKey::from_bytes(&[0xC0; 32]);
    let key = newcomer.verifying_key().to_bytes();
    let required = serde_json::json!([{ "Member": 0u64 }, { "Key": key }]);
    let invite = invitation(0, now_secs() + 3600, next_nonce());
    let tx = purchase_from(key, Party::Member(0), 20.0);
    let open: PendingSignReq =
        serde_json::from_value(keyed_open(&newcomer, &tx, next_nonce(), required, Some(invite))).expect("a request");
    let r = pending_sign(&node, open.clone()).await;
    assert_eq!(r["ok"], true, "{r}");
    let mut reposts = Vec::new();
    for _ in 0..40 {
        reposts.push(pending_sign(&node, open.clone()).await);
    }
    for i in 0..16u64 {
        let tx = Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 1.0 + i as f64,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        };
        let req: PendingSignReq =
            serde_json::from_value(sign_pending(0, &tx, next_nonce(), TEST_NOT_AFTER_EPOCH)).expect("a request");
        let r = pending_sign(&node, req).await;
        assert_eq!(r["ok"], true, "the inviter's own request {i}: {r}");
    }
    for (i, r) in reposts.iter().enumerate() {
        assert_eq!((r["ok"].clone(), r["already"].clone()), (true.into(), true.into()), "repost {i}: {r}");
    }
}

/// **A validator's signature admits a post, never the envelope inside it.**
/// `/p2p/tx` and `/tx` call one `driver::submit`; `/p2p/pending-sign` and
/// `/pending/sign` call one `driver::pending_sign`. So what a validator posts
/// is held to the same signature check, the same empty-signer rule and the
/// same per-signer bucket as a client's submission: an envelope nobody
/// signed for is dropped there however it arrived, and a properly signed one
/// is admitted on both.
#[tokio::test]
async fn a_validators_post_carries_no_envelope_past_the_ingress() {
    let (node, port) = start_solo(dev_genesis(5)).await;
    sign_as_validator(&node, 0);
    let client = reqwest::Client::new();
    let accept = |d, c| Tx::Sale {
        seller: Party::Member(c),
        buyer: Party::Member(d),
        amount: 30.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };

    let forged =
        sign_tx(DEV_CHAIN_ID, accept(0, 1), next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(2)]).expect("sign");
    assert_eq!(submit_tx(&client, port, &forged).await["queued"], false, "the client route refuses it");
    let body = serde_json::to_vec(&serde_json::json!({ "kind": "Tx", "tx": forged })).expect("a body");
    let signed = p2p_headers(crate::block::dev_consensus_secret(1), "/p2p/tx", &body, None);
    assert_eq!(post_p2p(&client, port, "/p2p/tx", &body, &signed, None).await.0, reqwest::StatusCode::OK);
    assert!(!node.lock().tx_pending(&forged.hash().expect("hash")), "the driver drops it on the peer route too");

    let good = sign_tx(DEV_CHAIN_ID, accept(0, 1), next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(0), dev_secret(1)])
        .expect("sign");
    assert_eq!(submit_tx(&client, port, &good).await["queued"], true, "and admits a signed one");
}

#[tokio::test]
async fn a_submitted_transaction_reaches_its_peers_mempool() {
    // Malachite gossips consensus messages, never the mempool, so this hop is
    // the only thing that lets a transaction submitted on one device be
    // proposed by whichever node's turn it is. Two client APIs peered with
    // each other, no consensus anywhere: what arrives at node 1 arrived by
    // gossip and by nothing else.
    let (listener0, port0) = free_listener();
    let (listener1, port1) = free_listener();
    let ports = [port0, port1];
    let peers: Vec<String> = ports.iter().map(|p| format!("http://127.0.0.1:{p}")).collect();
    let n0 = start_on(listener0, cfg(0, ports[0], peers.clone()), dev_genesis(5)).await;
    let n1 = start_on(listener1, cfg(1, ports[1], peers), dev_genesis(5)).await;
    sign_as_validator(&n0, 0);
    sign_as_validator(&n1, 1);
    let client = reqwest::Client::new();

    let tx = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 30.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let stx =
        sign_tx(DEV_CHAIN_ID, tx, next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(0), dev_secret(1)]).expect("sign");
    let hash = stx.hash().expect("tx hash");
    assert_eq!(submit_tx(&client, ports[0], &stx).await["queued"], true);

    // The send is fire-and-forget on a spawned task, so poll rather than
    // assume it has landed by the time the submit response comes back.
    eventually("a transaction submitted to node 0 reaches node 1's mempool", || n1.lock().tx_pending(&hash)).await;
}

/// **Outbound gossip is signed for what it sends.** Asserted on the wire, at
/// a socket this test owns: the post to the peer's `/p2p/tx` names validator
/// 0's consensus key, and its signature verifies under that key over the
/// method, the target and the exact bytes of the body, on this chain.
///
/// Mutation that bites: post without the credential (`sign_post` skipped in
/// `broadcast_wire`), or sign another target; the head carries no key, or the
/// signature does not verify.
#[tokio::test]
async fn outbound_gossip_is_signed_with_the_validators_consensus_key() {
    let (listener, port) = free_listener();
    let sink = std::net::TcpListener::bind("127.0.0.1:0").expect("bind the peer sink");
    let sink_port = sink.local_addr().expect("sink addr").port();
    let captured = capture_requests(sink);
    let node = start_on(
        listener,
        cfg(0, port, vec![format!("http://127.0.0.1:{port}"), format!("http://127.0.0.1:{sink_port}")]),
        dev_genesis(5),
    )
    .await;
    sign_as_validator(&node, 0);
    let client = reqwest::Client::new();
    let (stx, _) = gossip_body();
    assert_eq!(submit_tx(&client, port, &stx).await["queued"], true);

    let request = first_post(captured).await;
    let (head, body) = request.split_once("\r\n\r\n").expect("a request");
    let header = |name: &str| -> String {
        head.lines()
            .find_map(|l| l.to_lowercase().strip_prefix(&format!("{name}: ")).map(str::to_string))
            .unwrap_or_else(|| panic!("no {name} on the post:\n{head}"))
    };
    assert!(head.to_lowercase().starts_with("post /p2p/tx "), "gossip goes to the peer's tx endpoint:\n{head}");
    let key = SigningKey::from_bytes(&crate::block::dev_consensus_secret(0)).verifying_key();
    assert_eq!(header(P2P_KEY_HEADER), hex_of(&key.to_bytes()), "it names validator 0's key");
    let nonce: [u8; 16] = unhex(&header(P2P_NONCE_HEADER)).try_into().expect("a nonce");
    let sig = ed25519_dalek::Signature::from_slice(&unhex(&header(P2P_SIG_HEADER))).expect("a signature");
    let ts: u64 = header(P2P_TS_HEADER).parse().expect("a timestamp");
    let digest = p2p_digest(DEV_CHAIN_ID, None, ts, &nonce, "POST", "/p2p/tx", &body_digest(body.as_bytes()));
    use ed25519_dalek::Verifier;
    key.verify(&digest, &sig).expect("the signature is over what was sent");
}

/// **A node the set does not name posts nothing to `/p2p/`**: what its
/// clients submit is relayed to the peer's public route, the envelope itself
/// as `/tx` takes it, with no credential; and a validator beside it takes the
/// envelope from there, as it takes a client's.
///
/// Mutation that bites: post to `/p2p/tx` with no signer (the fallback
/// skipped in `broadcast_wire`); the sink sees a post the peer refuses, and the
/// validator never holds the envelope.
#[tokio::test]
async fn a_node_the_set_does_not_name_relays_to_the_public_routes() {
    let (listener, port) = free_listener();
    let sink = std::net::TcpListener::bind("127.0.0.1:0").expect("bind the peer sink");
    let sink_port = sink.local_addr().expect("sink addr").port();
    let captured = capture_requests(sink);
    let _follower =
        start_on(listener, cfg(0, port, vec![format!("http://127.0.0.1:{sink_port}")]), dev_genesis(5)).await;
    let client = reqwest::Client::new();
    let (stx, _) = gossip_body();
    assert_eq!(submit_tx(&client, port, &stx).await["queued"], true);
    let request = first_post(captured).await;
    let (head, body) = request.split_once("\r\n\r\n").expect("a request");
    assert!(head.to_lowercase().starts_with("post /tx "), "relayed to the public route:\n{head}");
    assert!(!head.to_lowercase().contains("x-edet-p2p-"), "with no credential:\n{head}");
    let relayed: SignedTx = serde_json::from_str(body).expect("the envelope as /tx takes it");
    assert_eq!(relayed.hash().expect("hash"), stx.hash().expect("hash"));

    let (l0, p0) = free_listener();
    let (l1, p1) = free_listener();
    let peers: Vec<String> = [p0, p1].iter().map(|p| format!("http://127.0.0.1:{p}")).collect();
    let _follower = start_on(l0, cfg(0, p0, peers.clone()), dev_genesis(5)).await;
    let validator = start_on(l1, cfg(1, p1, peers), dev_genesis(5)).await;
    sign_as_validator(&validator, 1);
    let (stx, _) = gossip_body();
    assert_eq!(submit_tx(&client, p0, &stx).await["queued"], true);
    let hash = stx.hash().expect("hash");
    eventually("the validator takes the follower's relay", || validator.lock().tx_pending(&hash)).await;
}

/// **A post is bound to the key its peer attested.** The peer here is a
/// stand-in that answers `/head` attested by validator 1's consensus key and
/// records every `/p2p/tx` it is sent: once the node has learnt that key, a
/// post names it (`x-edet-p2p-to`) and its signature verifies over the digest
/// that names it, so a copy of it presented at any other validator is refused
/// there as signed for another node.
///
/// Mutation that bites: sign every post with the recipient line empty
/// (`peer_key` answering `None`); no post names the key.
#[tokio::test]
async fn a_post_is_bound_to_the_key_its_peer_attested() {
    use axum::http::HeaderMap;
    let peer = SigningKey::from_bytes(&crate::block::dev_consensus_secret(1));
    let peer_key = peer.verifying_key().to_bytes();
    type Posts = Arc<std::sync::Mutex<Vec<(HeaderMap, Vec<u8>)>>>;
    let posts: Posts = Default::default();
    let recorded = posts.clone();
    let app = axum::Router::new()
        .route(
            "/head",
            axum::routing::get(move |headers: HeaderMap| {
                let peer = peer.clone();
                async move {
                    let nonce: [u8; 16] = headers
                        .get(crate::attest::NONCE_HEADER)
                        .and_then(|v| v.to_str().ok())
                        .and_then(crate::attest::parse_nonce)
                        .expect("asked with a nonce");
                    let body = br#"{"height":7}"#.to_vec();
                    let digest = crate::attest::attest_digest(DEV_CHAIN_ID, 7, "GET", "/head", &nonce, &body);
                    let attest = format!(
                        "7.{}.{}",
                        hex_of(&peer.verifying_key().to_bytes()),
                        hex_of(&peer.sign(&digest).to_bytes())
                    );
                    ([(crate::attest::ATTEST_HEADER, attest)], body)
                }
            }),
        )
        .route(
            "/p2p/tx",
            axum::routing::post(move |headers: HeaderMap, body: axum::body::Bytes| {
                let recorded = recorded.clone();
                async move {
                    recorded.lock().unwrap().push((headers, body.to_vec()));
                    "{}"
                }
            }),
        );
    let stand_in = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind the stand-in");
    let stand_in_port = stand_in.local_addr().expect("addr").port();
    tokio::spawn(async move { axum::serve(stand_in, app).await });

    let (listener, port) = free_listener();
    let node =
        start_on(listener, cfg(0, port, vec![format!("http://127.0.0.1:{stand_in_port}")]), dev_genesis(5)).await;
    sign_as_validator(&node, 0);
    let client = reqwest::Client::new();
    let (headers, body) = within("a post is bound to the key the peer attested", async {
        loop {
            let (stx, _) = gossip_body();
            assert_eq!(submit_tx(&client, port, &stx).await["queued"], true);
            tokio::time::sleep(Duration::from_millis(20)).await;
            let bound = posts
                .lock()
                .unwrap()
                .iter()
                .find(|(h, _)| h.contains_key(P2P_TO_HEADER))
                .cloned();
            if let Some(bound) = bound {
                break bound;
            }
        }
    })
    .await;
    let read = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).expect("a header").to_string();
    assert_eq!(read(P2P_TO_HEADER), hex_of(&peer_key), "it names the attested key");
    let nonce: [u8; 16] = unhex(&read(P2P_NONCE_HEADER)).try_into().expect("a nonce");
    let ts: u64 = read(P2P_TS_HEADER).parse().expect("a timestamp");
    let sig = ed25519_dalek::Signature::from_slice(&unhex(&read(P2P_SIG_HEADER))).expect("a signature");
    let digest = p2p_digest(DEV_CHAIN_ID, Some(&peer_key), ts, &nonce, "POST", "/p2p/tx", &body_digest(&body));
    use ed25519_dalek::Verifier;
    SigningKey::from_bytes(&crate::block::dev_consensus_secret(0))
        .verifying_key()
        .verify(&digest, &sig)
        .expect("signed over the digest that names the recipient");
}

/// Accept every connection on a bound listener and send each raw HTTP request
/// as it completes, answering `200` so the sender sees a clean exchange. Runs
/// on its own thread: it must be listening while the async test triggers the
/// call.
fn capture_requests(listener: std::net::TcpListener) -> std::sync::mpsc::Receiver<String> {
    use std::io::{Read, Write};
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Ok((mut sock, _)) = listener.accept() {
            let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                match sock.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => raw.extend_from_slice(&buf[..n]),
                }
                // Read until the body is complete per Content-Length (none on
                // a GET, which is complete at its head).
                let text = String::from_utf8_lossy(&raw).to_string();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.to_lowercase().strip_prefix("content-length: ").map(|v| v.trim().to_string()))
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    if body.len() >= len {
                        break;
                    }
                }
            }
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}");
            if tx.send(String::from_utf8_lossy(&raw).to_string()).is_err() {
                return;
            }
        }
    });
    rx
}

/// The first request `captured` receives that is a POST:
/// a validator asks a peer's `/head` for its key before it posts.
async fn first_post(captured: std::sync::mpsc::Receiver<String>) -> String {
    tokio::task::spawn_blocking(move || loop {
        let request = captured.recv_timeout(NEVER).expect("the node posted nothing to its peer");
        if request.starts_with("POST ") {
            return request;
        }
    })
    .await
    .expect("join the capture thread")
}
