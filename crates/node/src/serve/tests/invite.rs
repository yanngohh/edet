//! Tests of the invitation: a key opens its own first purchase on a member's invitation.

use ed25519_dalek::{Signer, SigningKey};

use edet_state::tx::Tx;
use edet_state::types::Party;

use crate::block::{dev_secret, tx_digest, DEV_CHAIN_ID};
use crate::serve::dev_genesis;
use crate::serve::pending::{invite_message, MAX_INVITED_PER_MEMBER};

use super::{
    invitation, keyed_open, next_nonce, now_secs, opened, post_json, purchase_from, start_solo, unhex, viewer_headers,
    TEST_NOT_AFTER_EPOCH,
};

// --- a key opens its own first purchase on a member's invitation ------------

/// **The newcomer's first purchase reaches the seller's inbox through the
/// node**, on the seller's invitation, and the seller completes it from
/// there like any other request.
///
/// This is the pool path `ui/wallet/src/lib/offer.ts` tries before falling back to
/// a code shown by hand: the invitation is what lets a key — which cannot be
/// charged for occupancy — open an entry charged to the member it names.
#[tokio::test]
async fn an_invited_key_opens_its_first_purchase_and_the_seller_signs_it_from_their_queue() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();

    let newcomer = SigningKey::from_bytes(&[0xBC; 32]);
    let newcomer_key = newcomer.verifying_key().to_bytes();
    let invite = invitation(0, now_secs() + 3600, next_nonce());
    let tx = purchase_from(newcomer_key, Party::Member(0), 400.0);
    let nonce = next_nonce();
    let required = serde_json::json!([{ "Member": 0u64 }, { "Key": newcomer_key }]);

    let r =
        post_json(&client, port, "/pending/sign", &keyed_open(&newcomer, &tx, nonce, required.clone(), Some(invite)))
            .await;
    assert_eq!(r["ok"], true, "an invited key opens its purchase: {r}");
    assert_eq!(r["completed"], false);

    // The seller finds it in their own queue, opened by the key, charged to them.
    let ts = now_secs();
    let mut get = client.get(format!("http://127.0.0.1:{port}/pending/0"));
    for (k, v) in viewer_headers(0, 0, "GET", "/pending/0", ts) {
        get = get.header(k, v);
    }
    let queue = opened(get.send().await.expect("get"), &dev_secret(0)).await;
    let awaiting = queue["awaiting_me"].as_array().cloned().unwrap_or_default();
    assert_eq!(awaiting.len(), 1, "the seller's queue must hold it: {queue}");
    assert_eq!(awaiting[0]["initiator"], 0, "occupancy is the inviter's");
    assert_eq!(awaiting[0]["opener"], serde_json::json!({ "Key": newcomer_key }), "and the inbox says who opened it");

    // The seller co-signs from that queue; the envelope is assembled and accepted.
    let digest = tx_digest(DEV_CHAIN_ID, &tx, &nonce, TEST_NOT_AFTER_EPOCH).expect("digest");
    let sk0 = SigningKey::from_bytes(&dev_secret(0));
    let cosign = serde_json::json!({
        "tx": tx, "nonce": nonce, "not_after_epoch": TEST_NOT_AFTER_EPOCH,
        "required": required, "min_sigs": 2,
        "signer": sk0.verifying_key().to_bytes(),
        "signature": sk0.sign(&digest).to_bytes().to_vec(),
    });
    let r = post_json(&client, port, "/pending/sign", &cosign).await;
    assert_eq!(r["ok"], true, "the seller completes it: {r}");
    assert_eq!(r["completed"], true);
    assert_eq!(r["queued"], true, "and the verified ingress accepts the assembled envelope");
}

/// What an invitation does NOT open: anything but a purchase from the
/// inviter, by the key it was handed to, inside its window — and no more than
/// `MAX_INVITED_PER_MEMBER` at once, so a captured invitation is bounded to a
/// few visible junk requests in one inbox.
#[tokio::test]
async fn an_invitation_opens_only_a_bounded_number_of_purchases_from_the_inviter() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();
    let newcomer = SigningKey::from_bytes(&[0xBD; 32]);
    let key = newcomer.verifying_key().to_bytes();
    let req_for = |seller: u64| serde_json::json!([{ "Member": seller }, { "Key": key }]);
    let refused = |r: &serde_json::Value, why: &str| assert_eq!(r["ok"], false, "{why}: {r}");

    // Expired.
    let tx = purchase_from(key, Party::Member(0), 10.0);
    let r = post_json(
        &client,
        port,
        "/pending/sign",
        &keyed_open(&newcomer, &tx, next_nonce(), req_for(0), Some(invitation(0, now_secs() - 1, next_nonce()))),
    )
    .await;
    refused(&r, "an expired invitation opens nothing");

    // Signed by a key that is nobody's.
    let stranger = SigningKey::from_bytes(&[0xBE; 32]);
    let stranger_key = stranger.verifying_key().to_bytes();
    let n = next_nonce();
    let bad = serde_json::json!({
        "key": stranger_key, "not_after_secs": now_secs() + 3600, "nonce": n,
        "signature": stranger.sign(&invite_message(DEV_CHAIN_ID, &stranger_key, now_secs() + 3600, &n)).to_bytes().to_vec(),
    });
    let r = post_json(&client, port, "/pending/sign", &keyed_open(&newcomer, &tx, next_nonce(), req_for(0), Some(bad)))
        .await;
    refused(&r, "an invitation from a non-member opens nothing");

    // Member 1's invitation does not open a purchase from member 0.
    let r = post_json(
        &client,
        port,
        "/pending/sign",
        &keyed_open(&newcomer, &tx, next_nonce(), req_for(0), Some(invitation(1, now_secs() + 3600, next_nonce()))),
    )
    .await;
    refused(&r, "an invitation names its own seller");

    // A tampered invitation (expiry moved) fails its signature.
    let mut moved = invitation(0, now_secs() + 3600, next_nonce());
    moved["not_after_secs"] = serde_json::json!(now_secs() + 7200);
    let r =
        post_json(&client, port, "/pending/sign", &keyed_open(&newcomer, &tx, next_nonce(), req_for(0), Some(moved)))
            .await;
    refused(&r, "an altered invitation fails its signature");

    // Not a purchase FROM the inviter: the key as the seller.
    let selling = Tx::Sale {
        seller: Party::Key(key),
        buyer: Party::Member(0),
        amount: 10.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let r = post_json(
        &client,
        port,
        "/pending/sign",
        &keyed_open(
            &newcomer,
            &selling,
            next_nonce(),
            req_for(0),
            Some(invitation(0, now_secs() + 3600, next_nonce())),
        ),
    )
    .await;
    refused(&r, "an invitation is to buy from the inviter, not to sell to them");

    // Not a purchase at all.
    let other = Tx::Extend { contract: 0, new_maturity_epoch: 90 };
    let r = post_json(
        &client,
        port,
        "/pending/sign",
        &keyed_open(&newcomer, &other, next_nonce(), req_for(0), Some(invitation(0, now_secs() + 3600, next_nonce()))),
    )
    .await;
    refused(&r, "an invitation opens purchases only");

    // A third required party is not what the inviter agreed to.
    let three = serde_json::json!([{ "Member": 0u64 }, { "Key": key }, { "Member": 2u64 }]);
    let r = post_json(
        &client,
        port,
        "/pending/sign",
        &keyed_open(&newcomer, &tx, next_nonce(), three, Some(invitation(0, now_secs() + 3600, next_nonce()))),
    )
    .await;
    refused(&r, "an invitation names exactly two parties");

    // Bounded: one invitation, reused, opens at most MAX_INVITED_PER_MEMBER
    // entries for the inviter at once; the next is refused while they stand.
    let invite = invitation(0, now_secs() + 3600, next_nonce());
    for i in 0..MAX_INVITED_PER_MEMBER {
        let tx = purchase_from(key, Party::Member(0), 20.0 + i as f64);
        let r = post_json(
            &client,
            port,
            "/pending/sign",
            &keyed_open(&newcomer, &tx, next_nonce(), req_for(0), Some(invite.clone())),
        )
        .await;
        assert_eq!(r["ok"], true, "purchase {i} within the cap: {r}");
    }
    let tx = purchase_from(key, Party::Member(0), 99.0);
    let r =
        post_json(&client, port, "/pending/sign", &keyed_open(&newcomer, &tx, next_nonce(), req_for(0), Some(invite)))
            .await;
    refused(&r, "the cap on open invitations holds");
}

/// **A node signs what it answers when the caller asks, over the exact bytes
/// it answered** (`crate::attest`) — and a wallet recomputing the digest over
/// anything else, a byte of the body, another nonce, the path without its
/// query, verifies nothing.
///
/// Mutation that bites: sign `uri.path()` instead of the path and query, or
/// hash a re-serialised body — the query and the byte-exact checks go red.
#[tokio::test]
async fn a_read_is_signed_over_the_exact_bytes_it_answered_when_the_caller_asks() {
    use crate::attest::{attest_digest, set_fingerprint, ATTEST_HEADER, NONCE_HEADER};
    use ed25519_dalek::{Signature, Verifier};

    let (node, port) = start_solo(dev_genesis(5)).await;
    let signer = SigningKey::from_bytes(&[9u8; 32]);
    let public = signer.verifying_key();
    let held = signer.clone();
    assert!(node
        .attestor
        .set(Box::new(move |_h, d| Some((held.verifying_key().to_bytes(), held.sign(d).to_bytes()))))
        .is_ok());
    let chain = node.lock().replica.state.chain_id.clone();
    let client = reqwest::Client::new();
    let nonce = [5u8; 16];
    let nonce_hex: String = nonce.iter().map(|b| format!("{b:02x}")).collect();

    let res = client
        .get(format!("http://127.0.0.1:{port}/network?probe=1"))
        .header(NONCE_HEADER, &nonce_hex)
        .send()
        .await
        .unwrap();
    let header = res
        .headers()
        .get(ATTEST_HEADER)
        .expect("a read that asked is signed")
        .to_str()
        .unwrap()
        .to_string();
    let body = res.bytes().await.unwrap().to_vec();
    let parts: Vec<&str> = header.split('.').collect();
    let height: u64 = parts[0].parse().unwrap();
    assert_eq!(unhex(parts[1]), public.to_bytes().to_vec(), "signed by the key the attestor holds");
    let sig = Signature::from_slice(&unhex(parts[2])).unwrap();

    let verifies = |path: &str, nonce: &[u8; 16], body: &[u8]| {
        public
            .verify(&attest_digest(&chain, height, "GET", path, nonce, body), &sig)
            .is_ok()
    };
    assert!(verifies("/network?probe=1", &nonce, &body), "the digest the wallet recomputes verifies");
    assert!(!verifies("/network", &nonce, &body), "the query is part of what was asked");
    assert!(!verifies("/network?probe=1", &[6u8; 16], &body), "another nonce is another request");
    let mut tampered = body.clone();
    tampered[1] ^= 1;
    assert!(!verifies("/network?probe=1", &nonce, &tampered), "one byte of the body off");

    // The set a wallet counts signatures with, and its fingerprint.
    let view: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let set = node.lock().replica.live_validator_set();
    assert!(!set.is_empty(), "the dev genesis has validators with consensus keys");
    assert_eq!(view["validator_set"].as_array().unwrap().len(), set.len());
    assert_eq!(view["validator_set_fingerprint"].as_str().unwrap(), crate::block::hex32(&set_fingerprint(&set)));

    // Not asked, not signed: an ordinary read costs nothing.
    let plain = client.get(format!("http://127.0.0.1:{port}/network")).send().await.unwrap();
    assert!(plain.headers().get(ATTEST_HEADER).is_none());

    // A node that validates for nobody signs nothing, asked or not.
    let (_bare, bare_port) = start_solo(dev_genesis(5)).await;
    let res = client
        .get(format!("http://127.0.0.1:{bare_port}/network"))
        .header(NONCE_HEADER, &nonce_hex)
        .send()
        .await
        .unwrap();
    assert!(res.headers().get(ATTEST_HEADER).is_none());
}
