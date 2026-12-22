//! Tests of the corridor service reading a partner: its sends line, the refusals and
//! entries it opens, and the loop that keeps polling.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::OriginalUri;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};

use edet_kernel::constants::CORRIDOR_WINDOW as W;
use edet_state::apply;
use edet_state::corridor::{sends_page_path, SendsPage};
use edet_state::tx::Tx;
use edet_state::types::{ContractId, Party, SendStatus};

use crate::block::{hex32, tx_digest, SignedTx};
use crate::corridor::{CorridorsConfig, Service, SETTLE_CONCURRENCY};
use crate::serve::tests::{solo_cfg, within};
use crate::serve::{build, dev_genesis, pending_decline, pending_sign, Node, PendingDeclineReq, PendingSignReq};

use super::{ours_at, queued, sent_body, service, stub_partner, tx_id, with_sends_in_flight, Stub, OURS, PARTNER};

fn service_for(node: &Arc<Node>, url: &str, lines: &Arc<Mutex<Vec<String>>>) -> Arc<Service> {
    service(node, url, lines)
}

/// **A corridor's loop is started again after a panic in its duties**,
/// after a rest that doubles, and each panic is said in one line. Two
/// polls panic; the loop runs a third, and the rests said are the first
/// and twice it. The rests are short so the wait is; a box too slow to
/// see the third poll within the budget fails as stalled, never green.
///
/// Mutation that bites: join the loop once and say it ended (the poll
/// after the panics never runs and the wait stalls).
#[tokio::test]
async fn a_corridors_loop_is_started_again_after_a_panic_in_its_duties() {
    let node = build(solo_cfg(0), dev_genesis(3)).expect("a node");
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = lines.clone();
    let service = Arc::new(
        Service::new(
            node.clone(),
            CorridorsConfig {
                poll_secs: 1,
                partners: [(PARTNER.to_string(), vec!["http://127.0.0.1:9".into()])].into(),
            },
            Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_string())),
        )
        .restarting_after(Duration::from_millis(20), Duration::from_millis(80))
        .panicking(2),
    );
    let running = tokio::spawn(service.clone().run());
    let mut waited = 0;
    while service.polls() == 0 {
        assert!(waited < 1_000, "stalled: no poll ran after the panics: {:?}", lines.lock().unwrap());
        tokio::time::sleep(Duration::from_millis(10)).await;
        waited += 1;
    }
    running.abort();
    let said: Vec<String> = lines
        .lock()
        .unwrap()
        .iter()
        .filter(|l| l.contains("panicked"))
        .cloned()
        .collect();
    assert_eq!(said.len(), 2, "one line a panic: {said:?}");
    assert!(
        said[0].contains(PARTNER) && said[0].contains("injected panic") && said[0].ends_with("in 0.02s"),
        "{said:?}"
    );
    assert!(said[1].ends_with("in 0.04s"), "the rest doubles: {said:?}");
}

/// **The metrics page's corridor duty lag is the line the service read
/// with evidence that counted** (`Node::gauges`, `corridor::LineRead`): a
/// page the recorded set did not attest reads nothing, the recorded
/// validator's page names the partner's next number, and the send below
/// it waits unhandled until its beneficiary signs.
///
/// Mutation that bites: drop the record from `read_run`.
#[tokio::test]
async fn the_metrics_page_reads_a_corridors_line_only_from_evidence_that_counted() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let forger = SigningKey::from_bytes(&[0x62; 32]);
    let k_key = SigningKey::from_bytes(&[0x63; 32]).verifying_key().to_bytes();
    let node = build(solo_cfg(0), ours_at(10, &honest)).expect("a node");
    let stub = Arc::new(Stub { signer: Mutex::new(forger), body: Mutex::new(Some(sent_body(&k_key, 10))) });
    let url = stub_partner(stub.clone()).await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service(&node, &url, &lines);
    service.serve_routes();
    let corridor = |node: &Node| {
        node.gauges()
            .corridors
            .into_iter()
            .find(|c| c.partner == PARTNER)
            .expect("the open corridor")
    };

    let before = corridor(&node);
    assert_eq!((before.sends_in_flight, before.handled, before.line), (0, 0, None), "nothing read yet");
    service.poll().await;
    assert_eq!(corridor(&node).line, None, "a forged page is no read of the line");
    *stub.signer.lock().unwrap() = honest;
    service.poll().await;
    let read = corridor(&node);
    let line = read.line.expect("the recorded validator's page is read");
    assert_eq!(line.next_send, 1, "the partner's line names one send");
    assert_eq!(read.handled, 0, "which this ledger has not handled: its beneficiary has not signed");
}

/// **A refusal is logged with the ledger's code, and then the service
/// does what it is for.** A partner whose validator is not in the recorded
/// set is answered `ET-COR-004` and nothing is opened. Its recorded
/// validator opens exactly one pending entry for the beneficiary, replaced
/// and never multiplied across polls; **the entry's mirror carries the
/// rate in force, served beside what it pays, and is replaced when the
/// ledger's rate moves** (never read as declined); the stranger signs it
/// through the ordinary pending door, the ingress admits the envelope, and
/// the ledger applies what the service built.
///
/// Mutations that bite: drop the signature check from `assemble`, and the
/// forger's body opens an entry; drop the rate from the service's
/// replacement in `read_ledger`, and the entry at the old rate stays while
/// the partner does not answer; drop it from `Opened`, and the entry is
/// not offered again.
#[tokio::test]
async fn corridor_service_logs_a_refusal_with_its_code_and_opens_one_entry_for_the_beneficiary() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let forger = SigningKey::from_bytes(&[0x62; 32]);
    let k = SigningKey::from_bytes(&[0x63; 32]);
    let k_key = k.verifying_key().to_bytes();
    let ledger = ours_at(10, &honest);
    let node = build(solo_cfg(0), ledger.clone()).expect("a node");
    let stub = Arc::new(Stub { signer: Mutex::new(forger), body: Mutex::new(Some(sent_body(&k_key, 10))) });
    let url = stub_partner(stub.clone()).await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service(&node, &url, &lines);

    service.poll().await;
    {
        let said = lines.lock().unwrap().join("\n");
        assert!(
            said.contains(PARTNER) && said.contains("ET-COR-004") && said.contains("not in the recorded set"),
            "the refusal is said with its code and its reason: {said}"
        );
    }
    assert!(node.lock().pending().corridor_entry(PARTNER, 0).is_none(), "nothing is opened on a forgery");

    *stub.signer.lock().unwrap() = honest.clone();
    service.poll().await;
    let digest = {
        let core = node.lock();
        let pool = core.pending();
        let (digest, entry) = pool.corridor_entry(PARTNER, 0).expect("an entry for the beneficiary");
        assert_eq!(entry.required, vec![Party::Key(k_key)]);
        assert_eq!(entry.initiator, ledger.corridors[PARTNER].row);
        digest
    };
    service.poll().await;
    assert_eq!(
        node.lock().pending().corridor_entry(PARTNER, 0).map(|e| e.0),
        Some(digest),
        "a second poll replaces nothing and multiplies nothing"
    );
    assert_eq!(node.lock().pending().corridor_entries(PARTNER).len(), 1);
    let pending = || {
        let core = node.lock();
        let view = edet_view::disclose::pending_for(&core.replica.state, &core.pending(), Party::Key(k_key));
        view
    };
    let one = edet_state::corridor::RATE_ONE_PPB;
    let view = pending();
    assert_eq!(
        view["awaiting_me"][0]["corridor"],
        json!({ "partner": PARTNER, "n": 0, "rate_ppb": one, "amount_paid_minor": 10_000u64 }),
        "what the mirror pays here, at one to one: {view}"
    );
    assert_eq!(view["awaiting_me"][0]["tx"]["CorridorMirror"]["rate_ppb"], one, "the mirror signs the rate: {view}");
    assert_eq!(view["awaiting_me"][0]["min_sigs"], 1);
    // **The entry carries the rate in force, and is replaced when it
    // moves**: until the service polls, the entry still says the figure
    // its signature would bind (which the ledger now refuses,
    // `ET-COR-014`); the poll replaces it with a mirror at a rate of two,
    // which pays twice the partner's amount, floored to a minor unit.
    let two = 2 * one + 1;
    node.lock()
        .replica
        .state
        .corridors
        .get_mut(&PARTNER.to_string())
        .expect("corridor")
        .rate_ppb = two;
    assert_eq!(pending()["awaiting_me"][0]["corridor"]["amount_paid_minor"], 10_000u64);
    // A poll that cannot read the send drops the stale entry all the same:
    // a mirror the ledger would refuse is not offered.
    let served = stub.body.lock().unwrap().take();
    service.poll().await;
    assert!(node.lock().pending().corridor_entry(PARTNER, 0).is_none(), "the entry at the old rate is gone");
    *stub.body.lock().unwrap() = served;
    service.poll().await;
    let moved = node.lock().pending().corridor_entry(PARTNER, 0).map(|(d, _)| d);
    assert!(moved.is_some_and(|d| d != digest), "replaced for the same number: {moved:?}");
    let view = pending();
    assert_eq!(view["awaiting_me"].as_array().map(Vec::len), Some(1), "one entry, never two: {view}");
    assert_eq!(view["awaiting_me"][0]["corridor"]["rate_ppb"], two, "{view}");
    assert_eq!(view["awaiting_me"][0]["tx"]["CorridorMirror"]["rate_ppb"], two, "{view}");
    assert_eq!(view["awaiting_me"][0]["corridor"]["amount_paid_minor"], 20_000u64, "{view}");
    // And back: the ledger the beneficiary signs on is at one to one.
    node.lock()
        .replica
        .state
        .corridors
        .get_mut(&PARTNER.to_string())
        .expect("corridor")
        .rate_ppb = one;
    service.poll().await;
    let entry = {
        let core = node.lock();
        let pool = core.pending();
        let (_, entry) = pool.corridor_entry(PARTNER, 0).expect("offered again, never read as declined");
        entry.clone()
    };
    assert!(matches!(entry.tx, Tx::CorridorMirror { rate_ppb, .. } if rate_ppb == one), "{:?}", entry.tx);

    // The beneficiary signs through the ordinary door; the envelope is
    // admitted and the ledger applies it.
    let signature = k.sign(&tx_digest(OURS, &entry.tx, &entry.nonce, entry.not_after_epoch).expect("digest"));
    let req = PendingSignReq {
        tx: entry.tx.clone(),
        nonce: entry.nonce,
        not_after_epoch: entry.not_after_epoch,
        required: entry.required.clone(),
        min_sigs: 1,
        signer: k_key,
        signature: signature.to_bytes().to_vec(),
        invite: None,
    };
    let answer = pending_sign(&node, req).await;
    assert_eq!(answer["completed"], true, "{answer}");
    assert_eq!(answer["queued"], true, "the ingress admits a stranger's mirror: {answer}");
    let queued = {
        let core = node.lock();
        let found = core
            .mempool
            .iter()
            .map(|(tx, _)| tx.clone())
            .find(|tx| matches!(tx.tx, Tx::CorridorMirror { .. }));
        found.expect("queued")
    };
    let mut applied = ledger.clone();
    apply(&mut applied, queued.tx, tx_id(), queued.not_after_epoch, &queued.signers, 0)
        .expect("the ledger applies the mirror the service built");
    assert_eq!(applied.corridors[PARTNER].next_mirror, 1);
    assert!(applied.member_of_key(&k_key).is_some(), "the mirror seated the beneficiary");

    // The envelope is in flight and the entry gone: no second entry asks
    // the beneficiary again while it lands.
    service.poll().await;
    assert!(node.lock().pending().corridor_entry(PARTNER, 0).is_none());
}

/// **After the wait the corridor refuses, unsigned, once.** A send dated
/// `CORRIDOR_WAIT_DAYS` calendar days back is no longer mirrored: the
/// service submits the permissionless refusal, the ingress admits it
/// without a signer, a second poll builds no second envelope while the
/// first waits, and the ledger applies it.
#[tokio::test]
async fn corridor_service_refuses_after_the_wait_unsigned_and_once() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let ledger = ours_at(10, &honest);
    let node = build(solo_cfg(0), ledger.clone()).expect("a node");
    let day = 10 - edet_kernel::constants::CORRIDOR_WAIT_DAYS;
    let k_key = SigningKey::from_bytes(&[0x63; 32]).verifying_key().to_bytes();
    let stub = Arc::new(Stub { signer: Mutex::new(honest), body: Mutex::new(Some(sent_body(&k_key, day))) });
    let url = stub_partner(stub).await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service(&node, &url, &lines);

    service.poll().await;
    service.poll().await;
    let queued: Vec<SignedTx> = {
        let core = node.lock();
        core.mempool
            .iter()
            .map(|(tx, _)| tx.clone())
            .filter(|tx| matches!(tx.tx, Tx::CorridorRefuse { .. }))
            .collect()
    };
    assert_eq!(queued.len(), 1, "one refusal in flight, not one a poll: {:?}", lines.lock().unwrap());
    assert!(queued[0].signers.is_empty(), "permissionless");
    assert!(
        node.lock().pending().corridor_entry(PARTNER, 0).is_none(),
        "a send past the wait is not offered for a mirror"
    );
    let mut applied = ledger.clone();
    apply(&mut applied, queued[0].tx.clone(), tx_id(), queued[0].not_after_epoch, &[], 0)
        .expect("the ledger applies the refusal the service built");
    assert_eq!(applied.corridors[PARTNER].next_mirror, 1);
    assert!(applied.corridors[PARTNER].handled.is_empty(), "a refusal keeps no record");
}

/// **A crank another validator's copy already queued is the service's own
/// duty queued**: the ingress answers the service's copy `ET-ING-DUPLICATE`,
/// and the service says nothing, builds no second envelope and waits on the
/// queued one as on its own. Gossip of a peer's crank reaches a node before
/// its own service has built one, on every network of several validators.
///
/// Mutation that bites: drop the `ET_ING_DUPLICATE` arm of `Service::submit`;
/// the line "refused at the ingress" is said and nothing is remembered.
#[tokio::test]
async fn corridor_service_takes_a_peers_queued_copy_of_its_crank_as_its_own() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let ledger = ours_at(10, &honest);
    let node = build(solo_cfg(0), ledger).expect("a node");
    let day = 10 - edet_kernel::constants::CORRIDOR_WAIT_DAYS;
    let k_key = SigningKey::from_bytes(&[0x63; 32]).verifying_key().to_bytes();
    let stub = Arc::new(Stub { signer: Mutex::new(honest), body: Mutex::new(Some(sent_body(&k_key, day))) });
    let url = stub_partner(stub).await;
    let peers = Arc::new(Mutex::new(Vec::<String>::new()));
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    // The peer's service queued its refusal first, under its own nonce.
    service(&node, &url, &peers).poll().await;
    assert_eq!(queued(&node, |t| matches!(t, Tx::CorridorRefuse { .. })).len(), 1, "{:?}", peers.lock().unwrap());
    let ours = service(&node, &url, &lines);
    ours.poll().await;
    ours.poll().await;
    let said = lines.lock().unwrap().join("\n");
    assert!(!said.contains("refused at the ingress"), "a queued copy is no refusal: {said}");
    assert_eq!(queued(&node, |t| matches!(t, Tx::CorridorRefuse { .. })).len(), 1, "one entry, not one a service");
    assert_eq!(ours.remembered(), 1, "the duty waits on the queued envelope");
}

/// **A send the ledger could never mirror is refused at once**, not offered
/// and not left to hold the partner's line for the wait. A first payment to
/// a key with no row here below the seat unit opens no entry for the
/// beneficiary to sign; the service says why and submits the unsigned
/// refusal, which the ledger applies on the day of the send.
///
/// Mutation that bites: drop the `cannot_mirror` branch of the service; the
/// send waits (no refusal is queued).
#[tokio::test]
async fn corridor_service_refuses_at_once_a_send_that_cannot_be_mirrored() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let k_key = SigningKey::from_bytes(&[0x63; 32]).verifying_key().to_bytes();
    let ledger = ours_at(10, &honest);
    let unit = ledger.seat_price_minor();
    let mut body = sent_body(&k_key, 10);
    body["amount_minor"] = json!(unit - 1);
    let node = build(solo_cfg(0), ledger.clone()).expect("a node");
    let stub = Arc::new(Stub { signer: Mutex::new(honest), body: Mutex::new(Some(body)) });
    let url = stub_partner(stub.clone()).await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service(&node, &url, &lines);
    service.poll().await;
    assert!(node.lock().pending().corridor_entry(PARTNER, 0).is_none(), "no entry for a mirror the ledger refuses");
    let said = lines.lock().unwrap().join("\n");
    assert!(said.contains("cannot be mirrored here"), "{said}");
    let queued: Vec<SignedTx> = {
        let core = node.lock();
        core.mempool
            .iter()
            .map(|(tx, _)| tx.clone())
            .filter(|tx| matches!(tx.tx, Tx::CorridorRefuse { .. }))
            .collect()
    };
    assert_eq!(queued.len(), 1, "refused on the day of the send, with no wait: {said}");
    let mut applied = ledger.clone();
    apply(&mut applied, queued[0].tx.clone(), tx_id(), queued[0].not_after_epoch, &[], 0)
        .expect("the ledger applies a refusal before the wait where the mirror cannot apply");
    assert_eq!(applied.corridors[PARTNER].next_mirror, 1);

    // The same send at the unit is a mirror like any other: it waits.
    let node = build(solo_cfg(0), ledger).expect("a node");
    let mut body = sent_body(&k_key, 10);
    body["amount_minor"] = json!(unit);
    *stub.body.lock().unwrap() = Some(body);
    let service = service_for(&node, &url, &lines);
    service.poll().await;
    assert!(node.lock().pending().corridor_entry(PARTNER, 0).is_some(), "at the unit an entry is offered");
    assert_eq!(node.lock().mempool.len(), 0);
}

/// **A beneficiary who declined is not asked again.** The entry is gone
/// from the pool and no mirror waits for a block: the number is remembered
/// as declined and not offered again, not asked afresh every half minute for
/// as long as the wait lasts.
///
/// Mutation that bites: drop the `declined` insertion; a second entry opens.
#[tokio::test]
async fn corridor_service_does_not_offer_a_declined_mirror_again() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let k = SigningKey::from_bytes(&[0x63; 32]);
    let k_key = k.verifying_key().to_bytes();
    let node = build(solo_cfg(0), ours_at(10, &honest)).expect("a node");
    let stub = Arc::new(Stub { signer: Mutex::new(honest), body: Mutex::new(Some(sent_body(&k_key, 10))) });
    let url = stub_partner(stub).await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = Arc::new(
        Service::new(
            node.clone(),
            CorridorsConfig { poll_secs: 1, partners: [(PARTNER.to_string(), vec![url])].into() },
            Arc::new({
                let sink = lines.clone();
                move |line: &str| sink.lock().unwrap().push(line.to_string())
            }),
        )
        .reopening_after(std::time::Duration::ZERO),
    );
    service.poll().await;
    let digest = node.lock().pending().corridor_entry(PARTNER, 0).expect("an entry is offered").0;

    // The beneficiary says no.
    let req = PendingDeclineReq {
        digest: hex32(&digest),
        signer: k_key,
        signature: k.sign(&crate::serve::pending::decline_message(&digest)).to_bytes().to_vec(),
    };
    assert_eq!(pending_decline(&node, req).await["ok"], true);
    assert!(node.lock().pending().corridor_entry(PARTNER, 0).is_none());

    for _ in 0..3 {
        service.poll().await;
        assert!(
            node.lock().pending().corridor_entry(PARTNER, 0).is_none(),
            "the number is not offered again: {:?}",
            lines.lock().unwrap()
        );
    }
    assert_eq!(node.lock().replica.state.corridors[PARTNER].next_mirror, 0, "nothing was handled");
}

/// **The window, from one page**: three of the partner's sends, the first
/// to a fresh key under the seat unit (which the ledger could never
/// mirror), the others to two keys; one poll reads one page, which is the
/// evidence of all three (it is short), opens an entry for each of the two
/// beneficiaries and queues the refusal of the first at once; the second
/// beneficiary signs first and the ledger takes it ahead of the first, the
/// refusal then passes the watermark, the first beneficiary's mirror
/// passes it again; a second poll multiplies nothing.
///
/// Mutation that bites: read the head of the line alone (one entry per
/// corridor); the second beneficiary is not asked until the first is
/// handled.
#[tokio::test]
async fn corridor_service_handles_the_window_from_one_page_out_of_order() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let k1 = SigningKey::from_bytes(&[0x63; 32]);
    let k2 = SigningKey::from_bytes(&[0x65; 32]);
    let fresh = SigningKey::from_bytes(&[0x67; 32]).verifying_key().to_bytes();
    let ledger = ours_at(10, &honest);
    let unit = ledger.seat_price_minor();
    let node = build(solo_cfg(0), ledger.clone()).expect("a node");
    let mut under = sent_body(&fresh, 10);
    under["amount_minor"] = json!(unit - 1);
    let mut to_k1 = sent_body(&k1.verifying_key().to_bytes(), 10);
    to_k1["n"] = json!(1);
    let mut to_k2 = sent_body(&k2.verifying_key().to_bytes(), 10);
    to_k2["n"] = json!(2);
    let rows = json!([under, to_k1, to_k2]);
    let stub = Arc::new(Stub { signer: Mutex::new(honest), body: Mutex::new(Some(rows)) });
    let url = stub_partner(stub).await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service(&node, &url, &lines);

    service.poll().await;
    let entries: Vec<(u64, edet_view::pending::PendingEntry)> = node
        .lock()
        .pending()
        .corridor_entries(PARTNER)
        .into_iter()
        .map(|(n, (_, e))| (n, e.clone()))
        .collect();
    assert_eq!(entries.iter().map(|(n, _)| *n).collect::<Vec<_>>(), vec![1, 2], "an entry a number");
    // The poll asked for the window from the watermark and got the line's
    // three rows: short, so the one page is the evidence of every entry.
    let page_path = sends_page_path(OURS, 0, W);
    for (n, e) in &entries {
        let Tx::CorridorMirror { evidence, .. } = &e.tx else { panic!("a mirror") };
        assert_eq!(evidence.path, page_path, "send {n} carries the one page the poll read");
        let page: SendsPage = serde_json::from_slice(&evidence.body).expect("a page");
        assert_eq!(page.sends.len(), 3);
    }
    let refusals: Vec<SignedTx> = {
        let core = node.lock();
        core.mempool
            .iter()
            .map(|(tx, _)| tx.clone())
            .filter(|tx| matches!(tx.tx, Tx::CorridorRefuse { .. }))
            .collect()
    };
    assert_eq!(refusals.len(), 1, "the first is refused at once: {:?}", lines.lock().unwrap());

    // The second beneficiary signs first.
    let sign = |k: &SigningKey, e: &edet_view::pending::PendingEntry| PendingSignReq {
        tx: e.tx.clone(),
        nonce: e.nonce,
        not_after_epoch: e.not_after_epoch,
        required: e.required.clone(),
        min_sigs: 1,
        signer: k.verifying_key().to_bytes(),
        signature: k
            .sign(&tx_digest(OURS, &e.tx, &e.nonce, e.not_after_epoch).expect("digest"))
            .to_bytes()
            .to_vec(),
        invite: None,
    };
    let answer = pending_sign(&node, sign(&k2, &entries[1].1)).await;
    assert_eq!((answer["completed"].clone(), answer["queued"].clone()), (json!(true), json!(true)), "{answer}");
    let mut applied = ledger.clone();
    apply(
        &mut applied,
        entries[1].1.tx.clone(),
        tx_id(),
        entries[1].1.not_after_epoch,
        &[k2.verifying_key().to_bytes()],
        0,
    )
    .expect("the ledger takes the second ahead of the first");
    assert_eq!(
        (applied.corridors[PARTNER].next_mirror, applied.corridors[PARTNER].handled.contains_key(&2)),
        (0, true)
    );
    apply(&mut applied, refusals[0].tx.clone(), tx_id(), refusals[0].not_after_epoch, &[], 0).expect("the refusal");
    assert_eq!(applied.corridors[PARTNER].next_mirror, 1, "the watermark passes the refused number");
    let answer = pending_sign(&node, sign(&k1, &entries[0].1)).await;
    assert_eq!(answer["queued"], true, "{answer}");
    apply(
        &mut applied,
        entries[0].1.tx.clone(),
        tx_id(),
        entries[0].1.not_after_epoch,
        &[k1.verifying_key().to_bytes()],
        0,
    )
    .expect("the first beneficiary's mirror");
    assert_eq!(applied.corridors[PARTNER].next_mirror, 3, "and passes the prefix whole");
    edet_state::invariants::audit(&applied).expect("clean");

    // Everything is in flight: a second poll opens and queues nothing more.
    service.poll().await;
    assert!(node.lock().pending().corridor_entries(PARTNER).is_empty(), "{:?}", lines.lock().unwrap());
    assert_eq!(node.lock().mempool.len(), 3);
}

/// **A wide page is read once and a number acted on carries a page of its
/// own**: twelve sends on one page, more than `SHARED_PAGE_ROWS`, open
/// twelve entries in one poll, each with the evidence of its own number
/// (`from=n&limit=1`) and not the whole line.
///
/// Mutation that bites: share every page; each entry carries twelve rows.
#[tokio::test]
async fn corridor_service_reads_a_wide_page_once_and_an_entry_carries_its_own_row() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let node = build(solo_cfg(0), ours_at(10, &honest)).expect("a node");
    let rows: Vec<Value> = (0..12u8)
        .map(|i| {
            let key = SigningKey::from_bytes(&[0x70 + i; 32]).verifying_key().to_bytes();
            let mut row = sent_body(&key, 10);
            row["n"] = json!(u64::from(i));
            row
        })
        .collect();
    assert!(rows.len() > crate::corridor::SHARED_PAGE_ROWS);
    let stub = Arc::new(Stub { signer: Mutex::new(honest), body: Mutex::new(Some(Value::Array(rows))) });
    let url = stub_partner(stub).await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service(&node, &url, &lines);
    service.poll().await;
    let core = node.lock();
    let pool = core.pending();
    let entries = pool.corridor_entries(PARTNER);
    assert_eq!(entries.keys().copied().collect::<Vec<_>>(), (0..12).collect::<Vec<_>>());
    for (n, (_, e)) in &entries {
        let Tx::CorridorMirror { evidence, .. } = &e.tx else { panic!("a mirror") };
        assert_eq!(evidence.path, sends_page_path(OURS, *n, 1), "its own page");
        let page: SendsPage = serde_json::from_slice(&evidence.body).expect("a page");
        assert_eq!(page.sends.iter().map(|r| r.n).collect::<Vec<_>>(), vec![*n], "one row, its own");
    }
}

/// Where the partner has no send for the number the ledger waits on, the
/// service is quiet: that is the ordinary state of a corridor at rest.
#[tokio::test]
async fn corridor_service_is_quiet_where_the_partner_has_no_send_yet() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let node = build(solo_cfg(0), ours_at(10, &honest)).expect("a node");
    let stub = Arc::new(Stub { signer: Mutex::new(honest), body: Mutex::new(None) });
    let url = stub_partner(stub).await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service(&node, &url, &lines);
    service.poll().await;
    let said = lines.lock().unwrap().clone();
    assert!(said.iter().all(|l| !l.contains("refused")), "{said:?}");
    assert!(node.lock().pending().corridor_entries(PARTNER).is_empty());
    assert_eq!(node.lock().mempool.len(), 0);
}

/// A partner node that answers a page of its record of our line
/// (`/corridor/<ours>/mirrors?from=&limit=`) with a 404, recording the numbers
/// each page was asked from and, in `most`, how many pages it held at once.
/// It holds a page until the last of its `SETTLE_CONCURRENCY`, counted as they
/// arrive, is there too: a service that asks that many together is answered,
/// one that asks fewer is never answered, and one that asks more is counted.
async fn stub_mirrors(asked: Arc<Mutex<Vec<u64>>>, most: Arc<AtomicUsize>) -> String {
    let arrived = Arc::new(tokio::sync::watch::Sender::new(0usize));
    let held = Arc::new(AtomicUsize::new(0));
    let app = axum::Router::new().route(
        "/corridor/:ours/mirrors",
        get(move |OriginalUri(uri): OriginalUri| {
            let (asked, most, arrived, held) = (asked.clone(), most.clone(), arrived.clone(), held.clone());
            async move {
                let from = uri
                    .query()
                    .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("from=")))
                    .and_then(|f| f.parse().ok())
                    .expect("a page query");
                asked.lock().unwrap().push(from);
                most.fetch_max(held.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                let mut mine = 0;
                arrived.send_modify(|n| {
                    *n += 1;
                    mine = *n;
                });
                let last_of_mine = mine.div_ceil(SETTLE_CONCURRENCY) * SETTLE_CONCURRENCY;
                let _ = arrived.subscribe().wait_for(|&n| n >= last_of_mine).await;
                held.fetch_sub(1, Ordering::SeqCst);
                StatusCode::NOT_FOUND.into_response()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("addr"));
    tokio::spawn(async move { axum::serve(listener, app).await });
    url
}

/// **A page the partner does not answer for starves none of the others**:
/// the sends in flight are read by the page of the partner's record, a
/// run a page, from a cursor that moves on past the last run asked, so
/// ten runs are read eight to a poll and the next poll is not the same
/// eight again; and four at a time, so slow answers do not queue behind
/// one another. The stub answers a page only once four are asked together
/// and counts the most it held, so the four are seen and not timed.
///
/// Mutation that bites: ask the first `MAX_SETTLE_PAGES_PER_POLL` runs
/// every poll, or one after another; the second poll repeats the first,
/// or the first page is never answered.
#[tokio::test]
async fn corridor_service_rotates_through_the_sends_in_flight_four_at_a_time() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let spaced = (0..10).map(|i| 10 * i);
    let node = build(solo_cfg(0), with_sends_in_flight(spaced, &honest)).expect("a node");
    let asked = Arc::new(Mutex::new(Vec::<u64>::new()));
    let most = Arc::new(AtomicUsize::new(0));
    let url = stub_mirrors(asked.clone(), most.clone()).await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service(&node, &url, &lines);

    within("the first poll is answered, four pages together", service.poll()).await;
    let mut first = std::mem::take(&mut *asked.lock().unwrap());
    first.sort();
    assert_eq!(first, (0..8).map(|i| 10 * i).collect::<Vec<u64>>(), "the first poll asks eight pages");
    assert_eq!(most.load(Ordering::SeqCst), SETTLE_CONCURRENCY, "four at a time, no more and no fewer");

    within("the second poll is answered, four pages together", service.poll()).await;
    let mut second = std::mem::take(&mut *asked.lock().unwrap());
    second.sort();
    assert_eq!(second, vec![0, 10, 20, 30, 40, 50, 80, 90], "the next poll goes on from where the last stopped");
}

/// **A redirect is a fault**, not followed: the operator named the
/// address, and a partner that answers with another is not answering for
/// it. Nothing is opened and the service says it was answered 302.
///
/// Mutation that bites: let the service use a client that follows
/// redirects; the redirected stub's honest answer opens an entry.
#[tokio::test]
async fn corridor_service_does_not_follow_a_redirect() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let k_key = SigningKey::from_bytes(&[0x63; 32]).verifying_key().to_bytes();
    let node = build(solo_cfg(0), ours_at(10, &honest)).expect("a node");
    let stub = Arc::new(Stub { signer: Mutex::new(honest), body: Mutex::new(Some(sent_body(&k_key, 10))) });
    let target = stub_partner(stub).await;
    let app = axum::Router::new().route(
        "/corridor/:ours/sends",
        get(move |OriginalUri(uri): OriginalUri| {
            let to = format!("{target}{}", uri.path_and_query().map_or("", |p| p.as_str()));
            async move { (StatusCode::FOUND, [(axum::http::header::LOCATION, to)]).into_response() }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("addr"));
    tokio::spawn(async move { axum::serve(listener, app).await });
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service(&node, &url, &lines);
    service.poll().await;
    assert!(node.lock().pending().corridor_entries(PARTNER).is_empty(), "the redirect was not followed");
    let said = lines.lock().unwrap().join("\n");
    assert!(said.contains("302"), "{said}");
}

/// **Some URLs say 404 and others fail: said once for the number**, as
/// absent with the faults, and never as `ET-COR-004` at every poll.
///
/// Mutation that bites: return `Asked::Heard` for a 404 beside a fault; the
/// refusal is said with its code.
#[tokio::test]
async fn corridor_service_says_an_absent_send_beside_failures_once() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let node = build(solo_cfg(0), ours_at(10, &honest)).expect("a node");
    let stub = Arc::new(Stub { signer: Mutex::new(honest), body: Mutex::new(None) });
    let up = stub_partner(stub).await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = lines.clone();
    let service = Arc::new(Service::new(
        node.clone(),
        CorridorsConfig {
            poll_secs: 1,
            partners: [(PARTNER.to_string(), vec![up, "http://127.0.0.1:1".to_string()])].into(),
        },
        Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_string())),
    ));
    for _ in 0..3 {
        service.poll().await;
    }
    let said = lines.lock().unwrap().clone();
    assert!(said.iter().all(|l| !l.contains("ET-COR-004")), "{said:?}");
    let absent = |path: &str| {
        said.iter()
            .filter(|l| l.contains("absent where it answered") && l.contains(path))
            .count()
    };
    assert_eq!(absent("/sends?from=0"), 1, "said once for the page: {said:?}");
    assert_eq!(absent("/network/validators"), 1, "and once for the set: {said:?}");
}

/// **What the service remembers of a number is dropped once the ledger is
/// past it**: a refusal said for the send at the head, a settlement said
/// for a send of ours, an envelope in flight, a declined number. The maps
/// grew with every number a corridor ever handled.
///
/// Mutation that bites: drop `forget_past`; the maps keep the lines.
#[tokio::test]
async fn corridor_service_forgets_the_numbers_the_ledger_is_past() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let forger = SigningKey::from_bytes(&[0x62; 32]);
    let k_key = SigningKey::from_bytes(&[0x63; 32]).verifying_key().to_bytes();
    let node = build(solo_cfg(0), with_sends_in_flight(0..2, &honest)).expect("a node");
    let stub = Arc::new(Stub { signer: Mutex::new(forger), body: Mutex::new(Some(sent_body(&k_key, 10))) });
    let url = stub_partner(stub).await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service(&node, &url, &lines);
    service.poll().await;
    assert!(service.remembered() > 0, "the forgery was said for the send at the head");

    // The ledger moves past the head, and our sends are settled.
    {
        let mut core = node.lock();
        let st = &mut core.replica.state;
        let c = st.corridors.get_mut(&PARTNER.to_string()).expect("the corridor");
        c.next_mirror = 1;
        let settled: Vec<ContractId> = std::mem::take(&mut c.in_flight).into_values().collect();
        c.waiting.clear();
        for id in settled {
            if let Some(send) = st.contracts.get_mut(&id).and_then(|c| c.send.as_mut()) {
                send.status = SendStatus::Mirrored;
            }
        }
    }
    service.poll().await;
    let said = lines.lock().unwrap().join("\n");
    assert_eq!(service.remembered(), 1, "only what is said for the new head remains: {said}");
}
