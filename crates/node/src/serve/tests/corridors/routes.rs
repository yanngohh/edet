//! Tests of routes through the corridors, and of the forged claims the route reads refuse.

use std::sync::{Arc, Mutex};

use axum::extract::OriginalUri;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};

use edet_kernel::constants::CORRIDOR_WINDOW as W;
use edet_state::attest::attest_digest;
use edet_state::corridor::sends_page_path;
use edet_state::tx::Tx;

use crate::block::{hex32, SignedTx};
use crate::corridor::{CorridorsConfig, Service};
use crate::serve::auth::{body_digest, viewer_auth_message};
use crate::serve::core::{source_key, CLAIM_ALLOWANCE_CAPACITY, READ_BUCKET_CAPACITY, TX_BUCKET_CAPACITY};
use crate::serve::http::PAGE_COST;
use crate::serve::refusal::ET_ING_RATE;
use crate::serve::sealed::SEALED_HEADER;
use crate::serve::tests::{get_json, next_nonce, now_secs, solo_cfg, start_solo, viewer_nonce};
use crate::serve::{build, submit, Node};

use super::{
    attested, chain, get_bytes, hex, open, ours_at, page_of, partner_nodes, partner_with_traffic, queued, read_signed,
    reads_as_a_validator, sent_body, service_over, set_of, validator_signers, OURS, PARTNER,
};

/// A partner node `chain` answering `/corridors/<to>` with `rows[to]`
/// (404 for any other) and its own plain route search
/// `/corridor/route?to=<to>` with `routes[to]` (404 for any other),
/// each attested by `signer` at height 12 over the path and query as
/// asked, counting the rows and the routes it served.
async fn stub_rows(
    chain: &'static str,
    signer: SigningKey,
    rows: std::collections::BTreeMap<String, Value>,
    hits: Arc<Mutex<usize>>,
    routes: std::collections::BTreeMap<String, Value>,
    route_hits: Arc<Mutex<usize>>,
) -> String {
    #[derive(serde::Deserialize)]
    struct To {
        to: String,
    }
    let attested = move |signer: &SigningKey, uri: &axum::http::Uri, headers: &HeaderMap, row: &Value| {
        let bytes = serde_json::to_vec(row).expect("json");
        let mut res = bytes.clone().into_response();
        let nonce = headers
            .get(crate::attest::NONCE_HEADER)
            .and_then(|v| v.to_str().ok())
            .and_then(crate::attest::parse_nonce);
        if let Some(nonce) = nonce {
            let path = uri.path_and_query().map_or(uri.path(), |p| p.as_str());
            let digest = attest_digest(chain, 12, "GET", path, &nonce, &bytes);
            let value =
                format!("12.{}.{}", hex32(&signer.verifying_key().to_bytes()), hex(&signer.sign(&digest).to_bytes()));
            res.headers_mut()
                .insert(crate::attest::ATTEST_HEADER, value.parse().expect("header"));
        }
        res
    };
    let (row_signer, route_signer) = (signer.clone(), signer);
    let app = axum::Router::new()
        .route(
            "/corridors/:to",
            get(
                move |OriginalUri(uri): OriginalUri,
                      axum::extract::Path(to): axum::extract::Path<String>,
                      headers: HeaderMap| {
                    let (signer, rows, hits) = (row_signer.clone(), rows.clone(), hits.clone());
                    async move {
                        let Some(row) = rows.get(&to) else { return StatusCode::NOT_FOUND.into_response() };
                        *hits.lock().unwrap() += 1;
                        attested(&signer, &uri, &headers, row)
                    }
                },
            ),
        )
        .route(
            "/corridor/route",
            get(
                move |OriginalUri(uri): OriginalUri,
                      axum::extract::Query(q): axum::extract::Query<To>,
                      headers: HeaderMap| {
                    let (signer, routes, hits) = (route_signer.clone(), routes.clone(), route_hits.clone());
                    async move {
                        let Some(route) = routes.get(&q.to) else { return StatusCode::NOT_FOUND.into_response() };
                        *hits.lock().unwrap() += 1;
                        attested(&signer, &uri, &headers, route)
                    }
                },
            ),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("addr"));
    tokio::spawn(async move { axum::serve(listener, app).await });
    url
}

/// **A route is found through a partner that forwards.** Our ledger holds
/// corridors to two partners; each one's row for its corridor to a far
/// chain is attested by the validator this ledger records for it, the
/// hub's open with its dial on, the other's open with its dial off. The
/// search names the hub alone, with this ledger's rate to it, this node's
/// word on its rate toward us and the hub's node's word on the far
/// chain's rate toward the hub; the second search is answered from the
/// cache, no partner read; a chain id no path carries is a 400; the hub
/// itself is reached directly.
///
/// Mutation that bites: list a partner whose dial is off; drop the
/// cache, and the second search reads both partners again; run the deeper
/// level whatever the first found, and `hops=2` asks the partners for
/// their own search.
#[tokio::test]
async fn a_route_is_found_through_a_partner_that_forwards() {
    const HUB: &str = "edet-hub";
    const DULL: &str = "edet-dull";
    const FAR: &str = "edet-far";
    let (hub_key, dull_key) = (SigningKey::from_bytes(&[0x91; 32]), SigningKey::from_bytes(&[0x92; 32]));
    let mut st = chain(OURS);
    open(&mut st, HUB, vec![(hub_key.verifying_key().to_bytes(), 1)]);
    open(&mut st, DULL, vec![(dull_key.verifying_key().to_bytes(), 1)]);
    let row = |forwarding: bool| {
        json!({
            "partner": FAR, "row": 9, "status": "open", "rate_ppb": 1_000_000_000u64, "forwarding": forwarding,
            "forwards_pending": 0, "sends_in_flight": 0, "partner_rate_ppb": 1_100_000_000u64,
            "partner_forwarding": null,
        })
    };
    let (hub_hits, dull_hits) = (Arc::new(Mutex::new(0usize)), Arc::new(Mutex::new(0usize)));
    let deeper = Arc::new(Mutex::new(0usize));
    let hub_url = stub_rows(
        HUB,
        hub_key,
        [(FAR.to_string(), row(true))].into(),
        hub_hits.clone(),
        [(FAR.to_string(), json!({ "to": FAR, "direct": false, "via": [] }))].into(),
        deeper.clone(),
    )
    .await;
    let dull_url = stub_rows(
        DULL,
        dull_key,
        [(FAR.to_string(), row(false))].into(),
        dull_hits.clone(),
        Default::default(),
        deeper.clone(),
    )
    .await;
    let (node, port) = start_solo(st).await;
    node.partner_rates
        .lock()
        .unwrap()
        .insert(HUB.into(), crate::corridor::PartnerRate { rate_ppb: 990_000_000, forwarding: false, height: 3 });
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = lines.clone();
    let service = Arc::new(Service::new(
        node.clone(),
        CorridorsConfig {
            poll_secs: 1,
            partners: [(HUB.to_string(), vec![hub_url]), (DULL.to_string(), vec![dull_url])].into(),
        },
        Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_string())),
    ));
    service.serve_routes();
    let client = reqwest::Client::new();

    assert_eq!(crate::corridor::route_reads(&node, FAR, 1), 2, "both partners are to be asked");
    let found = get_json(&client, port, &format!("/corridor/route?to={FAR}")).await;
    assert_eq!(
        found,
        json!({
            "to": FAR, "direct": false,
            "via": [{
                "partner": HUB, "rate_ppb": edet_state::corridor::RATE_ONE_PPB,
                "partner_rate_ppb": 990_000_000u64, "onward_rate_ppb": 1_100_000_000u64,
            }],
        }),
        "{:?}",
        lines.lock().unwrap()
    );
    assert_eq!((*hub_hits.lock().unwrap(), *dull_hits.lock().unwrap()), (1, 1));
    assert_eq!(crate::corridor::route_reads(&node, FAR, 1), 0, "both answers are cached");
    let again = get_json(&client, port, &format!("/corridor/route?to={FAR}")).await;
    assert_eq!(again, found);
    assert_eq!((*hub_hits.lock().unwrap(), *dull_hits.lock().unwrap()), (1, 1), "the cache answered");
    // A way one partner deep ends the search at the first level, whatever
    // depth was asked, and `hops=1` is the default spelled out.
    for hops in ["1", "2"] {
        let asked = get_json(&client, port, &format!("/corridor/route?to={FAR}&hops={hops}")).await;
        assert_eq!(asked, found, "hops={hops}");
    }
    assert_eq!(*deeper.lock().unwrap(), 0, "no partner was asked for its own search");

    let direct = get_json(&client, port, &format!("/corridor/route?to={HUB}")).await;
    assert_eq!((direct["direct"].clone(), direct["via"].clone()), (json!(true), json!([])), "{direct}");
    let bad = client
        .get(format!("http://127.0.0.1:{port}/corridor/route?to=a%2Fb"))
        .send()
        .await
        .expect("get");
    assert_eq!(bad.status(), reqwest::StatusCode::BAD_REQUEST);
}

/// **A route two partners deep is found when the first level is empty,
/// and only at `hops=2`.** Our ledger holds corridors to a hub and to a
/// dull partner, neither with a corridor to the far chain; the hub's own
/// search to it, attested by the validator this ledger records for the
/// hub, names its partner NEXT (with its rate toward the hub and the far
/// chain's rate toward NEXT) beside entries that cannot stand (this
/// chain, the hub itself, the far chain, a way that is itself two deep);
/// the dull partner's names nobody. `hops=1` names no way and asks no
/// partner for its search; `hops=2` names one, (HUB, NEXT), with the hub's
/// rate toward us from this node's own sight; the second deep search is
/// answered from the cache, none of the partners read again; a depth that
/// is none is a 400.
///
/// Mutation that bites: keep an entry naming this chain or the hub as the
/// next; share the first level's cache key, and the deeper answer is
/// never asked once the first level has been; let `hops=1` run the second
/// level.
#[tokio::test]
async fn a_route_two_partners_deep_is_found_when_the_first_level_is_empty() {
    const HUB: &str = "edet-hub";
    const DULL: &str = "edet-dull";
    const FAR: &str = "edet-far";
    const NEXT: &str = "edet-next";
    let (hub_key, dull_key) = (SigningKey::from_bytes(&[0x93; 32]), SigningKey::from_bytes(&[0x94; 32]));
    let mut st = chain(OURS);
    open(&mut st, HUB, vec![(hub_key.verifying_key().to_bytes(), 1)]);
    open(&mut st, DULL, vec![(dull_key.verifying_key().to_bytes(), 1)]);
    let entry = |partner: &str, next: Option<&str>, back: u64, onward: u64| {
        json!({
            "partner": partner, "rate_ppb": 1_000_000_000u64, "partner_rate_ppb": back,
            "next": next, "onward_rate_ppb": onward,
        })
    };
    let hub_route = json!({
        "to": FAR, "direct": false,
        "via": [
            entry(NEXT, None, 1_050_000_000, 1_200_000_000),
            entry(OURS, None, 1, 1),
            entry(HUB, None, 2, 2),
            entry(FAR, None, 3, 3),
            entry("edet-deep", Some("edet-x"), 4, 4),
        ],
    });
    let dull_route = json!({ "to": FAR, "direct": false, "via": [] });
    let (hub_rows, dull_rows) = (Arc::new(Mutex::new(0usize)), Arc::new(Mutex::new(0usize)));
    let (hub_routes, dull_routes) = (Arc::new(Mutex::new(0usize)), Arc::new(Mutex::new(0usize)));
    let hub_url = stub_rows(
        HUB,
        hub_key,
        Default::default(),
        hub_rows.clone(),
        [(FAR.to_string(), hub_route)].into(),
        hub_routes.clone(),
    )
    .await;
    let dull_url = stub_rows(
        DULL,
        dull_key,
        Default::default(),
        dull_rows.clone(),
        [(FAR.to_string(), dull_route)].into(),
        dull_routes.clone(),
    )
    .await;
    let (node, port) = start_solo(st).await;
    node.partner_rates
        .lock()
        .unwrap()
        .insert(HUB.into(), crate::corridor::PartnerRate { rate_ppb: 990_000_000, forwarding: false, height: 3 });
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = lines.clone();
    let service = Arc::new(Service::new(
        node.clone(),
        CorridorsConfig {
            poll_secs: 1,
            partners: [(HUB.to_string(), vec![hub_url]), (DULL.to_string(), vec![dull_url])].into(),
        },
        Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_string())),
    ));
    service.serve_routes();
    let client = reqwest::Client::new();
    let routes_asked = || (*hub_routes.lock().unwrap(), *dull_routes.lock().unwrap());

    assert_eq!(
        (crate::corridor::route_reads(&node, FAR, 1), crate::corridor::route_reads(&node, FAR, 2)),
        (2, 4),
        "a read of each partner, and at two hops a second of each"
    );
    let shallow = get_json(&client, port, &format!("/corridor/route?to={FAR}")).await;
    assert_eq!(shallow, json!({ "to": FAR, "direct": false, "via": [] }), "{:?}", lines.lock().unwrap());
    assert_eq!(routes_asked(), (0, 0), "hops=1 asks no partner for its own search");
    assert_eq!(crate::corridor::route_reads(&node, FAR, 2), 2, "only the deeper level is left to read");

    let deep = get_json(&client, port, &format!("/corridor/route?to={FAR}&hops=2")).await;
    assert_eq!(
        deep,
        json!({
            "to": FAR, "direct": false,
            "via": [{
                "partner": HUB, "rate_ppb": edet_state::corridor::RATE_ONE_PPB,
                "partner_rate_ppb": 990_000_000u64, "next": NEXT, "next_rate_ppb": 1_050_000_000u64,
                "onward_rate_ppb": 1_200_000_000u64,
            }],
        }),
        "{:?}",
        lines.lock().unwrap()
    );
    assert_eq!(routes_asked(), (1, 1));
    assert_eq!(crate::corridor::route_reads(&node, FAR, 2), 0, "both levels are cached");
    let again = get_json(&client, port, &format!("/corridor/route?to={FAR}&hops=2")).await;
    assert_eq!(again, deep);
    assert_eq!(routes_asked(), (1, 1), "the cache answered the deep search too");
    let one = get_json(&client, port, &format!("/corridor/route?to={FAR}&hops=1")).await;
    assert_eq!(one, shallow, "hops=1 still names no way");

    for bad in ["3", "0", "", "x"] {
        let res = client
            .get(format!("http://127.0.0.1:{port}/corridor/route?to={FAR}&hops={bad}"))
            .send()
            .await
            .expect("get");
        assert_eq!(res.status(), reqwest::StatusCode::BAD_REQUEST, "hops={bad:?}");
    }
    assert!(lines.lock().unwrap().is_empty(), "nothing was said: {:?}", lines.lock().unwrap());
}

/// **A route search is charged what it executes.** The price reads the
/// query the way the handler's extractor does, percent-decoded: a chain id
/// and a depth spelled with escapes (`edet%2Dfar`, `hops=%32`) are the
/// same search as the plain spelling and cost what it costs, a page for
/// each read it would make (four here: both partners, both levels), not
/// the one token a query the price could not read was charged.
///
/// Mutation that bites: price from the raw query text (`strip_prefix`);
/// the escaped spellings fall back to one token and are admitted from a
/// source that cannot afford them.
#[tokio::test]
async fn a_route_search_is_charged_what_it_executes() {
    const HUB: &str = "edet-hub";
    const DULL: &str = "edet-dull";
    const FAR: &str = "edet-far";
    let (hub_key, dull_key) = (SigningKey::from_bytes(&[0x95; 32]), SigningKey::from_bytes(&[0x96; 32]));
    let mut st = chain(OURS);
    open(&mut st, HUB, vec![(hub_key.verifying_key().to_bytes(), 1)]);
    open(&mut st, DULL, vec![(dull_key.verifying_key().to_bytes(), 1)]);
    let hits = Arc::new(Mutex::new(0usize));
    let hub_url = stub_rows(HUB, hub_key, Default::default(), hits.clone(), Default::default(), hits.clone()).await;
    let dull_url = stub_rows(DULL, dull_key, Default::default(), hits.clone(), Default::default(), hits.clone()).await;
    let (node, port) = start_solo(st).await;
    let service = Arc::new(Service::new(
        node.clone(),
        CorridorsConfig {
            poll_secs: 1,
            partners: [(HUB.to_string(), vec![hub_url]), (DULL.to_string(), vec![dull_url])].into(),
        },
        Arc::new(|_: &str| {}),
    ));
    service.serve_routes();
    assert_eq!(crate::corridor::route_reads(&node, FAR, 2), 4, "both partners, both levels");
    let source = source_key(std::net::IpAddr::from([127, 0, 0, 1]), 64);
    let client = reqwest::Client::new();
    let price = (PAGE_COST * 4.0).min(READ_BUCKET_CAPACITY);
    node.lock().freeze_limiters();
    // A destination each, so no answer one search cached prices the next.
    let queries = ["to=edet%2Dfar-a&hops=2", "to=edet-far-b&hops=%32", "to=%65det-far-c&hops=2"];
    for query in queries {
        let res = client
            .get(format!("http://127.0.0.1:{port}/corridor/route?{query}"))
            .send()
            .await
            .expect("get");
        assert_eq!(res.status(), reqwest::StatusCode::OK, "{query}");
    }
    // A bucket admits while it holds a token and goes negative by the
    // price: what is left is the capacity less every price charged.
    let left = READ_BUCKET_CAPACITY - price * queries.len() as f64;
    assert!(left >= 1.0);
    assert!(
        node.lock().reads.allow_read_cost(&source, left),
        "each search took its price, and the bucket holds the rest"
    );
    assert!(!node.lock().reads.allow_read_cost(&source, 0.5), "and nothing is left of it");
}

/// **A partner validator's page read spends a bucket of its own, not the
/// source's.** The source address is exhausted by anonymous traffic; the
/// recorded validator's credential still reads its page from the same
/// address, while a stranger's key, a recorded key with a signature that
/// does not verify and an anonymous read from there are all refused by the
/// source's bucket.
///
/// Mutation that bites: charge the corridor page to the source's bucket
/// whoever asks; the partner's page read is a 429.
#[tokio::test]
async fn a_partner_validators_page_read_has_a_bucket_of_its_own() {
    let partner = partner_with_traffic();
    let (node, port) = start_solo(partner).await;
    let client = reqwest::Client::new();
    let validator = validator_signers(3).remove(2);
    let page = sends_page_path(OURS, 0, 5);
    node.lock().freeze_limiters();
    let source = source_key(std::net::IpAddr::from([127, 0, 0, 1]), 64);
    assert!(node.lock().reads.allow_read_cost(&source, READ_BUCKET_CAPACITY));
    assert_eq!(get_bytes(&client, port, &page).await.0, reqwest::StatusCode::TOO_MANY_REQUESTS, "anonymous");
    let stranger = SigningKey::from_bytes(&[0x56; 32]);
    let res = read_signed(&client, port, PARTNER, &page, &stranger, None, None).await;
    assert_eq!(res.status(), reqwest::StatusCode::TOO_MANY_REQUESTS, "a stranger's key");
    let res = read_signed(&client, port, "edet-elsewhere", &page, &validator, None, None).await;
    assert_eq!(res.status(), reqwest::StatusCode::TOO_MANY_REQUESTS, "a recorded key, a signature that fails");
    let res = read_signed(&client, port, PARTNER, &page, &validator, None, None).await;
    assert_eq!(res.status(), reqwest::StatusCode::OK, "the recorded validator reads its page");
}

/// **A hub's duty reads at a partner are its validators', not its
/// address's** (COR-1). The hub's address at the partner is spent, as
/// the route searches it makes for anonymous searchers spend it. Partner
/// side: the set, the unit and the hub's row (`/network/validators`,
/// `/corridor/unit`, `/corridors/<ours>`) are refused anonymous and to a
/// stranger's key, answered in the clear to a validator the partner
/// records for the hub, from that key's own bucket, and a credential used
/// twice is the source's the second time. Hub side: with every partner
/// node's bucket for its address spent, the hub's service still reads the
/// partner's set as a validator and queues the confirmation that is due.
///
/// Mutations that bite: leave the duty paths out of the partner's
/// attribution (`http::read_rate_limit`), or send the service's set read
/// unsigned (the reads are 429s and nothing is queued); drop the spend from
/// `auth::corridor_partner` (the replayed credential is answered).
#[tokio::test]
async fn a_hubs_duty_reads_at_a_partner_are_its_validators_not_its_address() {
    let client = reqwest::Client::new();
    let source = source_key(std::net::IpAddr::from([127, 0, 0, 1]), 64);
    let spend = |node: &Arc<Node>| {
        node.lock().freeze_limiters();
        assert!(node.lock().reads.allow_read_cost(&source, READ_BUCKET_CAPACITY));
    };
    let (partner, port) = start_solo(partner_with_traffic()).await;
    spend(&partner);
    let validator = validator_signers(3).remove(2);
    let stranger = SigningKey::from_bytes(&[0x56; 32]);
    let row = format!("/corridors/{OURS}");
    for path in ["/network/validators", "/corridor/unit", row.as_str()] {
        assert_eq!(get_bytes(&client, port, path).await.0, reqwest::StatusCode::TOO_MANY_REQUESTS, "{path}");
        let res = read_signed(&client, port, PARTNER, path, &stranger, None, None).await;
        assert_eq!(res.status(), reqwest::StatusCode::TOO_MANY_REQUESTS, "{path}: a stranger's key");
        let res = read_signed(&client, port, PARTNER, path, &validator, None, Some([1; 16])).await;
        assert_eq!(res.status(), reqwest::StatusCode::OK, "{path}: the recorded validator");
        assert!(res.headers().get(SEALED_HEADER).is_none(), "{path}: in the clear");
    }
    // One credential twice: spent the first time, the source's after.
    let (ts, nonce) = (now_secs(), viewer_nonce());
    let sig = validator.sign(&viewer_auth_message(PARTNER, "GET", "/corridor/unit", &body_digest(b""), ts, &nonce));
    let twice = || {
        client
            .get(format!("http://127.0.0.1:{port}/corridor/unit"))
            .header("x-edet-viewer-key", hex32(&validator.verifying_key().to_bytes()))
            .header("x-edet-viewer-sig", hex(&sig.to_bytes()))
            .header("x-edet-viewer-ts", ts.to_string())
            .header("x-edet-viewer-nonce", nonce.clone())
            .send()
    };
    assert_eq!(twice().await.expect("get").status(), reqwest::StatusCode::OK);
    assert_eq!(twice().await.expect("get").status(), reqwest::StatusCode::TOO_MANY_REQUESTS, "replayed");

    // The hub: our ledger records the partner's three validators, and
    // their confirmation is due; each partner node has our address spent.
    let keys = validator_signers(3);
    let mut theirs = chain(PARTNER);
    open(&mut theirs, OURS, set_of(&chain(OURS)));
    let (nodes, urls) = partner_nodes(&theirs, &keys, keys.len()).await;
    nodes.iter().for_each(spend);
    let mut ledger = chain(OURS);
    open(&mut ledger, PARTNER, set_of(&theirs));
    let due = edet_kernel::constants::CORRIDOR_TRUST_EPOCHS / 2 + 1;
    ledger.begin_block(edet_kernel::constants::epoch_start(due) + 1);
    let node = build(solo_cfg(0), ledger).expect("a node");
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let service = service_over(&node, urls, &lines);
    reads_as_a_validator(&node);
    service.poll().await;
    assert_eq!(
        queued(&node, |tx| matches!(tx, Tx::CorridorSetUpdate { .. })).len(),
        1,
        "the confirmation is queued: {:?}",
        lines.lock().unwrap()
    );
}

/// **Naming a partner's key spends nothing of the partner's**: a stranger
/// at the partner's address, whose own budget is spent, sends page reads
/// that name its recorded key under a signature that fails, half the
/// allowance of failed checks, and the partner's own read is
/// still answered from the bucket of its key.
///
/// Mutation that bites: charge the source a token per claim before the
/// signature is verified; the source is spent, so the partner's genuine
/// claim is charged to it like the forged ones and is a 429.
#[tokio::test]
async fn a_forged_claim_of_a_partners_key_costs_the_partner_nothing() {
    let partner = partner_with_traffic();
    let (node, port) = start_solo(partner).await;
    let client = reqwest::Client::new();
    let validator = validator_signers(3).remove(2);
    let page = sends_page_path(OURS, 0, 5);
    node.lock().freeze_limiters();
    let source = source_key(std::net::IpAddr::from([127, 0, 0, 1]), 64);
    assert!(node.lock().reads.allow_read_cost(&source, READ_BUCKET_CAPACITY));
    for _ in 0..CLAIM_ALLOWANCE_CAPACITY as u64 / 2 {
        let res = read_signed(&client, port, "edet-elsewhere", &page, &validator, None, None).await;
        assert_ne!(res.status(), reqwest::StatusCode::OK, "a signature that fails reads nothing");
    }
    let res = read_signed(&client, port, PARTNER, &page, &validator, None, None).await;
    assert_eq!(res.status(), reqwest::StatusCode::OK, "the recorded validator reads its page");
}

/// **The bound on a flood of forged claims is named, and it lifts.**
/// Forged claims from the partner's address that outrun the source's
/// tokens and then the allowance of failed checks are charged to the
/// source unchecked, the partner's genuine claim among them, so the flood
/// holds the partner off while it lasts; an hour later the allowance and
/// the source's budget have refilled and the partner reads.
///
/// Mutation that bites: never refill the allowance, or check the genuine
/// claim of a shut source; the first or the second read is wrong.
#[tokio::test]
async fn a_flood_of_forged_claims_holds_the_partner_off_only_while_it_lasts() {
    let partner = partner_with_traffic();
    let (node, port) = start_solo(partner).await;
    let client = reqwest::Client::new();
    let validator = validator_signers(3).remove(2);
    let page = sends_page_path(OURS, 0, 5);
    node.lock().freeze_limiters();
    let source = source_key(std::net::IpAddr::from([127, 0, 0, 1]), 64);
    assert!(node.lock().reads.allow_read_cost(&source, READ_BUCKET_CAPACITY));
    for _ in 0..3 * CLAIM_ALLOWANCE_CAPACITY as u64 {
        read_signed(&client, port, "edet-elsewhere", &page, &validator, None, None).await;
    }
    let res = read_signed(&client, port, PARTNER, &page, &validator, None, None).await;
    assert_eq!(res.status(), reqwest::StatusCode::TOO_MANY_REQUESTS, "the flood holds the partner off");
    node.lock().limiters_an_hour_on();
    let res = read_signed(&client, port, PARTNER, &page, &validator, None, None).await;
    assert_eq!(res.status(), reqwest::StatusCode::OK, "an hour on, the partner reads");
}

/// **A source with nothing left to spend forces a few signature checks and
/// no more.** A read that names a recorded partner key is verified before
/// it is priced, and the claim is free to make, so forged claims from a
/// source whose read budget is spent are checked a handful of times
/// (`CLAIM_ALLOWANCE_CAPACITY`) and then refused as rate limited
/// unchecked; none of it touches the partner's own bucket. The partner's
/// genuine read from that address is still answered while the allowance
/// holds, and a claim that verifies spends none of it.
///
/// Mutation that bites: verify every claim whatever the source holds (the
/// gate always open); every forged claim is checked.
#[tokio::test]
async fn forged_claims_from_a_spent_source_are_refused_unchecked_past_a_few() {
    let partner = partner_with_traffic();
    let (node, port) = start_solo(partner).await;
    let client = reqwest::Client::new();
    let validator = validator_signers(3).remove(2);
    let key = validator.verifying_key().to_bytes();
    let page = sends_page_path(OURS, 0, 5);
    node.lock().freeze_limiters();
    let source = source_key(std::net::IpAddr::from([127, 0, 0, 1]), 64);
    assert!(node.lock().reads.allow_read_cost(&source, READ_BUCKET_CAPACITY));
    let allowance = CLAIM_ALLOWANCE_CAPACITY as u64;
    let forged = 5 * allowance;
    for _ in 0..forged {
        let res = read_signed(&client, port, "edet-elsewhere", &page, &validator, None, None).await;
        assert_eq!(res.status(), reqwest::StatusCode::TOO_MANY_REQUESTS, "a forged claim from a spent source");
    }
    assert_eq!(
        node.lock().reads.claims_verified(),
        allowance,
        "{forged} forged claims were checked only as many times as the allowance holds"
    );
    let capacity = READ_BUCKET_CAPACITY;
    assert!(
        node.lock().reads.allow_partner_cost(&key, capacity - 1.0),
        "the partner's bucket admits all but one token"
    );
    assert!(node.lock().reads.allow_partner_cost(&key, 1.0), "and its last token is there: the claims spent none");
    assert!(!node.lock().reads.allow_partner_cost(&key, 1.0));
}

/// **The partner's genuine read from a spent source spends none of the
/// allowance**: the claims that verify are free of it, so the partner reads
/// its page more times than the allowance holds, and the source's bucket
/// stays as spent as it was.
///
/// Mutation that bites: charge the allowance for a claim that verifies;
/// the partner's reads run out with it.
#[tokio::test]
async fn the_partners_genuine_reads_spend_none_of_the_claim_allowance() {
    let partner = partner_with_traffic();
    let (node, port) = start_solo(partner).await;
    let client = reqwest::Client::new();
    let validator = validator_signers(3).remove(2);
    let page = sends_page_path(OURS, 0, 5);
    node.lock().freeze_limiters();
    let source = source_key(std::net::IpAddr::from([127, 0, 0, 1]), 64);
    assert!(node.lock().reads.allow_read_cost(&source, READ_BUCKET_CAPACITY));
    let reads = 3 * CLAIM_ALLOWANCE_CAPACITY as u64;
    for n in 0..reads {
        let res = read_signed(&client, port, PARTNER, &page, &validator, None, None).await;
        assert_eq!(res.status(), reqwest::StatusCode::OK, "the partner's read {n} from a spent source");
    }
    assert!(!node.lock().reads.allow_read_cost(&source, 1.0), "and the source's bucket is as spent as it was");
}

/// **A forward draws on a bucket of its own kind and partner**: a flood of
/// one partner's forwards, more than the bucket holds, is bound by it,
/// and neither that corridor's refusal nor another partner's forward is
/// starved by it.
///
/// Mutation that bites: drop the forward arm of `tx_rate_key`; the
/// forwards spend the bucket every permissionless crank shares and the
/// other partner's forward is answered `ET-ING-002`.
#[tokio::test]
async fn the_forward_crank_has_a_bucket_of_its_own() {
    const OTHER: &str = "edet-other";
    let honest = SigningKey::from_bytes(&[0x61; 32]);
    let other = SigningKey::from_bytes(&[0x62; 32]);
    let mut ledger = ours_at(10, &honest);
    open(&mut ledger, OTHER, vec![(other.verifying_key().to_bytes(), 1)]);
    let node = build(solo_cfg(0), ledger).expect("a node");
    node.lock().freeze_limiters();
    let beneficiary = SigningKey::from_bytes(&[0x63; 32]).verifying_key().to_bytes();
    let page = |chain: &str, n: u64| {
        let mut row = sent_body(&beneficiary, 10);
        row["n"] = json!(n);
        row["route"] = json!(["edet-elsewhere"]);
        let mut page = page_of(n, vec![row]);
        page["chain_id"] = json!(chain);
        page
    };
    let forward = |chain: &str, who: &SigningKey, n: u64| SignedTx {
        tx: Tx::CorridorForward {
            partner: chain.into(),
            n,
            evidence: attested(chain, std::slice::from_ref(who), 12, &sends_page_path(OURS, n, 1), &page(chain, n)),
        },
        nonce: next_nonce(),
        not_after_epoch: 13,
        signers: vec![],
        signatures: vec![],
    };
    let flood = TX_BUCKET_CAPACITY as u64 + 4;
    let mut admitted = 0;
    for n in 0..flood {
        if submit(&node, forward(PARTNER, &honest, n)).await.is_ok() {
            admitted += 1;
        }
    }
    assert_eq!(admitted, TX_BUCKET_CAPACITY as u64, "the bucket binds the flood");
    assert_eq!(submit(&node, forward(PARTNER, &honest, flood)).await, Err(ET_ING_RATE));
    assert_eq!(submit(&node, forward(OTHER, &other, 0)).await, Ok(()), "another partner's forward");
    let refusal = SignedTx {
        tx: Tx::CorridorRefuse {
            partner: PARTNER.into(),
            evidence: attested(
                PARTNER,
                std::slice::from_ref(&honest),
                12,
                &sends_page_path(OURS, W - 1, 1),
                &page_of(
                    W - 1,
                    vec![{
                        let mut row = sent_body(&beneficiary, 0);
                        row["n"] = json!(W - 1);
                        row
                    }],
                ),
            ),
        },
        nonce: next_nonce(),
        not_after_epoch: 13,
        signers: vec![],
        signatures: vec![],
    };
    assert_eq!(submit(&node, refusal).await, Ok(()), "that corridor's refusal draws on its own");
}
