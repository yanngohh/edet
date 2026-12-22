//! Tests of the viewer credential: it is single-use inside its window.

use ed25519_dalek::{Signer, SigningKey};

use edet_state::tx::Tx;

use crate::block::{dev_secret, pubkey_of, SignedTx, DEV_CHAIN_ID};
use crate::serve::auth::{body_digest, viewer_auth_message_for};
use crate::serve::{dev_genesis, Node};

use super::{
    hex_of, next_nonce, now_secs, post_raw, start_solo, unhex, viewer_headers, viewer_headers_over,
    viewer_headers_with, viewer_nonce, TEST_NOT_AFTER_EPOCH,
};

// --- the credential is single-use inside its window -------------------------

/// **A viewer credential read off the wire is worthless.** The same headers
/// twice are 200 then 401: the signature verified both times, and the second
/// presentation is a replay.
///
/// Mutation that bites: drop the `seen.admit` call in `verify_signed_headers`.
/// Both reads then answer 200 and a captured credential is good for the rest
/// of its 60-second window.
#[tokio::test]
async fn a_replayed_viewer_signature_is_refused_inside_its_window() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();

    let headers = viewer_headers(0, 0, "GET", "/members", now_secs());
    let send = || {
        let mut req = client.get(format!("http://127.0.0.1:{port}/members"));
        for (k, v) in &headers {
            req = req.header(*k, v);
        }
        req.send()
    };
    assert_eq!(send().await.expect("get").status(), reqwest::StatusCode::OK);
    let second = send().await.expect("get");
    assert_eq!(second.status(), reqwest::StatusCode::UNAUTHORIZED, "the same credential a second time is a replay");
    assert!(second.text().await.expect("body").contains("replayed"), "and the refusal says which one it is");
}

/// The honest half of the same rule. **Ed25519 is deterministic**, so two
/// reads of one path in one second would carry the identical signature — and
/// the cache above would refuse the second, which is a wallet that stops
/// working. The nonce is what separates them.
///
/// Mutation that bites: drop the nonce from `viewer_auth_message` (and from
/// the helper), and this fails on the second read.
#[tokio::test]
async fn two_reads_in_one_second_carry_different_signatures() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();

    let ts = now_secs();
    let a = viewer_headers(0, 0, "GET", "/members", ts);
    let b = viewer_headers(0, 0, "GET", "/members", ts);
    let sig = |h: &Vec<(&'static str, String)>| {
        h.iter()
            .find(|(k, _)| *k == "x-edet-viewer-sig")
            .map(|(_, v)| v.clone())
            .unwrap()
    };
    assert_ne!(sig(&a), sig(&b), "a fresh nonce is what makes two identical requests two credentials");

    for headers in [&a, &b] {
        let mut req = client.get(format!("http://127.0.0.1:{port}/members"));
        for (k, v) in headers {
            req = req.header(*k, v);
        }
        assert_eq!(req.send().await.expect("get").status(), reqwest::StatusCode::OK, "both honest reads are served");
    }
}

/// A credential with no nonce is malformed rather than accepted — otherwise
/// the version bump would be optional and an old client would keep minting
/// replayable credentials.
#[tokio::test]
async fn a_credential_without_a_nonce_is_refused() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();

    for nonce in ["", "not-hex-at-all-not-hex-at-all-xx", "00"] {
        let headers = viewer_headers_with(0, 0, "GET", "/members", b"", now_secs(), nonce);
        let mut req = client.get(format!("http://127.0.0.1:{port}/members"));
        for (k, v) in &headers {
            if k == &"x-edet-viewer-nonce" && nonce.is_empty() {
                continue;
            }
            req = req.header(*k, v);
        }
        assert_eq!(
            req.send().await.expect("get").status(),
            reqwest::StatusCode::UNAUTHORIZED,
            "a nonce of {nonce:?} must not authenticate"
        );
    }
}

/// A read that is a POST is single-use the same way: `/tx/check` discloses a
/// party's verdict and spends a party's dry-run bucket, so a captured one
/// presented again would read the verdict anew and drain the bucket it names.
///
/// Mutation that bites: verify the POST reads through a path that skips
/// `seen.admit`; the second presentation answers 200.
#[tokio::test]
async fn a_signed_dry_run_is_single_use_too() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();
    let stx = SignedTx {
        tx: Tx::MarkExpired { contract: 0 },
        nonce: next_nonce(),
        not_after_epoch: TEST_NOT_AFTER_EPOCH,
        signers: vec![pubkey_of(&dev_secret(0))],
        signatures: vec![],
    };
    let body = serde_json::to_vec(&stx).expect("json");
    let headers = viewer_headers_over(0, 0, "POST", "/tx/check", &body, now_secs());
    let send = || post_raw(&client, port, "/tx/check", &body, false, headers.clone());
    assert_eq!(send().await.status(), reqwest::StatusCode::OK, "the first presentation is answered");
    assert_eq!(
        send().await.status(),
        reqwest::StatusCode::UNAUTHORIZED,
        "and the same signed request cannot be answered twice"
    );
}

/// A node that holds the consensus key `key` and no other, as a validator's
/// ring does (`engine_node`).
fn holds_only(node: &Node, key: [u8; 32]) {
    assert!(node.holds_key.set(Box::new(move |asked| *asked == key)).is_ok());
}

/// A read credential for founder `member`, bound to the node holding `node`.
fn viewer_headers_for_node(
    member: u64,
    secret_id: u8,
    node: [u8; 32],
    method: &str,
    path: &str,
    ts: u64,
) -> Vec<(&'static str, String)> {
    let nonce = viewer_nonce();
    let sk = SigningKey::from_bytes(&dev_secret(secret_id));
    let message = viewer_auth_message_for(DEV_CHAIN_ID, Some(&node), method, path, &body_digest(b""), ts, &nonce);
    vec![
        ("x-edet-viewer", member.to_string()),
        ("x-edet-viewer-sig", hex_of(&sk.sign(&message).to_bytes())),
        ("x-edet-viewer-ts", ts.to_string()),
        ("x-edet-viewer-nonce", nonce),
        ("x-edet-viewer-node", hex_of(&node)),
    ]
}

/// **A credential names the node it is for.** One signed read is spent at the
/// node that takes it first, but each node keeps its own replay cache, so a
/// credential read off the wire and presented at every other validator inside
/// its window would be fresh at each of them and charged to its holder at each.
/// Bound to node A's consensus key, it is refused at node B and at a node that
/// holds no key, before its signature is checked and with nothing spent, and A
/// still takes the honest original once. The binding is inside the signature:
/// taking the line off, or naming B's key instead, is a bad signature.
///
/// Mutation that bites: let `Credential::check_node` pass whatever key a
/// credential names, or sign the node line as empty in
/// `viewer_auth_message_for`; B answers 200.
#[tokio::test]
async fn a_credential_for_one_node_is_refused_at_another() {
    let (a, port_a) = start_solo(dev_genesis(5)).await;
    let (b, port_b) = start_solo(dev_genesis(5)).await;
    let (follower, port_f) = start_solo(dev_genesis(5)).await;
    let (key_a, key_b) = ([0xA1u8; 32], [0xB2u8; 32]);
    holds_only(&a, key_a);
    holds_only(&b, key_b);
    let client = reqwest::Client::new();

    let headers = viewer_headers_for_node(0, 0, key_a, "GET", "/members", now_secs());
    let send = |port: u16, headers: Vec<(&'static str, String)>| {
        let mut req = client.get(format!("http://127.0.0.1:{port}/members"));
        for (k, v) in headers {
            req = req.header(k, v);
        }
        async move { req.send().await.expect("get") }
    };
    for port in [port_b, port_f] {
        let refused = send(port, headers.clone()).await;
        assert_eq!(
            refused.status(),
            reqwest::StatusCode::UNAUTHORIZED,
            "a credential bound to another node's key is refused at this one"
        );
        assert!(refused.text().await.expect("body").contains("another node"), "and the refusal says which");
    }
    let sig: [u8; 64] = unhex(&headers.iter().find(|(k, _)| *k == "x-edet-viewer-sig").expect("sig").1)
        .try_into()
        .expect("64 bytes");
    for node in [&b, &follower] {
        assert!(
            !node.lock().reads.seen().holds(&sig),
            "a credential for another node is not entered in this one's cache"
        );
    }
    let unbound: Vec<_> = headers.iter().filter(|(k, _)| *k != "x-edet-viewer-node").cloned().collect();
    assert_eq!(
        send(port_a, unbound).await.status(),
        reqwest::StatusCode::UNAUTHORIZED,
        "the node line is signed: taking it off is a bad signature"
    );
    let renamed: Vec<_> = headers
        .iter()
        .map(|(k, v)| if *k == "x-edet-viewer-node" { (*k, hex_of(&key_b)) } else { (*k, v.clone()) })
        .collect();
    assert_eq!(
        send(port_b, renamed).await.status(),
        reqwest::StatusCode::UNAUTHORIZED,
        "and so is naming the node it reaches instead"
    );
    assert_eq!(
        send(port_a, headers.clone()).await.status(),
        reqwest::StatusCode::OK,
        "the node it names takes it: the refusals elsewhere spent nothing"
    );
    assert_eq!(send(port_a, headers).await.status(), reqwest::StatusCode::UNAUTHORIZED, "once");
}
