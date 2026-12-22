//! Tests of the node lock, the gossip surface, a body's price and a page's credential.

use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};

use edet_state::tx::Tx;
use edet_state::types::Party;

use crate::block::{dev_secret, pubkey_of, sign_tx, tx_digest, SignedTx, DEV_CHAIN_ID};
use crate::serve::core::{source_key, GOSSIP_BUCKET_CAPACITY};
use crate::serve::pending::decline_message;
use crate::serve::{dev_genesis, DEFAULT_IPV6_SOURCE_PREFIX};

use super::{
    free_listener, next_nonce, now_secs, opened, p2p_headers, post_json, post_p2p, post_raw, sign_as_validator,
    sign_pending, signed_check, solo_cfg, start_on, start_solo, thirty_two_claimed_signers, viewer_headers,
    viewer_headers_over, TEST_NOT_AFTER_EPOCH,
};

// --- the node lock, the gossip surface, a body's price, a page's credential ---

/// **No signature is verified under the node lock**, the lock every commit
/// needs. A signed dry run claiming thirty-two signers, a co-signature and a
/// decline each verify off it: the lock is held to read what a signature is
/// checked against and to write what it admits, never while a curve operation
/// runs. Counted rather than timed (`driver::lock_probe`): a measurement on
/// this box is a ratio, and the count is the claim.
///
/// Mutation that bites: verify the dry run's claimed signers under the lock
/// (`check_tx_prepare(&mut node.lock(), &tx, verify.verify())`, whose argument
/// runs once the guard is taken); thirty-one verifications land under it.
#[tokio::test]
async fn no_signature_is_verified_under_the_node_lock() {
    use crate::serve::driver::lock_probe;
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();
    let (verified, under) = lock_probe::counts();

    let res = signed_check(&client, port, &thirty_two_claimed_signers()).await;
    assert_eq!(res.status(), reqwest::StatusCode::OK);
    let verdict = opened(res, &dev_secret(0)).await;
    assert_eq!(verdict["ok"].as_bool(), Some(false), "the dry run ran to a verdict: {verdict}");

    let tx = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 12.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let nonce = next_nonce();
    let opened_entry =
        post_json(&client, port, "/pending/sign", &sign_pending(0, &tx, nonce, TEST_NOT_AFTER_EPOCH)).await;
    assert_eq!(opened_entry["ok"], true, "{opened_entry}");
    let digest = tx_digest(DEV_CHAIN_ID, &tx, &nonce, TEST_NOT_AFTER_EPOCH).expect("digest");
    let decliner = SigningKey::from_bytes(&dev_secret(1));
    let declined = post_json(
        &client,
        port,
        "/pending/decline",
        &serde_json::json!({
            "digest": crate::block::hex32(&digest),
            "signer": decliner.verifying_key().to_bytes(),
            "signature": decliner.sign(&decline_message(&digest)).to_bytes().to_vec(),
        }),
    )
    .await;
    assert_eq!(declined["ok"], true, "{declined}");

    let (verified_after, under_after) = lock_probe::counts();
    assert!(
        verified_after - verified >= 34,
        "the probe must make the node verify: thirty-one claimed signers, the credential, the co-signature, the \
         decline ({} verifications)",
        verified_after - verified
    );
    assert_eq!(under_after, under, "a signature was verified under the node lock");
}

/// **A party out of dry runs costs the node no verification.** The token is
/// taken before the claimed signers are verified and before anything sealed
/// is read, so a party that has spent its bucket is answered 429 for the price
/// of its own credential, however many signatures its envelope claims.
///
/// Mutation that bites: take the dry-run token after `counted_signers`; the
/// throttled request below verifies thirty-one claimed signatures first.
#[tokio::test]
async fn a_party_out_of_dry_runs_costs_the_node_no_verification() {
    use crate::serve::driver::lock_probe;
    let (node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();
    node.lock().exhaust_dry_runs(0);
    let (verified, _) = lock_probe::counts();
    let res = signed_check(&client, port, &thirty_two_claimed_signers()).await;
    assert_eq!(res.status(), reqwest::StatusCode::TOO_MANY_REQUESTS);
    let (verified_after, _) = lock_probe::counts();
    assert_eq!(verified_after - verified, 1, "the credential's own signature, and none of the thirty-one it claims");
}

/// **The gossip surface is metered: what nobody in the set signed spends its
/// source's bucket, and a validator's post its own.** `/p2p/tx` verifies up to
/// `MAX_SIGNERS` signatures a request like `/tx`, so a post is priced like
/// `/tx`, by the bytes that arrive. Unsigned heavy posts from one source are
/// refused unchecked once its gossip bucket is spent; another source has its
/// own; and a validator's signed post from that other source spends the
/// validator's bucket and nothing of the source's.
///
/// Mutation that bites: leave `/p2p/*` unmetered (`meter` answering `Free`),
/// or charge nothing for a refusal before the signature check; the flood
/// below is never refused.
#[tokio::test]
async fn the_gossip_surface_is_metered_per_source_and_per_validator() {
    let (listener, port) = free_listener();
    let mut c = solo_cfg(port);
    c.trust_forwarded_for = true;
    let node = start_on(listener, c, dev_genesis(5)).await;
    sign_as_validator(&node, 0);
    // At 256 tokens a second, a second's stall in the flood moves the
    // refusal three posts later.
    node.lock().freeze_limiters();
    let client = reqwest::Client::new();
    // Sixty thousand bytes: about eighty tokens of a budget of 1,024.
    let heavy = format!(r#"{{"kind":"Tx","pad":"{}"}}"#, "x".repeat(60_000)).into_bytes();
    let mut statuses = Vec::new();
    for _ in 0..20 {
        statuses.push(
            post_p2p(&client, port, "/p2p/tx", &heavy, &[], Some("203.0.113.7"))
                .await
                .0
                .as_u16(),
        );
    }
    let refused = statuses.iter().position(|&s| s == 429).expect("the flood is refused");
    assert!((10..=16).contains(&refused), "priced by its body against its source's budget: {statuses:?}");
    assert_ne!(
        post_p2p(&client, port, "/p2p/tx", &heavy, &[], Some("203.0.113.8"))
            .await
            .0
            .as_u16(),
        429,
        "another source has its own"
    );
    let signed = p2p_headers(crate::block::dev_consensus_secret(1), "/p2p/tx", &heavy, None);
    assert_ne!(
        post_p2p(&client, port, "/p2p/tx", &heavy, &signed, Some("203.0.113.9"))
            .await
            .0
            .as_u16(),
        429,
        "a validator's post is checked"
    );
    let source = source_key("203.0.113.9".parse().unwrap(), DEFAULT_IPV6_SOURCE_PREFIX);
    assert!(node.lock().allow_gossip_cost(&source, GOSSIP_BUCKET_CAPACITY), "and spent nothing of its source's bucket");
}

/// One `POST /tx` whose body travels chunked, with no `Content-Length`, over
/// a fresh connection: the status the node answers.
fn post_chunked(port: u16, body: &[u8]) -> u16 {
    use std::io::{Read, Write};
    let mut sock = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
    sock.set_read_timeout(Some(Duration::from_secs(10))).expect("timeout");
    let head = format!(
        "POST /tx HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
    );
    // Writes may fail once the node has answered and closed (a body past the
    // cap is refused before it is all sent); the status line is the answer.
    let _ = sock.write_all(head.as_bytes());
    for chunk in body.chunks(4096) {
        let _ = sock.write_all(format!("{:x}\r\n", chunk.len()).as_bytes());
        let _ = sock.write_all(chunk);
        let _ = sock.write_all(b"\r\n");
    }
    let _ = sock.write_all(b"0\r\n\r\n");
    let mut answer = Vec::new();
    let _ = sock.read_to_end(&mut answer);
    let line = String::from_utf8_lossy(&answer).lines().next().unwrap_or_default().to_string();
    line.split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .expect("a status line")
}

/// **A body is priced on the bytes that arrived, however it was framed.** The
/// price of `/tx` is its body's size (the signers it can carry), and was read
/// off `Content-Length`: a chunked body carries none, and sixty kilobytes were
/// charged one token. Read under the transport cap and charged on its length,
/// two of them spend a source's whole budget.
///
/// Mutation that bites: price from the `Content-Length` header again; every
/// chunked request below is charged one token and none is refused.
#[tokio::test]
async fn a_chunked_body_is_priced_by_the_bytes_that_arrived() {
    let (node, port) = start_solo(dev_genesis(5)).await;
    // Two posts leave the bucket near −40; a second and a half of refill
    // would answer the third.
    node.lock().freeze_limiters();
    let body = format!(r#"{{"pad":"{}"}}"#, "x".repeat(60_000)).into_bytes();
    let statuses = tokio::task::spawn_blocking(move || (0..3).map(|_| post_chunked(port, &body)).collect::<Vec<_>>())
        .await
        .expect("join");
    assert!(statuses[..2].iter().all(|&s| s != 429), "the budget's first two are answered: {statuses:?}");
    assert_eq!(statuses[2], 429, "and the third is refused, each having cost what it carried: {statuses:?}");
    let oversized = format!(r#"{{"pad":"{}"}}"#, "x".repeat(70_000)).into_bytes();
    let (_fresh, fresh_port) = start_solo(dev_genesis(5)).await;
    let status = tokio::task::spawn_blocking(move || post_chunked(fresh_port, &oversized))
        .await
        .expect("join");
    assert_eq!(status, 413, "and past the transport cap it is refused unread");
}

/// **A signed page cannot be re-pointed on the wire.** The credential binds
/// the request target, its query too: signed over the path alone, a reader of
/// the wire rewrote `?after=` under a credential that still verified, spending
/// it, and the honest original was then refused as a replay.
///
/// Mutation that bites: verify the credential over `uri.path()`; the rewritten
/// request is answered and the original refused.
#[tokio::test]
async fn a_signed_page_rewritten_on_the_wire_is_refused_and_the_original_still_answered() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();
    let headers = viewer_headers(0, 0, "GET", "/members?after=1&limit=2", now_secs());
    let get = |target: &str| {
        let mut req = client.get(format!("http://127.0.0.1:{port}{target}"));
        for (k, v) in &headers {
            req = req.header(*k, v);
        }
        req.send()
    };
    let rewritten = get("/members?after=3&limit=2").await.expect("get");
    assert_eq!(rewritten.status(), reqwest::StatusCode::UNAUTHORIZED, "another page is another target");
    let original = get("/members?after=1&limit=2").await.expect("get");
    assert_eq!(original.status(), reqwest::StatusCode::OK, "and the credential was not spent by it");
    let page = opened(original, &dev_secret(0)).await;
    assert_eq!(page["members"][0]["id"].as_u64(), Some(2), "the page that was asked for: {page}");
}

/// **A signed dry run cannot be moved onto another draft on the wire.** The
/// credential binds the body: signed over the method and target alone, a hop
/// on the plain-HTTP path put another draft under a `/tx/check` credential it
/// read, spending it and the party's dry run on that draft, and the honest
/// original was then refused as a replay.
///
/// Mutation that bites: leave the body's digest out of
/// `auth::viewer_auth_message`; the swapped draft is answered and the original
/// refused.
#[tokio::test]
async fn a_dry_run_moved_onto_another_draft_on_the_wire_is_refused_and_the_original_still_answered() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();
    let sale = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 30.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let asked =
        sign_tx(DEV_CHAIN_ID, sale, next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(0), dev_secret(1)]).expect("sign");
    let swapped = SignedTx {
        tx: Tx::MarkExpired { contract: 0 },
        nonce: next_nonce(),
        not_after_epoch: TEST_NOT_AFTER_EPOCH,
        signers: vec![pubkey_of(&dev_secret(0))],
        signatures: vec![],
    };
    let asked_body = serde_json::to_vec(&asked).expect("json");
    let headers = viewer_headers_over(0, 0, "POST", "/tx/check", &asked_body, now_secs());

    let swapped_body = serde_json::to_vec(&swapped).expect("json");
    let moved = post_raw(&client, port, "/tx/check", &swapped_body, false, headers.clone()).await;
    assert_eq!(moved.status(), reqwest::StatusCode::UNAUTHORIZED, "another draft is another body");
    let original = post_raw(&client, port, "/tx/check", &asked_body, false, headers).await;
    assert_eq!(original.status(), reqwest::StatusCode::OK, "and the credential was not spent by it");
    let verdict = opened(original, &dev_secret(0)).await;

    // And it is the verdict on the draft that was asked about: what a fresh
    // credential over that draft is answered, never what the other one is.
    let again = opened(signed_check(&client, port, &asked).await, &dev_secret(0)).await;
    let other = opened(signed_check(&client, port, &swapped).await, &dev_secret(0)).await;
    assert_ne!(again, other, "the two drafts must answer apart, or the probe proves nothing: {again}");
    assert_eq!(verdict, again, "the dry run ran on the draft its credential was signed over");
}
