//! Tests of sealing: a signed read is answered sealed to its viewer, and a submission
//! travels sealed to the validator.

use ed25519_dalek::{Signer, SigningKey};

use edet_state::tx::Tx;
use edet_state::types::Party;

use crate::block::{dev_secret, pubkey_of, sign_tx, DEV_CHAIN_ID};
use crate::serve::dev_genesis;
use crate::serve::sealed::{agree, open_with, pad_json, seal, SealError, PAD_FLOOR, SEALED_HEADER};

use super::{
    next_nonce, now_secs, opened, post_json, post_raw, sign_pending, signed_check, start_solo,
    thirty_two_claimed_signers, unhex, viewer_headers, viewer_headers_over, TEST_NOT_AFTER_EPOCH,
};

// --- a signed read is answered sealed to its viewer --------------------------

/// **Whatever a signed read asks, its answer is sealed to the key that signed
/// it; an anonymous read is answered in the clear.** A member's own record, a
/// public listing, the governed parameters and a lookup that resolves nobody
/// are all sealed, so the body says nothing to an observer of the wire; the
/// status and the length stay in the clear (see
/// `a_sealed_answer_shows_its_status_and_length_and_only_a_get_is_attested`).
///
/// Mutation that bites: drop `SealTo::name` from `Viewer`'s extractor, or the
/// `seal_answer` layer; every answer below comes back in the clear.
#[tokio::test]
async fn a_signed_read_is_answered_sealed_to_the_key_that_signed_it() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();
    let key0 = crate::block::hex32(&pubkey_of(&dev_secret(0)));

    for path in ["/member/0", "/members", "/params", "/whois/00"] {
        let mut req = client.get(format!("http://127.0.0.1:{port}{path}"));
        for (k, v) in viewer_headers(0, 0, "GET", path, now_secs()) {
            req = req.header(k, v);
        }
        let res = req.send().await.expect("get");
        assert_eq!(res.status(), reqwest::StatusCode::OK, "{path}");
        let raw = res.bytes().await.expect("body");
        let envelope: serde_json::Value = serde_json::from_slice(&raw).expect("an envelope is json");
        assert_eq!(envelope["sealed"], "v1", "{path} is sealed: {envelope}");
        assert_eq!(envelope["to"], key0, "to the key that signed the read");
        let plain = open_with(DEV_CHAIN_ID, &raw, &SigningKey::from_bytes(&dev_secret(0))).expect("opens");
        let body: serde_json::Value = serde_json::from_slice(&plain).expect("the answer inside is json");
        assert!(!body.is_null(), "{path}");
        assert_eq!(
            open_with(DEV_CHAIN_ID, &raw, &SigningKey::from_bytes(&dev_secret(1))),
            Err(SealError::NotMine),
            "and no other key opens it"
        );
    }

    let anon = client
        .get(format!("http://127.0.0.1:{port}/members"))
        .send()
        .await
        .expect("get");
    assert!(anon.headers().get(SEALED_HEADER).is_none(), "an anonymous read is answered in the clear");
    let rows: serde_json::Value = anon.json().await.expect("json");
    assert!(rows.is_array(), "{rows}");
}

/// **A validator signs the envelope as it was served**, so a wallet checks the
/// attestation on the bytes that arrived and only then opens them; the answer
/// inside is not what was signed. Two nodes' envelopes for one answer differ,
/// which is why a wallet compares what it opened (`vouch.ts::confirmedRead`).
///
/// Mutation that bites: put `seal_answer` outside `attest_answer`; the
/// attestation then covers the plaintext and fails over the bytes served.
#[tokio::test]
async fn a_sealed_answer_is_attested_as_it_was_served() {
    use crate::attest::{attest_digest, ATTEST_HEADER, NONCE_HEADER};
    use ed25519_dalek::{Signature, Verifier};

    let (node, port) = start_solo(dev_genesis(5)).await;
    let signer = SigningKey::from_bytes(&[9u8; 32]);
    let public = signer.verifying_key();
    assert!(node
        .attestor
        .set(Box::new(move |_h, d| Some((signer.verifying_key().to_bytes(), signer.sign(d).to_bytes()))))
        .is_ok());
    let client = reqwest::Client::new();
    let nonce = [6u8; 16];
    let nonce_hex: String = nonce.iter().map(|b| format!("{b:02x}")).collect();

    let mut req = client
        .get(format!("http://127.0.0.1:{port}/member/0"))
        .header(NONCE_HEADER, &nonce_hex);
    for (k, v) in viewer_headers(0, 0, "GET", "/member/0", now_secs()) {
        req = req.header(k, v);
    }
    let res = req.send().await.expect("get");
    let header = res.headers().get(ATTEST_HEADER).expect("signed").to_str().unwrap().to_string();
    let raw = res.bytes().await.unwrap().to_vec();
    let parts: Vec<&str> = header.split('.').collect();
    let height: u64 = parts[0].parse().unwrap();
    let sig = Signature::from_slice(&unhex(parts[2])).unwrap();
    let verifies = |body: &[u8]| {
        public
            .verify(&attest_digest(DEV_CHAIN_ID, height, "GET", "/member/0", &nonce, body), &sig)
            .is_ok()
    };
    assert!(verifies(&raw), "the attestation covers the envelope served");
    let plain = open_with(DEV_CHAIN_ID, &raw, &SigningKey::from_bytes(&dev_secret(0))).expect("opens");
    assert!(!verifies(&plain), "and not the answer inside it");
}

/// **Sealing hides a body, not the fact of a read: the status and the length
/// of a sealed answer stay in the clear, and only a GET is attested.** A
/// signed read of a member and a signed read that is refused (404) are told
/// apart by the status; the length is the body's size class, a power of two
/// over a floor (`sealed::pad_json`, and `a_padded_answer_hides_what_its_length_said`
/// for what that hides); and a POST that carries an attestation nonce comes back sealed with no
/// attestation, since `attest_answer` signs GET only.
///
/// Mutation that bites: sign a POST in `attest_answer` (drop its `GET` test);
/// the dry run's answer then carries a signature.
#[tokio::test]
async fn a_sealed_answer_shows_its_status_and_length_and_only_a_get_is_attested() {
    use crate::attest::{ATTEST_HEADER, NONCE_HEADER};

    let (node, port) = start_solo(dev_genesis(5)).await;
    let signer = SigningKey::from_bytes(&[9u8; 32]);
    assert!(node
        .attestor
        .set(Box::new(move |_h, d| Some((signer.verifying_key().to_bytes(), signer.sign(d).to_bytes()))))
        .is_ok());
    let client = reqwest::Client::new();
    let nonce_hex: String = [6u8; 16].iter().map(|b| format!("{b:02x}")).collect();

    let signed_get = |path: &'static str| {
        let mut req = client
            .get(format!("http://127.0.0.1:{port}{path}"))
            .header(NONCE_HEADER, nonce_hex.clone());
        for (k, v) in viewer_headers(0, 0, "GET", path, now_secs()) {
            req = req.header(k, v);
        }
        async move {
            let res = req.send().await.expect("get");
            let status = res.status();
            let sealed = res.headers().get(SEALED_HEADER).is_some();
            let attested = res.headers().get(ATTEST_HEADER).is_some();
            let raw = res.bytes().await.expect("body");
            (status, sealed, attested, raw)
        }
    };
    let (found, found_sealed, _, found_raw) = signed_get("/member/0").await;
    let (missing, _, _, _) = signed_get("/corridors/nowhere").await;
    let (_, params_sealed, _, params_raw) = signed_get("/params").await;
    assert!(found_sealed && params_sealed, "signed answers are sealed");
    assert_eq!(found, reqwest::StatusCode::OK);
    assert_ne!(found, missing, "yet the status is in the clear: {missing}");
    // The length is in the clear too, and says the body's size class: each
    // envelope is its padded body, a power of two, in a frame of one size.
    let class = |raw: &[u8]| {
        let plain = open_with(DEV_CHAIN_ID, raw, &SigningKey::from_bytes(&dev_secret(0))).expect("opens");
        assert!(plain.len().is_power_of_two() && plain.len() >= PAD_FLOOR, "{}", plain.len());
        (plain.len(), raw.len() - 2 * plain.len())
    };
    let ((found_class, found_frame), (params_class, params_frame)) = (class(&found_raw), class(&params_raw));
    assert_eq!(found_frame, params_frame, "the length says the size class ({found_class}, {params_class}) and no more");

    let body = serde_json::to_vec(&thirty_two_claimed_signers()).expect("json");
    let mut headers = viewer_headers_over(0, 0, "POST", "/tx/check", &body, now_secs());
    headers.push((NONCE_HEADER, nonce_hex.clone()));
    let res = post_raw(&client, port, "/tx/check", &body, false, headers).await;
    assert_eq!(res.status(), reqwest::StatusCode::OK, "a dry run is answered");
    assert!(res.headers().get(SEALED_HEADER).is_some(), "a signed POST answer is sealed");
    assert!(res.headers().get(ATTEST_HEADER).is_none(), "and is not attested: no validator vouches for it");
    let (_, _, get_attested, _) = signed_get("/member/0").await;
    assert!(get_attested, "while the same node attests a GET");
}

/// **A sealed answer's length says the size class of its body and no more.**
/// The envelope is hex of the box, so before the body was padded its length was
/// the body's to the byte, and an observer of the wire told from it that a
/// member's queue was empty or held a draft (28 bytes, then 403 more a
/// draft), that a scanned address was a member's (15 bytes, then 67), that a
/// dry run passed or was refused (about 100 bytes either way), and how many
/// contracts a member's own record held (1,014 bytes bare, about 355 more
/// each).
/// Padded to the next power of two over a floor of 512, an empty queue and a
/// queue of one draft, a member and nobody, a draft that passes and one
/// refused come back the same length, and the answer inside is the same
/// document; the size class shows where a body outgrows its power of two (a
/// second draft, a member's record from bare to one contract, a third).
///
/// Mutation that bites: take the padding out of `seal_answer` or the floor
/// out of `padded_len`; the queue's emptiness is told by its length again.
#[tokio::test]
async fn a_padded_answer_hides_what_its_length_said() {
    let (node, port) = start_solo(dev_genesis(5)).await;
    {
        // A dry run runs on the wall clock's epoch, so the ledger stands on it.
        let mut core = node.lock();
        core.freeze_limiters();
        let today = edet_kernel::constants::epoch_at(now_secs());
        // A block advances the epoch by at most `MAX_EPOCH_ADVANCE_PER_BLOCK`.
        while core.replica.state.epoch < today {
            core.replica.state.begin_block(now_secs());
        }
        core.moved();
    }
    let window = edet_kernel::constants::epoch_at(now_secs()) + 10;
    let client = reqwest::Client::new();
    let get = |path: String| {
        let client = client.clone();
        async move {
            let mut req = client.get(format!("http://127.0.0.1:{port}{path}"));
            for (k, v) in viewer_headers(0, 0, "GET", &path, now_secs()) {
                req = req.header(k, v);
            }
            let raw = req.send().await.expect("get").bytes().await.expect("body");
            let plain = open_with(DEV_CHAIN_ID, &raw, &SigningKey::from_bytes(&dev_secret(0))).expect("opens");
            // What the answer says, and what it weighs on the wire.
            let said: serde_json::Value = serde_json::from_slice(&plain).expect("the padded answer is still json");
            (raw.len(), plain.len(), said)
        }
    };

    // The queue: empty, then one draft (431 bytes unpadded), then a second
    // that outgrows the floor.
    let (empty_wire, empty_plain, empty) = get("/pending/0".into()).await;
    assert_eq!(empty, serde_json::json!({ "awaiting_me": [], "mine": [] }));
    assert_eq!(empty_plain, PAD_FLOOR, "the floor is what a small answer weighs");
    let tx = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 30.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    for drafts in 1..=2 {
        let r = post_json(&client, port, "/pending/sign", &sign_pending(0, &tx, next_nonce(), window)).await;
        assert_eq!(r["completed"], false, "{r}");
        let (wire, plain, said) = get("/pending/0".into()).await;
        assert_eq!(said["mine"].as_array().map(Vec::len), Some(drafts), "{said}");
        if drafts == 1 {
            assert_eq!(wire, empty_wire, "a draft weighs what an empty queue weighs");
        } else {
            assert!(wire > empty_wire && plain == 2 * PAD_FLOOR, "a second outgrows the floor: {plain}");
        }
    }

    // A lookup that resolves a member, and one that resolves nobody.
    let address = |key: &[u8; 32]| -> String {
        edet_state::State::address_of(DEV_CHAIN_ID, key)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let (member, _, found) = get(format!("/whois/{}", address(&pubkey_of(&dev_secret(1))))).await;
    let (nobody, _, none) = get(format!("/whois/{}", address(&[9u8; 32]))).await;
    assert!(found["member"].is_u64() && none["member"].is_null(), "{found} {none}");
    assert_eq!(member, nobody, "a member and nobody weigh the same");

    // A dry run that passes and one the ledger refuses (its window closed).
    let draft = |window: u64| {
        sign_tx(
            DEV_CHAIN_ID,
            Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Member(0),
                amount: 30.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            next_nonce(),
            window,
            &[dev_secret(0), dev_secret(1)],
        )
        .expect("sign")
    };
    let mut checked = Vec::new();
    for window in [window, 1] {
        let res = signed_check(&client, port, &draft(window)).await;
        let raw = res.bytes().await.expect("body");
        let plain = open_with(DEV_CHAIN_ID, &raw, &SigningKey::from_bytes(&dev_secret(0))).expect("opens");
        let said: serde_json::Value = serde_json::from_slice(&plain).expect("json");
        checked.push((raw.len(), said));
    }
    assert_eq!(checked[0].1["ok"], true, "{}", checked[0].1);
    assert_eq!(checked[1].1["ok"], false, "{}", checked[1].1);
    assert_eq!(checked[0].0, checked[1].0, "a draft that passes and one that is refused weigh the same");

    // A member's own record as contracts open: bare (1,014 bytes unpadded,
    // the class of 1,024), then one and two (1,370 and 1,725, the class of
    // 2,048), then a third (2,082) and a fourth that outgrow it. Measured as
    // the answer's compact JSON; the member's own count and pending exit are
    // in each.
    let (key0, key1) = (pubkey_of(&dev_secret(0)), pubkey_of(&dev_secret(1)));
    let (bare, bare_plain, _) = get("/member/0".into()).await;
    assert_eq!(bare_plain, 1024, "a bare record is its own class");
    let mut one = None;
    for opened in 1..=4u8 {
        {
            let mut core = node.lock();
            edet_state::apply(
                &mut core.replica.state,
                Tx::Sale {
                    seller: Party::Member(1),
                    buyer: Party::Member(0),
                    amount: 40.0 + f64::from(opened),
                    maturity_epochs: 30,
                    arb: None,
                    offline: None,
                },
                [60 + opened; 32],
                window,
                &[key0, key1],
                now_secs(),
            )
            .expect("a sale");
            core.moved();
        }
        let (wire, plain, _) = get("/member/0".into()).await;
        match (opened, one) {
            (1, _) => {
                assert!(wire > bare && plain == 2048, "one contract is the next class: {plain}");
                one = Some(wire);
            }
            (2, Some(first)) => assert_eq!(wire, first, "{opened} open contracts weigh what one weighs"),
            _ => assert!(Some(wire) > one && plain == 4096, "a third outgrows its class: {plain}"),
        }
    }
}
// --- a submission travels sealed to the validator ---------------------------

/// **A submission sealed to the validator's consensus key is opened by the
/// key ring and taken like a plain one; a body sealed to a key the node does
/// not hold is refused, and a node that holds none refuses every sealed body
/// and takes the plain one.** The purchase's amount crosses the wire only as
/// ciphertext, and a dry run sealed the same way answers its party sealed back.
///
/// Mutation that bites: read a sealed body as plain JSON, or fall through to
/// the clear when it does not open; the first is refused as malformed, the
/// second takes the stranger's envelope as nothing and answers 422.
#[tokio::test]
async fn a_submission_sealed_to_the_validators_key_is_taken_and_one_to_another_key_is_refused() {
    let (node, port) = start_solo(dev_genesis(5)).await;
    let consensus = SigningKey::from_bytes(&[0x5c; 32]);
    let ours = consensus.verifying_key().to_bytes();
    assert!(node
        .agreement
        .set(Box::new(move |to, epk| (*to == ours).then(|| agree(&consensus, epk)).flatten()))
        .is_ok());
    let client = reqwest::Client::new();

    let tx = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 30.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let good = sign_tx(DEV_CHAIN_ID, tx.clone(), next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(0), dev_secret(1)])
        .expect("sign");
    // Padded to a power of two as the wallet pads what it submits
    // (`sealed::pad_json`): trailing spaces are no part of the document.
    let body = pad_json(serde_json::to_vec(&good).expect("json"));
    assert!(body.len().is_power_of_two() && body.len() >= PAD_FLOOR);
    let sealed = seal(DEV_CHAIN_ID, &ours, &body).expect("seal");
    assert!(!String::from_utf8_lossy(&sealed).contains("Sale"), "nothing of the purchase in the clear");
    let res = post_raw(&client, port, "/tx", &sealed, true, vec![]).await;
    assert_eq!(res.status(), reqwest::StatusCode::OK);
    let answer: serde_json::Value = res.json().await.expect("json");
    assert_eq!(answer["queued"], true, "{answer}");
    assert_eq!(answer["hash"].as_str(), Some(crate::block::hex32(&good.hash().expect("hash")).as_str()));

    // A dry run sealed the same way, as its party: opened, answered, and the
    // answer sealed back to the party's key.
    let check = sign_tx(DEV_CHAIN_ID, tx.clone(), next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(0), dev_secret(1)])
        .expect("sign");
    let sealed_check = seal(DEV_CHAIN_ID, &ours, &pad_json(serde_json::to_vec(&check).expect("json"))).expect("seal");
    let res = post_raw(
        &client,
        port,
        "/tx/check",
        &sealed_check,
        true,
        // Over the envelope, the bytes on the wire: a hop that put another
        // envelope under it would be refused before anything is opened.
        viewer_headers_over(0, 0, "POST", "/tx/check", &sealed_check, now_secs()),
    )
    .await;
    let verdict = opened(res, &dev_secret(0)).await;
    assert!(verdict.get("ok").is_some(), "the party gets its verdict: {verdict}");

    // A credential over what the envelope opens to is over other bytes than
    // the wire's, and is refused: the digest is taken before anything opens.
    let plain = serde_json::to_vec(&check).expect("json");
    let resealed = seal(DEV_CHAIN_ID, &ours, &plain).expect("seal");
    let res = post_raw(
        &client,
        port,
        "/tx/check",
        &resealed,
        true,
        viewer_headers_over(0, 0, "POST", "/tx/check", &plain, now_secs()),
    )
    .await;
    assert_eq!(res.status(), reqwest::StatusCode::UNAUTHORIZED, "the envelope is what is signed");

    // Sealed to a key this node does not hold: refused, not read as anything.
    let stranger = SigningKey::from_bytes(&[0x5d; 32]).verifying_key().to_bytes();
    let other = sign_tx(DEV_CHAIN_ID, tx.clone(), next_nonce(), TEST_NOT_AFTER_EPOCH, &[dev_secret(0), dev_secret(1)])
        .expect("sign");
    let to_stranger = seal(DEV_CHAIN_ID, &stranger, &serde_json::to_vec(&other).expect("json")).expect("seal");
    let res = post_raw(&client, port, "/tx", &to_stranger, true, vec![]).await;
    assert_eq!(res.status(), reqwest::StatusCode::BAD_REQUEST, "a body sealed to another key is refused");

    // The plain body is taken as it always was.
    let res = post_raw(&client, port, "/tx", &serde_json::to_vec(&other).expect("json"), false, vec![]).await;
    assert_eq!(res.json::<serde_json::Value>().await.expect("json")["queued"], true);

    // A node holding no consensus key opens nothing, and says so.
    let (_bare, bare_port) = start_solo(dev_genesis(5)).await;
    let res = post_raw(&client, bare_port, "/tx", &sealed, true, vec![]).await;
    assert_eq!(res.status(), reqwest::StatusCode::BAD_REQUEST);
    assert!(res.text().await.expect("body").contains("send it in the clear"));
}
