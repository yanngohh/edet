//! Tests of the corridor views a node serves: the line cut at its bound, the sends and
//! mirrors a partner and a party read, and what a sealed chain labels.

use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};

use edet_kernel::constants::CORRIDOR_WINDOW as W;
use edet_state::attest::attest_digest;
use edet_state::corridor::{mirrors_page_path, sends_page_path, MirrorsPage, Quorum, SendsPage};
use edet_state::tx::Tx;
use edet_state::types::{Evidence, Forward, Key, Party, ProposalKind, SendStatus};
use edet_state::{apply, State};

use crate::block::{dev_secret, hex32, pubkey_of, sign_tx, SignedTx};
use crate::corridor::assemble;
use crate::serve::dev_genesis;
use crate::serve::sealed::{SEALED_HEADER, SEALED_VERSION};
use crate::serve::tests::{get_json, next_nonce, start_solo};
use crate::serve::views::{
    corridor_mirrors_page_on, corridor_send_on, corridor_sends_page_on, network_validators_on, proposals_on,
    SENDS_PAGE_BYTES,
};

use super::{
    a_send, attested, chain, get_bytes, open, open_with, partner_with_traffic, read_signed, record, set_of, tx_id,
    validator_signers, OURS, PARTNER,
};

/// What a validator of the set the partner records reads: the status and
/// the bytes, which must come in the clear.
async fn partner_read(
    client: &reqwest::Client,
    port: u16,
    path: &str,
    sk: &SigningKey,
) -> (reqwest::StatusCode, Vec<u8>) {
    let res = read_signed(client, port, PARTNER, path, sk, None, None).await;
    assert!(res.headers().get(SEALED_HEADER).is_none(), "{path}: a partner reads in the clear");
    let status = res.status();
    (status, res.bytes().await.expect("body").to_vec())
}

/// The body of a read sealed to `sk` on `chain`, opened.
async fn opened_on(chain: &str, res: reqwest::Response, sk: &SigningKey) -> Value {
    assert_eq!(
        res.headers().get(SEALED_HEADER).and_then(|v| v.to_str().ok()),
        Some(SEALED_VERSION),
        "a party's read is answered sealed"
    );
    let raw = res.bytes().await.expect("body");
    let plain = crate::serve::sealed::open_with(chain, &raw, sk).expect("it opens");
    serde_json::from_slice(&plain).expect("json inside")
}

/// **The corridor views have the shapes the state reads, and every
/// validator serves the same bytes.** Two nodes on one ledger, each
/// attesting with its own consensus key, read by a validator of the set
/// the ledger records for the corridor: for every path the bodies are
/// byte-identical, and the evidence the service assembles from the two
/// attestations passes the ledger's own check. A send in flight served
/// from its record and the ones no longer in flight `lost`, a mirror's
/// three statuses (a refusal is a number below the watermark in no run,
/// a forward waiting on its onward send is pending), the pages of both,
/// `/corridors` and one row of it, the unit and the 404s (no corridor, no
/// number) are each served.
///
/// Mutation that bites: put anything node-specific in a corridor view (the
/// node's index, a timestamp): the bodies differ and no evidence forms.
#[tokio::test]
async fn corridor_views_have_the_names_the_state_reads_and_every_node_serves_the_same_bytes() {
    let partner = partner_with_traffic();
    let (a, port_a) = start_solo(partner.clone()).await;
    let (b, port_b) = start_solo(partner.clone()).await;
    let keys = validator_signers(3);
    for (node, key) in [(&a, keys[0].clone()), (&b, keys[1].clone())] {
        let _ = node
            .attestor
            .set(Box::new(move |_height, digest| Some((key.verifying_key().to_bytes(), key.sign(digest).to_bytes()))));
    }
    // A validator of OURS, which the partner's corridor records.
    let reader = keys[2].clone();
    let client = reqwest::Client::new();

    for path in [
        format!("/corridor/{OURS}/send/0"),
        format!("/corridor/{OURS}/send/1"),
        format!("/corridor/{OURS}/send/2"),
        format!("/corridor/{OURS}/send/3"),
        format!("/corridor/{OURS}/send/4"),
        format!("/corridor/{OURS}/mirror/5"),
        format!("/corridor/{OURS}/mirror/6"),
        format!("/corridor/{OURS}/mirror/8"),
        format!("/corridor/{OURS}/mirror/9"),
        format!("/corridor/{OURS}/mirror/10"),
        format!("/corridor/{OURS}/mirror/99"),
        sends_page_path(OURS, 0, 5),
        mirrors_page_path(OURS, 0, 12),
    ] {
        let (sa, ba) = partner_read(&client, port_a, &path, &reader).await;
        let (sb, bb) = partner_read(&client, port_b, &path, &reader).await;
        assert_eq!((sa, sb), (reqwest::StatusCode::OK, reqwest::StatusCode::OK), "{path}");
        assert_eq!(ba, bb, "{path}: two validators serve the same bytes");
    }
    for path in ["/corridors", &format!("/corridors/{OURS}"), "/network/validators", "/corridor/unit"] {
        let (sa, ba) = get_bytes(&client, port_a, path).await;
        let (sb, bb) = get_bytes(&client, port_b, path).await;
        assert_eq!((sa, sb), (reqwest::StatusCode::OK, reqwest::StatusCode::OK), "{path}: anonymous");
        assert_eq!(ba, bb, "{path}: two validators serve the same bytes");
    }
    // The unit is the struct the state parses, this chain's own.
    let unit: edet_state::corridor::UnitBody =
        serde_json::from_slice(&get_bytes(&client, port_a, "/corridor/unit").await.1).expect("the state reads it");
    assert_eq!((unit.chain_id.as_str(), unit.v_base_minor), (PARTNER, State::to_minor(partner.params.v_base)));

    let send = |n: u64| {
        let (client, reader) = (client.clone(), reader.clone());
        async move {
            let (status, body) = partner_read(&client, port_a, &format!("/corridor/{OURS}/send/{n}"), &reader).await;
            assert_eq!(status, reqwest::StatusCode::OK);
            serde_json::from_slice::<Value>(&body).expect("json")
        }
    };
    let first = send(0).await;
    assert_eq!(
        first,
        json!({
            "partner": OURS, "chain_id": PARTNER, "n": 0, "sender": 2,
            "beneficiary": hex32(&pubkey_of(&dev_secret(0))), "amount_minor": 10_000u64, "day": 0u64, "status": "sent",
            "route": [], "forwarded_from": null,
        }),
        "the names a page's row carries, which the state reads"
    );
    // A send no longer in flight is the partner's to have handled: served
    // `lost` and naming nobody, its record its sender's (the sends list).
    for n in 1..=4 {
        let given_up = send(n).await;
        assert_eq!(
            (given_up["status"].clone(), given_up["sender"].clone(), given_up["beneficiary"].clone()),
            (json!("lost"), json!(0), json!("")),
            "send {n}"
        );
    }
    let mirror = |n: u64| {
        let (client, reader) = (client.clone(), reader.clone());
        async move {
            let (status, body) = partner_read(&client, port_a, &format!("/corridor/{OURS}/mirror/{n}"), &reader).await;
            assert_eq!(status, reqwest::StatusCode::OK);
            serde_json::from_slice::<Value>(&body).expect("json")
        }
    };
    assert_eq!(mirror(5).await, json!({ "chain_id": PARTNER, "partner": OURS, "n": 5, "status": "mirrored" }));
    assert_eq!(mirror(6).await["status"], "refused", "below the watermark, in no run");
    assert_eq!(
        mirror(3).await["status"],
        "refused",
        "a refusal keeps no record, and a mirrored one is served until pruned"
    );
    assert_eq!(mirror(8).await["status"], "pending", "the watermark: the oldest number not handled");
    assert_eq!(mirror(9).await["status"], "refused", "refused ahead of the watermark, marked");
    assert_eq!(mirror(10).await["status"], "mirrored", "mirrored ahead of the watermark");
    assert_eq!(mirror(11).await["status"], "pending", "forwarded, waiting on its onward send's word");
    assert_eq!(mirror(99).await["status"], "pending", "a number not reached");
    let listing = get_json(&client, port_a, "/corridors").await;
    let row = partner.corridors[OURS].row;
    let want = json!({
        "partner": OURS, "row": row, "status": "open",
        "fingerprint": hex32(&crate::attest::set_fingerprint(&partner.corridors[OURS].partner_set)),
        "partner_height": 1u64, "recorded_epoch": 0u64, "next_send": 5u64, "next_mirror": 8u64, "handled_ahead": 3u64,
        "forwards_pending": 1u64, "sends_in_flight": 1u64, "forwarding": false,
        "rate_ppb": edet_state::corridor::RATE_ONE_PPB, "partner_unit": 100_000u64, "unit_height": 1u64,
        "partner_rate_ppb": null, "partner_forwarding": null,
    });
    assert_eq!(listing, json!([want.clone()]));
    assert_eq!(get_json(&client, port_a, &format!("/corridors/{OURS}")).await, want, "one row, the same");

    // What is not there is a 404: no corridor, no such send.
    assert_eq!(get_bytes(&client, port_a, "/corridors/nowhere").await.0, reqwest::StatusCode::NOT_FOUND);
    for path in [
        "/corridor/nowhere/send/0".to_string(),
        format!("/corridor/{OURS}/send/9"),
        "/corridor/nowhere/mirror/0".to_string(),
        mirrors_page_path("nowhere", 0, 1),
    ] {
        assert_eq!(get_bytes(&client, port_a, &path).await.0, reqwest::StatusCode::NOT_FOUND, "{path}");
        let signed = read_signed(&client, port_a, PARTNER, &path, &reader, None, None).await;
        assert_eq!(signed.status(), reqwest::StatusCode::NOT_FOUND, "{path}");
    }

    // Asked with a nonce, each node's answer carries its attestation, and
    // the two together are evidence the ledger's rule accepts at a third.
    let path = format!("/corridor/{OURS}/send/0");
    let nonce = [0x21u8; 16];
    let mut answers = Vec::new();
    for port in [port_a, port_b] {
        let res = read_signed(&client, port, PARTNER, &path, &reader, None, Some(nonce)).await;
        let header = res
            .headers()
            .get(crate::attest::ATTEST_HEADER)
            .expect("attested")
            .to_str()
            .expect("text")
            .to_string();
        let mut parts = header.split('.');
        let height: u64 = parts.next().expect("height").parse().expect("number");
        let key = crate::block::unhex32(parts.next().expect("key")).expect("hex");
        let sig = parts.next().expect("signature");
        let mut signature = [0u8; 64];
        for (i, byte) in signature.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&sig[2 * i..2 * i + 2], 16).expect("hex");
        }
        answers.push(crate::corridor::Answer {
            height,
            key,
            signature,
            body: res.bytes().await.expect("body").to_vec(),
        });
    }
    let set = vec![(keys[0].verifying_key().to_bytes(), 1), (keys[1].verifying_key().to_bytes(), 1)];
    let evidence = assemble(PARTNER, &set, &path, &nonce, answers, Quorum::TwoThirds)
        .expect("both validators of two attested the same bytes");
    assert_eq!(evidence.attestations.len(), 2);
}

/// **The page is the line cut at its bound**: a partner holding a hundred
/// and twenty sends serves them from any number, at most the window of
/// them and never past `next_send`, each page under `SENDS_PAGE_BYTES` and
/// the next going on from the last row, so a few pages read the line
/// whole; a page past the line is empty and names its end; one asking
/// nothing or more than the window is a 404; every node serves the same
/// bytes, which the state parses (`SendsPage`); and a mirror of a number
/// deep in a page applies on that page, inside an envelope's bound.
///
/// Mutation that bites: drop the cut in `corridor_sends_page_on`; the
/// first page is the whole line, above the bound.
#[tokio::test]
async fn corridor_sends_page_is_the_line_cut_at_its_bound() {
    let mut partner = chain(PARTNER);
    open(&mut partner, OURS, set_of(&chain(OURS)));
    let beneficiary = pubkey_of(&dev_secret(0));
    for n in 0..120u64 {
        a_send(&mut partner, OURS, n, beneficiary, n % 7, SendStatus::Sent);
    }
    let (_a, port_a) = start_solo(partner.clone()).await;
    let (_b, port_b) = start_solo(partner.clone()).await;
    let signers = validator_signers(3);
    let reader = signers[2].clone();
    let client = reqwest::Client::new();
    let page = |port: u16, from: u64, limit: u64| {
        let (client, reader) = (client.clone(), reader.clone());
        async move {
            let (status, body) = partner_read(&client, port, &sends_page_path(OURS, from, limit), &reader).await;
            assert_eq!(status, reqwest::StatusCode::OK, "from {from} limit {limit}");
            assert!(body.len() <= SENDS_PAGE_BYTES, "{} bytes from {from}", body.len());
            (serde_json::from_slice::<SendsPage>(&body).expect("the struct the state parses"), body)
        }
    };
    // The line walked by the page, from both nodes alike.
    let (mut from, mut pages, mut seen) = (0u64, 0usize, Vec::new());
    while from < 120 {
        let (p, bytes) = page(port_a, from, W).await;
        assert_eq!((p.from, p.next_send), (from, 120));
        assert!(!p.sends.is_empty(), "a page holds a row at least");
        assert_eq!(page(port_b, from, W).await.1, bytes, "the same bytes from every node");
        let numbers: Vec<u64> = p.sends.iter().map(|r| r.n).collect();
        assert_eq!(numbers, (from..from + numbers.len() as u64).collect::<Vec<_>>(), "contiguous from {from}");
        seen.extend(numbers);
        from = p.sends.last().expect("a row").n + 1;
        pages += 1;
    }
    assert_eq!(seen, (0..120).collect::<Vec<_>>(), "the line whole");
    assert!((2..=6).contains(&pages), "cut at the bound: {pages} pages");
    // One number, the line's end, a number past it, and a limit short of it.
    let (one, _) = page(port_a, 7, 1).await;
    assert_eq!(one.sends.iter().map(|r| r.n).collect::<Vec<_>>(), vec![7]);
    let (end, _) = page(port_a, 120, 5).await;
    assert_eq!((end.next_send, end.sends.len()), (120, 0));
    let (far, _) = page(port_a, 500, 5).await;
    assert_eq!((far.from, far.next_send, far.sends.len()), (500, 120, 0));
    let (short, _) = page(port_a, 118, 10).await;
    assert_eq!(short.sends.iter().map(|r| r.n).collect::<Vec<_>>(), vec![118, 119]);
    // Nothing, or more than the window, or no such corridor: a 404.
    for path in [sends_page_path(OURS, 0, 0), sends_page_path(OURS, 0, W + 1), sends_page_path("nowhere", 0, 1)] {
        let res = read_signed(&client, port_b, PARTNER, &path, &reader, None, None).await;
        assert_eq!(res.status(), reqwest::StatusCode::NOT_FOUND, "{path}");
    }
    // A mirror of the last number of the first page applies on the bytes
    // served, and the envelope that carries them fits a transaction.
    let (first, bytes) = page(port_b, 0, W).await;
    let n = first.sends.last().expect("a row").n;
    assert!(n > 20, "deep in the page: {n}");
    let path = sends_page_path(OURS, 0, W);
    let nonce = [7u8; 16];
    let digest = attest_digest(PARTNER, 5, "GET", &path, &nonce, &bytes);
    let mut attestations: Vec<(Key, u64, [u8; 64])> = signers
        .iter()
        .map(|s| (s.verifying_key().to_bytes(), 5, s.sign(&digest).to_bytes()))
        .collect();
    attestations.sort();
    let evidence = Evidence { path, body: bytes, nonce, attestations };
    let mut ours = chain(OURS);
    open(&mut ours, PARTNER, set_of(&partner));
    let tx = Tx::CorridorMirror {
        partner: PARTNER.into(),
        n,
        evidence,
        seller: Party::Member(0),
        maturity_epochs: 30,
        rate_ppb: ours.corridors[PARTNER].rate_ppb,
    };
    let stx = sign_tx(OURS, tx.clone(), next_nonce(), 30, &[dev_secret(0)]).expect("signed");
    assert!(
        edet_state::codec::encode(&stx).expect("encoded").len() <= crate::block::MAX_TX_BYTES,
        "a page of many rows and its attestations fit an envelope"
    );
    apply(&mut ours, tx, tx_id(), 30, &[beneficiary], 0).expect("the ledger picks the number out of the page");
    assert!(ours.corridors[PARTNER].handled.contains_key(&n));
    assert_eq!(ours.corridors[PARTNER].next_mirror, 0, "ahead of the watermark");
}

/// **A send no longer in flight is served `lost` to the partner's
/// validators alone, and the partner's ledger refuses it at once on those
/// bytes.** Send 4 was lost and the sweep dropped its row a retention
/// later: a validator the partner records reads, in the clear, `lost` with
/// the other fields zero or empty; anonymous and as its own sender the read
/// is a 404, as is a number not reached. The partner's ledger, whose line
/// stands at 4, refuses it with those bytes as evidence on the day, without
/// the wait, and its line moves on.
///
/// Mutation that bites: drop the `next_send` branch of `corridor_send_on`
/// (or of `corridor_send_access`); the partner reads a 404 for ever and its
/// line never moves past the number.
#[tokio::test]
async fn a_pruned_send_below_next_send_is_served_lost_to_the_partner_alone() {
    let mut partner = partner_with_traffic();
    let row = partner.corridors[OURS].row;
    let pruned = partner
        .contracts
        .values()
        .find(|c| c.send.as_ref().is_some_and(|s| s.row == row && s.n == 4))
        .map(|c| c.id)
        .expect("send 4's row");
    partner.contracts.remove(&pruned);
    let (_node, port) = start_solo(partner.clone()).await;
    let signers = validator_signers(3);
    let reader = signers[2].clone();
    let client = reqwest::Client::new();
    let path = format!("/corridor/{OURS}/send/4");

    let (status, body) = partner_read(&client, port, &path, &reader).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    let served: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(
        served,
        json!({
            "partner": OURS, "chain_id": PARTNER, "n": 4, "sender": 0,
            "beneficiary": "", "amount_minor": 0u64, "day": 0u64, "status": "lost",
            "route": [], "forwarded_from": null,
        })
    );
    assert_eq!(get_bytes(&client, port, &path).await.0, reqwest::StatusCode::NOT_FOUND, "anonymous");
    let sender = SigningKey::from_bytes(&dev_secret(2));
    let as_sender = read_signed(&client, port, PARTNER, &path, &sender, Some(2), None).await;
    assert_eq!(as_sender.status(), reqwest::StatusCode::NOT_FOUND, "a pruned record names no party");
    let unreached = partner_read(&client, port, &format!("/corridor/{OURS}/send/5"), &reader).await;
    assert_eq!(unreached.0, reqwest::StatusCode::NOT_FOUND, "next_send is not reached");

    // On the page the partner's ledger reads, the same row, `lost`.
    let page_path = sends_page_path(OURS, 4, 1);
    let (status, page) = partner_read(&client, port, &page_path, &reader).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    let page: Value = serde_json::from_slice(&page).expect("json");
    assert_eq!(page["sends"][0]["status"], "lost");
    assert_eq!(page["sends"][0]["beneficiary"], "");
    let mut ours = chain(OURS);
    open(&mut ours, PARTNER, set_of(&partner));
    ours.corridors.get_mut(&PARTNER.to_string()).expect("the corridor").next_mirror = 4;
    let evidence = attested(PARTNER, &signers, 9, &page_path, &page);
    apply(&mut ours, Tx::CorridorRefuse { partner: PARTNER.into(), evidence }, tx_id(), 30, &[], 0)
        .expect("refused at once on the bytes the partner served");
    assert_eq!(ours.corridors[PARTNER].next_mirror, 5);
}

/// **The sends view lists one member's sends, in the ledger's order, with
/// the names a wallet follows a payment by**: the number, the status, the
/// amount, the day, the beneficiary, the route and where it was forwarded
/// from, read off the sends in flight and the records on the member's own
/// rows, settled or lost, each once. Another member's sends are not in it,
/// a member with none gets an empty list, and a corridor that is not there
/// is a 404. Served to the member's own credential only, sealed to its
/// key: anonymous, or as another member, it is a 404. The same body from
/// every node.
///
/// Mutation that bites: drop the sender filter and member 1 is listed
/// member 2's five payments; read the in-flight index alone and the
/// settled four are gone; drop the viewer check and the anonymous read is
/// answered.
#[tokio::test]
async fn corridor_sends_view_lists_one_members_sends_in_order() {
    let partner = partner_with_traffic();
    let (_a, port_a) = start_solo(partner.clone()).await;
    let (_b, port_b) = start_solo(partner.clone()).await;
    let client = reqwest::Client::new();
    let beneficiary = hex32(&pubkey_of(&dev_secret(0)));
    let path = format!("/corridor/{OURS}/sends/2");
    let member = |i: u8| SigningKey::from_bytes(&dev_secret(i));
    let as_member = |port: u16, path: String, i: u8| {
        let client = client.clone();
        async move {
            let res = read_signed(&client, port, PARTNER, &path, &member(i), Some(i.into()), None).await;
            opened_on(PARTNER, res, &member(i)).await
        }
    };
    assert_eq!(get_bytes(&client, port_a, &path).await.0, reqwest::StatusCode::NOT_FOUND, "anonymous");
    let other = read_signed(&client, port_a, PARTNER, &path, &member(1), Some(1), None).await;
    assert_eq!(other.status(), reqwest::StatusCode::NOT_FOUND, "another member's credential");
    let listing = as_member(port_a, path.clone(), 2).await;
    assert_eq!(
        listing,
        json!(["sent", "mirrored", "refunded", "refused", "lost"]
            .iter()
            .enumerate()
            .map(|(n, status)| json!({
                "n": n, "status": status, "amount_minor": 10_000u64, "day": 0u64, "beneficiary": beneficiary,
                "route": [], "forwarded_from": null,
            }))
            .collect::<Vec<_>>()),
        "the names the wallet reads"
    );
    assert_eq!(listing, as_member(port_b, path.clone(), 2).await, "the same body from every node");
    assert_eq!(as_member(port_a, format!("/corridor/{OURS}/sends/1"), 1).await, json!([]));
    let nowhere = read_signed(&client, port_a, PARTNER, "/corridor/nowhere/sends/2", &member(2), Some(2), None).await;
    assert_eq!(nowhere.status(), reqwest::StatusCode::NOT_FOUND);
}

/// **A crossing is sealed like a domestic purchase.** This chain's send is
/// served to a validator of the set the corridor records for the partner,
/// in the clear, exact and attested, so the partner's ledger parses the
/// bytes its validators signed; to its sender (by member or by key) and its
/// beneficiary, sealed to the key that asked; and to nobody else, as a 404
/// that does not say whether the number exists: an anonymous caller, a
/// stranger's consensus key, a member who is not a party, and a key of a
/// set a set update replaced. The mirror view answers the partner's
/// validators only. A partner's credential is spent once, in a share of its
/// own and not in the class of keys nobody holds.
///
/// Mutation that bites: seal a partner's answer (name its key in the
/// sealing slot), or admit an unattributed key to the send view, or check
/// the partner key against any corridor's set but the path's.
#[tokio::test]
async fn a_send_is_served_to_the_partners_validators_in_the_clear_and_to_its_parties_sealed() {
    use crate::serve::replay::Holder;
    let mut partner = partner_with_traffic();
    let beneficiary = SigningKey::from_bytes(&[0x77; 32]);
    let id = partner.corridors[OURS].in_flight[&0];
    partner
        .contracts
        .get_mut(&id)
        .and_then(|c| c.send.as_mut())
        .expect("send 0's record")
        .beneficiary = beneficiary.verifying_key().to_bytes();
    let (node, port) = start_solo(partner.clone()).await;
    let attestor = validator_signers(1).remove(0);
    let attesting = attestor.clone();
    let _ = node.attestor.set(Box::new(move |_height, digest| {
        Some((attesting.verifying_key().to_bytes(), attesting.sign(digest).to_bytes()))
    }));
    let client = reqwest::Client::new();
    let path = format!("/corridor/{OURS}/send/0");
    let exact = serde_json::to_vec(&corridor_send_on(&partner, OURS, 0).expect("served")).expect("json");
    let validator = validator_signers(3).remove(2);

    // Anonymous: nothing, and nothing says whether the send exists.
    assert_eq!(get_bytes(&client, port, &path).await.0, reqwest::StatusCode::NOT_FOUND);

    // A validator of the recorded set: in the clear, exact, attested.
    let nonce = [0x42u8; 16];
    let res = read_signed(&client, port, PARTNER, &path, &validator, None, Some(nonce)).await;
    assert_eq!(res.status(), reqwest::StatusCode::OK);
    assert!(res.headers().get(SEALED_HEADER).is_none(), "in the clear");
    let header = res
        .headers()
        .get(crate::attest::ATTEST_HEADER)
        .expect("attested")
        .to_str()
        .expect("text")
        .to_string();
    let body = res.bytes().await.expect("body").to_vec();
    assert_eq!(body, exact, "the exact bytes the state parses");
    let parts: Vec<&str> = header.split('.').collect();
    let height: u64 = parts[0].parse().expect("a height");
    let key = crate::block::unhex32(parts[1]).expect("a key");
    assert_eq!(key, attestor.verifying_key().to_bytes());
    let signature: Vec<u8> = (0..64)
        .map(|i| u8::from_str_radix(&parts[2][2 * i..2 * i + 2], 16).expect("hex"))
        .collect();
    let digest = attest_digest(PARTNER, height, "GET", &path, &nonce, &body);
    assert!(
        ed25519_dalek::VerifyingKey::from_bytes(&key)
            .unwrap()
            .verify_strict(&digest, &ed25519_dalek::Signature::from_slice(&signature).unwrap())
            .is_ok(),
        "the attestation is over the bytes served"
    );
    let partner_key = validator.verifying_key().to_bytes();
    assert_eq!(node.lock().reads.seen().held_by(Holder::Partner(partner_key)), 1, "spent in the partner's own share");
    assert_eq!(node.lock().reads.seen().held_by(Holder::Unattributed), 0, "not in the class anyone can mint keys into");
    // The mirror view too, and the same credential twice is a replay.
    let mirror = format!("/corridor/{OURS}/mirror/5");
    assert_eq!(partner_read(&client, port, &mirror, &validator).await.0, reqwest::StatusCode::OK);
    // And the page, which names every party of every send on it: the
    // partner's validators alone, in the clear.
    let page = sends_page_path(OURS, 0, 5);
    let res = read_signed(&client, port, PARTNER, &page, &validator, None, None).await;
    assert_eq!(res.status(), reqwest::StatusCode::OK);
    assert!(res.headers().get(SEALED_HEADER).is_none(), "a page is in the clear");
    assert_eq!(get_bytes(&client, port, &page).await.0, reqwest::StatusCode::NOT_FOUND, "anonymous");

    // A stranger's consensus key: a 404, as for anybody.
    let stranger = SigningKey::from_bytes(&[0x55; 32]);
    let res = read_signed(&client, port, PARTNER, &path, &stranger, None, None).await;
    assert_eq!(res.status(), reqwest::StatusCode::NOT_FOUND, "a stranger's key");

    // The sender, by member and by key, and the beneficiary by key: sealed.
    let sender = SigningKey::from_bytes(&dev_secret(2));
    let by_member = read_signed(&client, port, PARTNER, &path, &sender, Some(2), None).await;
    assert_eq!(serde_json::to_vec(&opened_on(PARTNER, by_member, &sender).await).unwrap(), exact);
    let by_key = read_signed(&client, port, PARTNER, &path, &sender, None, None).await;
    assert_eq!(serde_json::to_vec(&opened_on(PARTNER, by_key, &sender).await).unwrap(), exact);
    let res = read_signed(&client, port, PARTNER, &path, &beneficiary, None, None).await;
    assert_eq!(serde_json::to_vec(&opened_on(PARTNER, res, &beneficiary).await).unwrap(), exact);
    // A member who is no party to it, and the sender asking for the mirror
    // view, which is the partner's alone.
    let other = SigningKey::from_bytes(&dev_secret(1));
    let res = read_signed(&client, port, PARTNER, &path, &other, Some(1), None).await;
    assert_eq!(res.status(), reqwest::StatusCode::NOT_FOUND, "member 1 is no party to send 0");
    let res = read_signed(&client, port, PARTNER, &mirror, &sender, Some(2), None).await;
    assert_eq!(res.status(), reqwest::StatusCode::NOT_FOUND, "the mirror view answers the partner only");
    let res = read_signed(&client, port, PARTNER, &page, &sender, Some(2), None).await;
    assert_eq!(res.status(), reqwest::StatusCode::NOT_FOUND, "and so does the page, a party or not");

    // The ledger records another set for the partner: the key of the set
    // it replaced reads nothing, and the new one reads.
    let replacement = SigningKey::from_bytes(&[0x56; 32]);
    {
        let mut core = node.lock();
        core.replica
            .state
            .corridors
            .get_mut(&OURS.to_string())
            .expect("the corridor")
            .partner_set = vec![(replacement.verifying_key().to_bytes(), 1)];
        core.moved();
    }
    let res = read_signed(&client, port, PARTNER, &path, &validator, None, None).await;
    assert_eq!(res.status(), reqwest::StatusCode::NOT_FOUND, "a key of a replaced set");
    assert_eq!(partner_read(&client, port, &path, &replacement).await, (reqwest::StatusCode::OK, exact.clone()));
}

/// **`/network` says which protocol stamp the node speaks.**
#[tokio::test]
async fn the_network_view_serves_the_protocol_stamp() {
    let (_node, port) = start_solo(dev_genesis(1)).await;
    let network = get_json(&reqwest::Client::new(), port, "/network").await;
    assert_eq!(network["protocol"].as_u64(), Some(u64::from(edet_state::codec::PROTOCOL_VERSION)), "{network}");
}

/// **A vote to close a corridor says how many payments it would lose**:
/// the sends still waiting on the partner, counted on the ledger the
/// vote is read against, so the card can say it before anybody assents.
#[test]
fn a_close_vote_discloses_the_sends_still_in_flight() {
    let mut p = partner_with_traffic();
    let author = pubkey_of(&dev_secret(0));
    let kind = ProposalKind::CloseCorridor { partner_chain_id: OURS.into() };
    apply(&mut p, Tx::Propose { author: 0, kind }, tx_id(), 30, &[author], 0).expect("the vote is proposed");
    let listing = proposals_on(&p, None);
    assert_eq!(
        listing["proposals"][0]["kind"],
        json!({ "type": "close_corridor", "partner_chain_id": OURS, "sends_in_flight": 1u64 })
    );
}

/// **The ledger's parsers read the bodies the node serves**, not bodies a
/// test wrote to match: the partner's send, our send's mirror status and
/// its validator set are each taken from the views of a real partner
/// ledger, attested by its validators, and applied to ours as the
/// transitions that read them.
///
/// Mutation that bites: rename `consensus_key` or `beneficiary` in a
/// view; the transition answers `ET-COR-005` or `ET-COR-006`.
#[test]
fn corridor_state_reads_the_bodies_the_node_serves() {
    let mut partner = chain(PARTNER);
    let mut ours = chain(OURS);
    open(&mut partner, OURS, set_of(&ours));
    open(&mut ours, PARTNER, set_of(&partner));
    let signers = validator_signers(3);
    let member0 = pubkey_of(&dev_secret(0));

    // The partner's send number 0, mirrored here.
    a_send(&mut partner, OURS, 0, member0, 0, SendStatus::Sent);
    let send_path = sends_page_path(OURS, 0, 1);
    let page = corridor_sends_page_on(&partner, OURS, 0, 1).expect("served");
    let body = serde_json::to_value(&page).expect("json");
    let evidence = attested(PARTNER, &signers, 5, &send_path, &body);
    let rate_ppb = ours.corridors[PARTNER].rate_ppb;
    apply(
        &mut ours,
        Tx::CorridorMirror {
            partner: PARTNER.into(),
            n: 0,
            evidence,
            seller: Party::Member(0),
            maturity_epochs: 30,
            rate_ppb,
        },
        tx_id(),
        30,
        &[member0],
        0,
    )
    .expect("the ledger reads the send the node served");
    assert_eq!(ours.corridors[PARTNER].next_mirror, 1);

    // Our send number 0, settled on how the partner handled it: a page
    // of its record of our line.
    a_send(&mut ours, PARTNER, 0, member0, 0, SendStatus::Sent);
    let c = partner.corridors.get_mut(&OURS.to_string()).expect("corridor");
    c.mirrored = vec![(0, 0, 0)];
    c.next_mirror = 1;
    let mirror_path = mirrors_page_path(OURS, 0, 1);
    let body = corridor_mirrors_page_on(&partner, OURS, 0, 1).expect("served");
    let evidence = attested(PARTNER, &signers, 6, &mirror_path, &serde_json::to_value(&body).expect("json"));
    apply(&mut ours, Tx::CorridorSettle { partner: PARTNER.into(), evidence }, tx_id(), 30, &[], 0)
        .expect("the ledger reads the mirror status the node served");
    assert_eq!(record(&ours, PARTNER, 0).status, SendStatus::Mirrored);
    assert!(ours.corridors[PARTNER].in_flight.is_empty());

    // The partner's set, changed and followed.
    partner.validators.insert(0, 2);
    let body = network_validators_on(&partner);
    assert_eq!(body["chain_id"], PARTNER);
    let evidence = attested(PARTNER, &signers, 9, "/network/validators", &body);
    apply(&mut ours, Tx::CorridorSetUpdate { partner: PARTNER.into(), evidence }, tx_id(), 30, &[], 0)
        .expect("the ledger reads the set the node served");
    assert_eq!(ours.corridors[PARTNER].partner_set, set_of(&partner));
    assert_eq!(ours.corridors[PARTNER].partner_height, 9);
}

/// **A set update fits the envelope with ninety-six validators**, the most
/// a recorded set may hold (`corridor::MAX_PARTNER_SET`): the view is
/// about ninety bytes a validator, the attestations of more than two thirds
/// are a key and a signature each, and the whole transaction is under
/// `block::MAX_TX_BYTES`. `/network` is not that view: it carries
/// what is one node's own and an entry for every halt, so two validators
/// serve different bytes, and a year of pauses alone is above the cap.
#[tokio::test]
async fn corridor_validators_view_fits_a_transaction_at_ninety_six_validators() {
    let mut st = chain(PARTNER);
    let mut signers = validator_signers(3);
    for i in 3..96u8 {
        let sk = SigningKey::from_bytes(&[0x80u8.wrapping_add(i); 32]);
        let id = st.add_seed_member(vec![[i ^ 0x55; 32]], 100.0).expect("a member");
        st.set_consensus_key(id, sk.verifying_key().to_bytes())
            .expect("a consensus key");
        st.set_genesis_validator(id, 1).expect("a validator");
        signers.push(sk);
    }
    assert_eq!(st.validators.len(), edet_state::corridor::MAX_PARTNER_SET);
    for day in 0..365u64 {
        st.pauses.insert(day + 1, day + 1);
    }
    let (_node, port) = start_solo(st.clone()).await;
    let client = reqwest::Client::new();
    let (status, validators) = get_bytes(&client, port, "/network/validators").await;
    assert_eq!(status, reqwest::StatusCode::OK);
    let (_, network) = get_bytes(&client, port, "/network").await;
    let view: Value = serde_json::from_slice(&validators).expect("json");
    assert_eq!(view["validators"].as_array().map(Vec::len), Some(96));
    assert_eq!(view["chain_id"], PARTNER);
    assert!(view["validators"][0].get("consensus_key").is_some() && view["validators"][0].get("power").is_some());

    let evidence = {
        let nonce = [3u8; 16];
        let digest = attest_digest(PARTNER, 40, "GET", "/network/validators", &nonce, &validators);
        // More than two thirds of 96: 65.
        let mut attestations: Vec<(Key, u64, [u8; 64])> = signers
            .iter()
            .take(65)
            .map(|s| (s.verifying_key().to_bytes(), 40, s.sign(&digest).to_bytes()))
            .collect();
        attestations.sort();
        Evidence { path: "/network/validators".into(), body: validators.clone(), nonce, attestations }
    };
    let stx = SignedTx {
        tx: Tx::CorridorSetUpdate { partner: PARTNER.into(), evidence },
        nonce: next_nonce(),
        not_after_epoch: 30,
        signers: vec![],
        signatures: vec![],
    };
    let size = crate::block::envelope_bytes(&stx).expect("the update fits one envelope");
    assert!(
        size < crate::block::MAX_TX_BYTES,
        "{size} bytes for a set update at 96 validators and 65 attestations, cap {}",
        crate::block::MAX_TX_BYTES
    );
    assert!(
        network.len() > crate::block::MAX_TX_BYTES,
        "/network with a year of pauses is {} bytes, which no transaction could carry",
        network.len()
    );
}

/// **A corridor row is read exact on a chain that seals amounts**, and the
/// row says which corridor it is; any other row stays in its bucket and
/// says `null`. The one exception to the sealing policy
/// (`disclose::full_access`).
#[tokio::test]
async fn corridor_row_is_served_exact_on_a_sealed_chain_and_labelled() {
    let mut st = chain(OURS);
    st.params.seal_amounts = 1.0;
    open(&mut st, PARTNER, vec![([9u8; 32], 1)]);
    let row = st.corridors[PARTNER].row;
    st.members.get_mut(&row).expect("row").pos = State::to_minor(700.0);
    st.members.get_mut(&1).expect("member").pos = State::to_minor(700.0);
    let bucket = edet_kernel::bucket::pow2_bucket(700.0);
    assert_ne!(bucket, 700.0, "the fixture must be an amount the seal moves");
    let (_node, port) = start_solo(st).await;
    let client = reqwest::Client::new();

    let corridor = get_json(&client, port, &format!("/member/{row}")).await;
    assert_eq!(corridor["balance"].as_f64(), Some(700.0), "exact to an anonymous caller: {corridor}");
    assert_eq!(corridor["corridor"], PARTNER);
    let ordinary = get_json(&client, port, "/member/1").await;
    assert_eq!(ordinary["balance"].as_f64(), Some(bucket), "an ordinary row stays sealed: {ordinary}");
    assert!(ordinary["corridor"].is_null(), "{ordinary}");
    let listed = get_json(&client, port, "/members").await;
    let rows = listed.as_array().expect("rows");
    let find = |id: u64| rows.iter().find(|r| r["id"].as_u64() == Some(id)).cloned().expect("a row");
    assert_eq!(find(row)["balance"].as_f64(), Some(700.0), "the list serves the same exception");
    assert_eq!(find(row)["corridor"], PARTNER);
    assert_eq!(find(1)["balance"].as_f64(), Some(bucket));
    // **A corridor row serves no address** (it holds no key and was given
    // none when it was seated) and is not in the address index.
    assert!(find(row)["address"].is_null(), "{}", find(row));
    assert!(corridor["address"].is_null(), "{corridor}");
    assert!(find(1)["address"].as_str().is_some_and(|a| a.starts_with("0x")), "an ordinary row keeps its address");
    assert!(ordinary["address"].as_str().is_some());
    let core = _node.lock();
    assert_eq!(core.replica.state.members[&row].address, None, "a corridor row is given no address");
    let one = edet_view::disclose::member_address_bytes(&core.replica.state.members[&1]).expect("an address");
    assert_eq!(core.resolve_address(&one), Some(1), "an ordinary row resolves by the address it was given");
}

/// **The mirrors page is this ledger's record of the partner's line, cut
/// at its bound.** Read as a validator the partner records, from two
/// nodes alike: every number of `[from, from + limit)` with the status
/// `corridor::handling_of` gives it, below the watermark a run read
/// mirrored and a number in no run refused, ahead of it a record
/// mirrored, a mark refused and a forward waiting on its onward send
/// pending, the watermark and past it pending, and the watermark itself;
/// a page asking the window is cut under `SENDS_PAGE_BYTES`, contiguous,
/// and the next page goes on from its last row; a page asking nothing or
/// more than the window, or of no corridor, is a 404, and so is the page
/// to anybody but the partner's validators. The partner's ledger settles
/// on the bytes served.
///
/// Mutation that bites: drop the cut in `corridor_mirrors_page_on`; the
/// page of the window is above the bound. Read `handled` alone for
/// `mirrored`; number 5, in the run below the watermark, reads refused.
#[tokio::test]
async fn corridor_mirrors_page_is_the_record_cut_at_its_bound() {
    use edet_state::corridor::{handling_of, WireMirrorStatus};
    let partner = partner_with_traffic();
    let (_a, port_a) = start_solo(partner.clone()).await;
    let (_b, port_b) = start_solo(partner.clone()).await;
    let signers = validator_signers(3);
    let reader = signers[2].clone();
    let client = reqwest::Client::new();
    let page = |port: u16, from: u64, limit: u64| {
        let (client, reader) = (client.clone(), reader.clone());
        async move {
            let (status, body) = partner_read(&client, port, &mirrors_page_path(OURS, from, limit), &reader).await;
            assert_eq!(status, reqwest::StatusCode::OK, "from {from} limit {limit}");
            assert!(body.len() <= SENDS_PAGE_BYTES, "{} bytes from {from}", body.len());
            (serde_json::from_slice::<MirrorsPage>(&body).expect("the struct the state parses"), body)
        }
    };
    let (p, bytes) = page(port_a, 0, 14).await;
    assert_eq!(page(port_b, 0, 14).await.1, bytes, "the same bytes from every node");
    assert_eq!((p.partner.as_str(), p.chain_id.as_str(), p.from, p.next_mirror), (OURS, PARTNER, 0, 8));
    use WireMirrorStatus::{Mirrored as M, Pending as P, Refused as R};
    let statuses: Vec<(u64, WireMirrorStatus)> = p.rows.iter().map(|r| (r.n, r.status)).collect();
    let want = [R, R, R, R, R, M, R, R, P, R, M, P, P, P];
    assert_eq!(statuses, want.iter().copied().enumerate().map(|(n, s)| (n as u64, s)).collect::<Vec<_>>());
    let line = &partner.corridors[OURS];
    assert!(p.rows.iter().all(|r| r.status == handling_of(line, r.n)), "one definition");

    // The window asked for: cut at the bound, and the line read on.
    let (wide, _) = page(port_a, 0, W).await;
    let cut = wide.rows.len() as u64;
    assert!(cut > 100 && cut < W, "cut at the bound: {cut} rows");
    assert_eq!(wide.rows.iter().map(|r| r.n).collect::<Vec<_>>(), (0..cut).collect::<Vec<_>>());
    let (next, _) = page(port_a, cut, W).await;
    assert_eq!(next.rows.first().map(|r| r.n), Some(cut), "the next page goes on from the last row");
    let (far, _) = page(port_a, 5_000, 2).await;
    assert_eq!(far.rows.iter().map(|r| r.status).collect::<Vec<_>>(), vec![P, P], "past the line: pending");

    // Nothing, more than the window, no such corridor: a 404; and to
    // anybody but the partner's validators.
    for path in [mirrors_page_path(OURS, 0, 0), mirrors_page_path(OURS, 0, W + 1), mirrors_page_path("nowhere", 0, 1)] {
        let res = read_signed(&client, port_b, PARTNER, &path, &reader, None, None).await;
        assert_eq!(res.status(), reqwest::StatusCode::NOT_FOUND, "{path}");
    }
    let path = mirrors_page_path(OURS, 0, 14);
    assert_eq!(get_bytes(&client, port_a, &path).await.0, reqwest::StatusCode::NOT_FOUND, "anonymous");
    let member = SigningKey::from_bytes(&dev_secret(2));
    let res = read_signed(&client, port_a, PARTNER, &path, &member, Some(2), None).await;
    assert_eq!(res.status(), reqwest::StatusCode::NOT_FOUND, "a member, party to a send or not");

    // The partner's ledger settles on the bytes served: 5 mirrored, 6
    // refused and refunded, 8 still pending, in one transition.
    let mut ours = chain(OURS);
    open(&mut ours, PARTNER, set_of(&partner));
    let member0 = pubkey_of(&dev_secret(0));
    for n in [5, 6, 8] {
        a_send(&mut ours, PARTNER, n, member0, 0, SendStatus::Sent);
    }
    let path = mirrors_page_path(OURS, 5, 4);
    let (_, body) = page(port_a, 5, 4).await;
    let nonce = [7u8; 16];
    let digest = attest_digest(PARTNER, 5, "GET", &path, &nonce, &body);
    let mut attestations: Vec<(Key, u64, [u8; 64])> = signers
        .iter()
        .map(|s| (s.verifying_key().to_bytes(), 5, s.sign(&digest).to_bytes()))
        .collect();
    attestations.sort();
    let evidence = Evidence { path, body, nonce, attestations };
    apply(&mut ours, Tx::CorridorSettle { partner: PARTNER.into(), evidence }, tx_id(), 30, &[], 0)
        .expect("one page settles every send it names handled");
    assert_eq!(
        [5, 6, 8].map(|n| record(&ours, PARTNER, n).status),
        [SendStatus::Mirrored, SendStatus::Refunded, SendStatus::Sent]
    );
    assert_eq!(ours.corridors[PARTNER].in_flight.keys().copied().collect::<Vec<_>>(), vec![8]);
}

/// **`/corridors` is a page by partner id, and one corridor is a row of
/// its own.** A hub of three hundred corridors serves the first 256 by
/// partner id, `?after=<id>` the rest, and past the last none;
/// `/corridors/<P>` serves P's row alone, its dial (`forwarding`), its
/// forwards waiting (`forwards_pending`) and the node's word on the
/// partner's dial (`partner_forwarding`, `null` until seen), and a 404 for
/// a corridor it does not hold.
///
/// Mutation that bites: serve `disclose::corridors` whole; the first page
/// is three hundred rows.
#[tokio::test]
async fn corridors_are_paged_and_served_one_by_partner() {
    let mut st = chain(OURS);
    open_with(&mut st, "edet-p000", vec![([0x5c; 32], 1)], true);
    let opened = st.corridors["edet-p000"].clone();
    for i in 1..300 {
        st.corridors.insert(format!("edet-p{i:03}"), opened.clone());
    }
    let mut waiting = opened.clone();
    waiting.forwards.insert(3, Forward { row: opened.row, m: 9 });
    st.corridors.insert("edet-p007".to_string(), waiting);
    let (node, port) = start_solo(st).await;
    let client = reqwest::Client::new();
    let partners = |page: &Value| -> Vec<String> {
        page.as_array()
            .expect("a page")
            .iter()
            .map(|r| r["partner"].as_str().expect("a partner").to_string())
            .collect()
    };
    let first = get_json(&client, port, "/corridors").await;
    assert_eq!(partners(&first), (0..256).map(|i| format!("edet-p{i:03}")).collect::<Vec<_>>());
    let rest = get_json(&client, port, "/corridors?after=edet-p255").await;
    assert_eq!(partners(&rest), (256..300).map(|i| format!("edet-p{i:03}")).collect::<Vec<_>>());
    assert_eq!(get_json(&client, port, "/corridors?after=edet-p299").await, json!([]));

    let one = get_json(&client, port, "/corridors/edet-p007").await;
    assert_eq!(one["partner"], "edet-p007");
    assert_eq!(
        (one["forwarding"].clone(), one["forwards_pending"].clone(), one["partner_forwarding"].clone()),
        (json!(true), json!(1), Value::Null),
        "{one}"
    );
    assert_eq!(one, first[7], "the row the page serves");
    node.partner_rates.lock().unwrap().insert(
        "edet-p007".into(),
        crate::corridor::PartnerRate { rate_ppb: 900_000_000, forwarding: true, height: 4 },
    );
    let seen = get_json(&client, port, "/corridors/edet-p007").await;
    assert_eq!(
        (seen["partner_forwarding"].clone(), seen["partner_rate_ppb"].clone()),
        (json!(true), json!(900_000_000))
    );
    assert_eq!(get_bytes(&client, port, "/corridors/edet-p300").await.0, reqwest::StatusCode::NOT_FOUND);
}
