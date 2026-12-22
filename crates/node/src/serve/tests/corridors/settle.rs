//! Tests of the corridor service settling, refusing and forwarding sends.

use std::sync::{Arc, Mutex};

use axum::extract::OriginalUri;
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use axum::routing::get;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};

use edet_kernel::constants::CORRIDOR_WINDOW as W;
use edet_state::apply;
use edet_state::attest::attest_digest;
use edet_state::corridor::{mirrors_page_path, sends_page_path, SendsPage};
use edet_state::tx::Tx;
use edet_state::types::{Party, SendStatus};

use crate::block::{dev_secret, hex32, pubkey_of, SignedTx};
use crate::corridor::{CorridorsConfig, Service};
use crate::serve::tests::solo_cfg;
use crate::serve::{build, Node};

use super::{
    commit_queued, hex, mirrors_body, open_with, ours_at, reads_as_a_validator, record, sent_body, service,
    stub_partner, tx_id, with_sends_in_flight, Stub, OURS, PARTNER,
};

/// A partner node answering a page of its record of `OURS`'s line from
/// `statuses` (a number not named reads `pending`), attested by `signer`
/// at height 12, counting the pages it served.
async fn stub_record(signer: SigningKey, statuses: Vec<(u64, &'static str)>, hits: Arc<Mutex<usize>>) -> String {
    let app = axum::Router::new().route(
        "/corridor/:ours/mirrors",
        get(move |OriginalUri(uri): OriginalUri, headers: HeaderMap| {
            let (signer, statuses, hits) = (signer.clone(), statuses.clone(), hits.clone());
            async move {
                *hits.lock().unwrap() += 1;
                let query: std::collections::HashMap<String, u64> = uri
                    .query()
                    .unwrap_or("")
                    .split('&')
                    .filter_map(|kv| kv.split_once('='))
                    .map(|(k, v)| (k.to_string(), v.parse().expect("a page query")))
                    .collect();
                let (from, limit) = (query["from"], query["limit"]);
                let rows: Vec<(u64, &str)> = (from..from + limit)
                    .map(|n| (n, statuses.iter().find(|(m, _)| *m == n).map_or("pending", |(_, s)| *s)))
                    .collect();
                let bytes = serde_json::to_vec(&mirrors_body(from, &rows)).expect("json");
                let mut res = bytes.clone().into_response();
                let nonce = headers
                    .get(crate::attest::NONCE_HEADER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(crate::attest::parse_nonce);
                if let Some(nonce) = nonce {
                    let path = uri.path_and_query().expect("a path").as_str();
                    let digest = attest_digest(PARTNER, 12, "GET", path, &nonce, &bytes);
                    let value = format!(
                        "12.{}.{}",
                        hex32(&signer.verifying_key().to_bytes()),
                        hex(&signer.sign(&digest).to_bytes())
                    );
                    res.headers_mut()
                        .insert(crate::attest::ATTEST_HEADER, value.parse().expect("header"));
                }
                res
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("addr"));
    tokio::spawn(async move { axum::serve(listener, app).await });
    url
}

/// The transactions of a kind waiting in the node's mempool.
fn in_mempool(node: &Arc<Node>, which: fn(&Tx) -> bool) -> Vec<SignedTx> {
    let core = node.lock();
    core.mempool
        .iter()
        .map(|(tx, _)| tx.clone())
        .filter(|tx| which(&tx.tx))
        .collect()
}

/// **Our sends in flight settle a page at a time.** Three sends in flight;
/// the partner's record says the first mirrored, the second refused and
/// the third pending: one poll reads one page of the record and submits
/// ONE settlement carrying it, which the ledger applies by closing the
/// first, refunding the second and leaving the third in flight; the next
/// poll builds nothing more while that one waits for a block.
///
/// Mutation that bites: settle a number at a time (an envelope per send
/// handled), or read a page per number; two envelopes are queued, or
/// three pages read.
#[tokio::test]
async fn corridor_service_settles_a_page_of_sends_at_once() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let ledger = with_sends_in_flight(0..3, &honest);
    let node = build(solo_cfg(0), ledger.clone()).expect("a node");
    let hits = Arc::new(Mutex::new(0usize));
    let url = stub_record(honest, vec![(0, "mirrored"), (1, "refused")], hits.clone()).await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service(&node, &url, &lines);

    service.poll().await;
    let settles = in_mempool(&node, |tx| matches!(tx, Tx::CorridorSettle { .. }));
    assert_eq!(settles.len(), 1, "one settlement for the page: {:?}", lines.lock().unwrap());
    assert_eq!(*hits.lock().unwrap(), 1, "one page read for three sends");
    let Tx::CorridorSettle { evidence, .. } = &settles[0].tx else { unreachable!() };
    assert_eq!(evidence.path, mirrors_page_path(OURS, 0, 3), "the run of the sends in flight");
    assert!(settles[0].signers.is_empty(), "permissionless");
    let mut applied = ledger.clone();
    apply(&mut applied, settles[0].tx.clone(), tx_id(), settles[0].not_after_epoch, &[], 0)
        .expect("the ledger applies the settlement the service built");
    assert_eq!(
        [0, 1, 2].map(|n| record(&applied, PARTNER, n).status),
        [SendStatus::Mirrored, SendStatus::Refunded, SendStatus::Sent],
        "two settled by one page, one still in flight"
    );
    assert_eq!(applied.corridors[PARTNER].in_flight.keys().copied().collect::<Vec<_>>(), vec![2]);

    service.poll().await;
    assert_eq!(
        in_mempool(&node, |tx| matches!(tx, Tx::CorridorSettle { .. })).len(),
        1,
        "the next poll multiplies nothing while the first waits: {:?}",
        lines.lock().unwrap()
    );
    assert_eq!(*hits.lock().unwrap(), 1, "nor reads the page again");
}

/// **Refusals go out a page at a time.** A page of the partner's line
/// with three silent sends past their wait and one inside it: one poll
/// submits ONE refusal carrying the page (and offers the fourth to its
/// beneficiary), and the ledger refuses the three due ones and only them;
/// the next poll builds no second refusal while the first waits.
///
/// Mutation that bites: refuse a number at a time; three refusals are
/// queued, each carrying its own page.
#[tokio::test]
async fn corridor_service_refuses_a_page_at_a_time() {
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let ledger = ours_at(10, &honest);
    let node = build(solo_cfg(0), ledger.clone()).expect("a node");
    let past = 10 - edet_kernel::constants::CORRIDOR_WAIT_DAYS;
    let rows: Vec<Value> = (0..4u8)
        .map(|i| {
            let key = SigningKey::from_bytes(&[0x70 + i; 32]).verifying_key().to_bytes();
            let mut row = sent_body(&key, if i < 3 { past } else { 10 });
            row["n"] = json!(u64::from(i));
            row
        })
        .collect();
    let stub = Arc::new(Stub { signer: Mutex::new(honest), body: Mutex::new(Some(Value::Array(rows))) });
    let url = stub_partner(stub).await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service(&node, &url, &lines);

    service.poll().await;
    let refusals = in_mempool(&node, |tx| matches!(tx, Tx::CorridorRefuse { .. }));
    assert_eq!(refusals.len(), 1, "one refusal for the page: {:?}", lines.lock().unwrap());
    let Tx::CorridorRefuse { evidence, .. } = &refusals[0].tx else { unreachable!() };
    assert_eq!(evidence.path, sends_page_path(OURS, 0, W), "the page the poll read");
    let carried: SendsPage = serde_json::from_slice(&evidence.body).expect("a page");
    assert_eq!(carried.sends.len(), 4);
    assert!(node.lock().pending().corridor_entry(PARTNER, 3).is_some(), "the one inside its wait is offered");
    let mut applied = ledger.clone();
    apply(&mut applied, refusals[0].tx.clone(), tx_id(), refusals[0].not_after_epoch, &[], 0)
        .expect("the ledger refuses the page's due numbers");
    let c = &applied.corridors[PARTNER];
    assert_eq!(c.next_mirror, 3, "the three due are refused and passed");
    assert!(edet_state::corridor::unhandled(c, 3), "and the one inside its wait is not");

    service.poll().await;
    assert_eq!(
        in_mempool(&node, |tx| matches!(tx, Tx::CorridorRefuse { .. })).len(),
        1,
        "no second refusal while the first waits: {:?}",
        lines.lock().unwrap()
    );
}

/// **A hub forwards a routed send, and refuses one it cannot carry.** Our
/// ledger holds the corridor to the partner (inbound) and one to the next
/// chain with its forwarding dial on (outbound), the inbound row funded
/// by a founder's send to the partner. On one page of the partner's line:
/// a send routed to the next chain is forwarded, unsigned and opening no
/// mirror entry, and the ledger records our own send toward the next
/// chain for it; a send routed to a chain this ledger has no corridor to
/// is forwarded, refused at commit (`ET-COR-015`), said once, rested and
/// built again after the rest, and refused once its wait is over; a send
/// whose route names this chain can never stand and is refused at once.
///
/// Mutations that bite: offer a routed send as a mirror (an entry opens);
/// drop the rest (the refused forward is built again every poll); drop
/// `cannot_forward` from the refusal's rule (the third waits its wait).
#[tokio::test]
async fn corridor_service_forwards_a_routed_send_and_refuses_one_it_cannot_carry() {
    use edet_state::corridor::{handling_of, WireMirrorStatus};
    const NEXT: &str = "edet-next";
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    // A second inside calendar day `d`, the clock a block carries.
    let day = |d: u64| edet_kernel::constants::epoch_start(d) + 100;
    let mut ledger = ours_at(10, &honest);
    open_with(&mut ledger, NEXT, vec![([0x5b; 32], 1)], true);
    let (key0, key2) = (pubkey_of(&dev_secret(0)), pubkey_of(&dev_secret(2)));
    let far = SigningKey::from_bytes(&[0x71; 32]).verifying_key().to_bytes();
    // Founder 2 earns standing as any member does: founder 0 lends to it
    // and is repaid, which stakes it.
    let lend = Tx::Sale {
        seller: Party::Member(0),
        buyer: Party::Member(2),
        amount: 1_000.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    apply(&mut ledger, lend, tx_id(), 30, &[key0, key2], 0).expect("founder 0 lends");
    apply(&mut ledger, Tx::repayment(2, 0, 1_000.0), tx_id(), 30, &[key2, key0], 0).expect("and is repaid");
    apply(
        &mut ledger,
        Tx::CorridorSend {
            sender: 2,
            partner: PARTNER.into(),
            beneficiary: far,
            amount: 100.0,
            maturity_epochs: 30,
            route: vec![],
        },
        tx_id(),
        30,
        &[key2],
        0,
    )
    .expect("a founder's send funds the inbound row");
    let in_row = ledger.corridors[PARTNER].row;
    assert_eq!(ledger.members[&in_row].pos, 10_000, "the inbound row holds what the send paid it");
    let node = build(solo_cfg(0), ledger.clone()).expect("a node");
    let routed = |n: u64, route: &[&str]| {
        let c = SigningKey::from_bytes(&[0x80 + n as u8; 32]).verifying_key().to_bytes();
        let mut row = sent_body(&c, 10);
        row["n"] = json!(n);
        row["amount_minor"] = json!(1_000u64);
        row["route"] = json!(route);
        row
    };
    let rows = json!([routed(0, &[NEXT]), routed(1, &["edet-nowhere"]), routed(2, &[NEXT, OURS])]);
    let stub = Arc::new(Stub { signer: Mutex::new(honest), body: Mutex::new(Some(rows)) });
    let url = stub_partner(stub).await;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    reads_as_a_validator(&node);
    let sink = lines.clone();
    let service = Arc::new(
        Service::new(
            node.clone(),
            CorridorsConfig { poll_secs: 1, partners: [(PARTNER.to_string(), vec![url])].into() },
            Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_string())),
        )
        .retrying_forwards_after(std::time::Duration::from_secs(600)),
    );
    let forwards = |node: &Arc<Node>| {
        let mut numbers: Vec<u64> = in_mempool(node, |tx| matches!(tx, Tx::CorridorForward { .. }))
            .iter()
            .filter_map(|stx| match &stx.tx {
                Tx::CorridorForward { n, .. } => Some(*n),
                _ => None,
            })
            .collect();
        numbers.sort();
        numbers
    };
    let said = |what: &str| lines.lock().unwrap().iter().filter(|l| l.contains(what)).count();

    service.poll().await;
    assert_eq!(forwards(&node), vec![0, 1], "the two that may yet stand: {:?}", lines.lock().unwrap());
    assert!(node.lock().pending().corridor_entries(PARTNER).is_empty(), "a routed send is never a mirror entry");
    assert_eq!(said("send 2 cannot be forwarded here"), 1, "{:?}", lines.lock().unwrap());
    assert_eq!(in_mempool(&node, |tx| matches!(tx, Tx::CorridorRefuse { .. })).len(), 1, "refused at once");

    commit_queued(&node, day(10));
    {
        let core = node.lock();
        let st = &core.replica.state;
        let inbound = &st.corridors[PARTNER];
        assert_eq!(handling_of(inbound, 0), WireMirrorStatus::Pending, "forwarded, waiting on the next chain");
        assert_eq!(handling_of(inbound, 2), WireMirrorStatus::Refused, "refused at once");
        assert!(edet_state::corridor::unhandled(inbound, 1), "the third waits");
        let onward = &st.corridors[NEXT];
        assert_eq!(onward.in_flight.len(), 1, "our own send toward the next chain");
        assert_eq!(record(st, NEXT, 0).forwarded_from, Some((in_row, 0)));
    }

    // The refused forward is said once and rested.
    service.poll().await;
    assert_eq!(forwards(&node), Vec::<u64>::new(), "rested: {:?}", lines.lock().unwrap());
    let refused = "send 1 is not forwarded: the ledger refused it at commit: ET-COR-015";
    assert_eq!(said(refused), 1, "said: {:?}", lines.lock().unwrap());
    service.poll().await;
    assert_eq!((forwards(&node), said(refused)), (Vec::<u64>::new(), 1), "said once, still resting");
    service.forward_rests_are_over();
    service.poll().await;
    assert_eq!(forwards(&node), vec![1], "built again after the rest");
    assert_eq!(said(refused), 1);
    assert!(node.lock().pending().corridor_entries(PARTNER).is_empty());

    // Three calendar days on, the wait is over: refused like any send.
    commit_queued(&node, day(13));
    service.poll().await;
    assert_eq!(forwards(&node), Vec::<u64>::new(), "not built again past the wait");
    let refusals = in_mempool(&node, |tx| matches!(tx, Tx::CorridorRefuse { .. }));
    assert_eq!(refusals.len(), 1, "{:?}", lines.lock().unwrap());
    commit_queued(&node, day(13) + 1);
    let core = node.lock();
    let inbound = &core.replica.state.corridors[PARTNER];
    assert_eq!(handling_of(inbound, 1), WireMirrorStatus::Refused, "refused after its wait");
    assert_eq!(inbound.next_mirror, 3, "the watermark passes the line, the forward held no place in it");
    assert_eq!(handling_of(inbound, 0), WireMirrorStatus::Pending, "while it waits on the next chain's word");
}
