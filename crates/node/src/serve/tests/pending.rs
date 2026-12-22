//! Tests of the pending-signature pool: co-signing, declining and the windows entries live
//! in.

use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};

use edet_state::tx::Tx;
use edet_state::types::Party;

use crate::block::{dev_secret, sign_tx, tx_digest, DEV_CHAIN_ID};
use crate::serve::auth::{body_digest, viewer_auth_message};
use crate::serve::core::TX_BUCKET_CAPACITY;
use crate::serve::dev_genesis;
use crate::serve::pending::decline_message;
use crate::serve::refusal::ET_ING_RATE;

use super::{
    cfg, free_listener, get_json, next_nonce, now_secs, opened, post_json, sign_as_validator, sign_pending, start_on,
    start_solo, viewer_headers, viewer_nonce, within, TEST_NOT_AFTER_EPOCH,
};

// --- the pending-signature pool --------------------------------------------

/// **A signature that completes a request the ingress then refuses is told
/// which screen refused it**, as `/tx` is: the entry has left the pool by then,
/// and the completing signer read a bare `queued: false` as a bad signature.
/// Here the canonical signer's bucket is spent on envelopes it signed.
#[tokio::test]
async fn a_completed_request_the_ingress_refuses_names_the_screen() {
    let (node, port) = start_solo(dev_genesis(5)).await;
    node.lock().freeze_limiters();
    let client = reqwest::Client::new();
    let tx = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 30.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let nonce = next_nonce();
    let r = post_json(&client, port, "/pending/sign", &sign_pending(0, &tx, nonce, TEST_NOT_AFTER_EPOCH)).await;
    assert_eq!(r["completed"], false, "{r}");

    let mut spent = 0;
    loop {
        let other = Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 1.0 + spent as f64,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        };
        let stx = sign_tx(DEV_CHAIN_ID, other, next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(0), dev_secret(1)])
            .expect("sign");
        if node.lock().submit(stx).is_err() {
            break;
        }
        spent += 1;
        assert!(spent as f64 <= TX_BUCKET_CAPACITY, "the bucket never emptied");
    }

    let r = post_json(&client, port, "/pending/sign", &sign_pending(1, &tx, nonce, TEST_NOT_AFTER_EPOCH)).await;
    assert_eq!(r["completed"], true, "{r}");
    assert_eq!(r["queued"], false, "{r}");
    assert_eq!(r["refused"], ET_ING_RATE, "{r}");
    assert!(r["hash"].is_string(), "{r}");
}

#[tokio::test]
async fn pending_pool_collects_signatures_across_nodes() {
    // A pair split across two devices converges: the proposal is opened on
    // one node, becomes visible on the other by gossip, and the co-signature
    // arriving THERE completes it and pushes the assembled transaction
    // through the verified ingress.
    //
    // Where this test stops is deliberate: it asserts the completed
    // transaction was ACCEPTED (`queued`), not that it committed. Nothing
    // here decides blocks. `tests/malachite_http.rs` carries the same
    // proposal all the way to a committed contract on a real engine node.
    let (listener0, port0) = free_listener();
    let (listener1, port1) = free_listener();
    let ports = [port0, port1];
    let peers: Vec<String> = ports.iter().map(|p| format!("http://127.0.0.1:{p}")).collect();
    let n0 = start_on(listener0, cfg(0, ports[0], peers.clone()), dev_genesis(5)).await;
    let n1 = start_on(listener1, cfg(1, ports[1], peers), dev_genesis(5)).await;
    sign_as_validator(&n0, 0);
    sign_as_validator(&n1, 1);
    let client = reqwest::Client::new();

    // Member 0 (on node 0) proposes; only their signature so far.
    let tx = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 30.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let nonce1 = next_nonce();
    let r = post_json(&client, ports[0], "/pending/sign", &sign_pending(0, &tx, nonce1, TEST_NOT_AFTER_EPOCH)).await;
    assert_eq!(r["ok"], true);
    assert_eq!(r["completed"], false);

    // Gossip must surface it on node 1 as awaiting member 1's signature.
    // `/pending/:member` is gated to `viewer == member` (or a validator) —
    // authenticate as member 1 asking about their own queue.
    within("the pending proposal gossips to node 1", async {
        loop {
            let ts = now_secs();
            let mut req = client.get(format!("http://127.0.0.1:{}/pending/1", ports[1]));
            for (k, v) in viewer_headers(1, 1, "GET", "/pending/1", ts) {
                req = req.header(k, v);
            }
            let p = opened(req.send().await.expect("get"), &dev_secret(1)).await;
            if p["awaiting_me"].as_array().map(|a| a.len()) == Some(1) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;

    // Member 1 co-signs on that OTHER node; threshold reached → submitted.
    let r = post_json(&client, ports[1], "/pending/sign", &sign_pending(1, &tx, nonce1, TEST_NOT_AFTER_EPOCH)).await;
    assert_eq!(r["ok"], true);
    assert_eq!(r["completed"], true, "co-sign should complete the proposal");
    assert_eq!(r["queued"], true, "completed tx should pass the verified ingress");

    // A second proposal, declined by the counterparty, disappears.
    let tx2 = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 12.0,
        maturity_epochs: 31,
        arb: None,
        offline: None,
    };
    let nonce2 = next_nonce();
    post_json(&client, ports[0], "/pending/sign", &sign_pending(0, &tx2, nonce2, TEST_NOT_AFTER_EPOCH)).await;
    let digest2 = tx_digest(DEV_CHAIN_ID, &tx2, &nonce2, TEST_NOT_AFTER_EPOCH).expect("digest");
    let sk1 = SigningKey::from_bytes(&dev_secret(1));
    let decline = serde_json::json!({
        "digest": crate::block::hex32(&digest2),
        "signer": sk1.verifying_key().to_bytes(),
        "signature": sk1.sign(&decline_message(&digest2)).to_bytes().to_vec(),
    });
    let r = post_json(&client, ports[1], "/pending/decline", &decline).await;
    assert_eq!(r["ok"], true, "decline by the counterparty must be accepted");

    // Tombstoned: re-signing the declined tx is refused.
    let r = post_json(&client, ports[1], "/pending/sign", &sign_pending(1, &tx2, nonce2, TEST_NOT_AFTER_EPOCH)).await;
    assert_eq!(r["ok"], false, "declined proposal must not be resurrectable");
}

/// **The newcomer's first trade, assembled across two devices.**
///
/// This is the flow that replaced `OpenAccount`, and it is the one the deleted
/// transition would make trivial: the newcomer has no member id, so the
/// established member opens the proposal naming them by KEY, and the newcomer's
/// device finds it — and co-signs it — addressed by that same key.
///
/// Three properties, each of which the old shape got for free and this one has
/// to earn. The newcomer can SEE the proposal (`/pending/key/:hex`, which
/// `Viewer` alone cannot serve because it resolves an unattributed key to
/// anonymous). They can SIGN it, which means the pool's required set and its
/// rate-limiter door both had to learn about keys. And a stranger cannot read
/// somebody else's queue by naming their key, which is the gate that comes with
/// the new door.
#[tokio::test]
async fn a_newcomer_co_signs_the_trade_that_seats_them() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();

    // A key the ledger has never seen. Deliberately not a dev founder secret:
    // the whole point is that nobody knows this one.
    let newcomer = SigningKey::from_bytes(&[0xAB; 32]);
    let newcomer_key = newcomer.verifying_key().to_bytes();
    let key_hex: String = newcomer_key.iter().map(|b| format!("{b:02x}")).collect();

    let tx = Tx::Sale {
        seller: Party::Member(0),
        buyer: Party::Key(newcomer_key),
        amount: 400.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let nonce = next_nonce();
    let digest = tx_digest(DEV_CHAIN_ID, &tx, &nonce, TEST_NOT_AFTER_EPOCH).expect("digest");
    let required = serde_json::json!([{ "Key": newcomer_key }, { "Member": 0u64 }]);

    // The established member opens it, naming the newcomer by key.
    let sk0 = SigningKey::from_bytes(&dev_secret(0));
    let open = serde_json::json!({
        "tx": tx, "nonce": nonce, "not_after_epoch": TEST_NOT_AFTER_EPOCH,
        "required": required, "min_sigs": 2,
        "signer": sk0.verifying_key().to_bytes(),
        "signature": sk0.sign(&digest).to_bytes().to_vec(),
    });
    let r = post_json(&client, port, "/pending/sign", &open).await;
    assert_eq!(r["ok"], true, "an established member may open a proposal for a key: {r}");
    assert_eq!(r["completed"], false);

    // The newcomer's device finds it, addressed by its own key.
    let path = format!("/pending/key/{key_hex}");
    let ts = now_secs();
    let cred_nonce = viewer_nonce();
    let sig: String = newcomer
        .sign(&viewer_auth_message(crate::block::DEV_CHAIN_ID, "GET", &path, &body_digest(b""), ts, &cred_nonce))
        .to_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let res = client
        .get(format!("http://127.0.0.1:{port}{path}"))
        .header("x-edet-viewer-key", &key_hex)
        .header("x-edet-viewer-sig", &sig)
        .header("x-edet-viewer-ts", ts.to_string())
        .header("x-edet-viewer-nonce", &cred_nonce)
        .send()
        .await
        .expect("get");
    // A key no member holds is answered like any signed read: sealed to it.
    let mine = opened(res, &newcomer.to_bytes()).await;
    assert_eq!(mine["awaiting_me"].as_array().map(|a| a.len()), Some(1), "the newcomer must see it: {mine}");

    // A stranger naming that key gets nothing, credential or not. The second
    // caller is another unattributed KEY rather than a member, because in
    // `dev_genesis` every founder is a validator and would read it under the
    // The validator carve-out — the scar this whole test file exists to avoid.
    let anon: serde_json::Value = get_json(&client, port, &path).await;
    assert!(anon.get("error").is_some(), "an unauthenticated caller must not read it: {anon}");
    let other_key = SigningKey::from_bytes(&[0xEF; 32]);
    let other_hex: String = other_key
        .verifying_key()
        .to_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let ts = now_secs();
    let other_nonce = viewer_nonce();
    let other_sig: String = other_key
        .sign(&viewer_auth_message(crate::block::DEV_CHAIN_ID, "GET", &path, &body_digest(b""), ts, &other_nonce))
        .to_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let res = client
        .get(format!("http://127.0.0.1:{port}{path}"))
        .header("x-edet-viewer-key", &other_hex)
        .header("x-edet-viewer-sig", &other_sig)
        .header("x-edet-viewer-ts", ts.to_string())
        .header("x-edet-viewer-nonce", &other_nonce)
        .send()
        .await
        .expect("get");
    // The refusal is sealed too: on the wire it looks like any signed answer.
    let other = opened(res, &other_key.to_bytes()).await;
    assert!(other.get("error").is_some(), "another key must not read this one's queue: {other}");

    // And the newcomer's own signature completes it.
    let cosign = serde_json::json!({
        "tx": tx, "nonce": nonce, "not_after_epoch": TEST_NOT_AFTER_EPOCH,
        "required": required, "min_sigs": 2,
        "signer": newcomer_key,
        "signature": newcomer.sign(&digest).to_bytes().to_vec(),
    });
    let r = post_json(&client, port, "/pending/sign", &cosign).await;
    assert_eq!(r["ok"], true, "the newcomer must be able to co-sign: {r}");
    assert_eq!(r["completed"], true, "and their signature completes it");
    assert_eq!(r["queued"], true, "which the verified ingress accepts");
}

/// A key with no account may CO-SIGN a proposal that names it and may never
/// OPEN one.
///
/// The pool's occupancy bound is per initiator, and keys are free — so an
/// initiator the ledger cannot count is the free-signature bound one layer out,
/// exactly the shape the alphabet has no transition for. Refused in the pool, and
/// refused again at the rate-limiter door, which is where a stranger would
/// otherwise claim a bucket for nothing.
#[tokio::test]
async fn a_key_with_no_account_cannot_open_a_pending_proposal() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();

    let stranger = SigningKey::from_bytes(&[0xCD; 32]);
    let stranger_key = stranger.verifying_key().to_bytes();
    let tx = Tx::Sale {
        seller: Party::Member(0),
        buyer: Party::Key(stranger_key),
        amount: 400.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let nonce = next_nonce();
    let digest = tx_digest(DEV_CHAIN_ID, &tx, &nonce, TEST_NOT_AFTER_EPOCH).expect("digest");
    let req = serde_json::json!({
        "tx": tx, "nonce": nonce, "not_after_epoch": TEST_NOT_AFTER_EPOCH,
        "required": [{ "Key": stranger_key }, { "Member": 0u64 }],
        "min_sigs": 2,
        "signer": stranger_key,
        "signature": stranger.sign(&digest).to_bytes().to_vec(),
    });
    let r = post_json(&client, port, "/pending/sign", &req).await;
    assert_eq!(r["ok"], false, "a key nobody knows must not be able to open an entry: {r}");
}
