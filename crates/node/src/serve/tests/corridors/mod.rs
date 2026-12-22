//! Tests of the corridor service and the corridor views, over real HTTP against real nodes:
//! the views a node serves, the service that reads a partner, and its routes.

use std::sync::{Arc, Mutex};

use axum::extract::OriginalUri;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};

use edet_state::attest::attest_digest;
use edet_state::tx::Tx;
use edet_state::types::{
    Contract, ContractId, ContractStatus, Evidence, Forward, Handled, Key, MemberId, Owed, ProposalKind, SendRecord,
    SendStatus,
};
use edet_state::{apply, State};

use crate::block::{dev_secret, hex32, pubkey_of, SignedTx};
use crate::corridor::{CorridorsConfig, Service};
use crate::serve::auth::{body_digest, viewer_auth_message};
use crate::serve::views::network_validators_on;
use crate::serve::{dev_genesis, Node};

use super::{next_nonce, now_secs, start_solo, viewer_nonce};

mod cranks;
mod partner;
mod reading;
mod routes;
mod settle;
mod views;

const PARTNER: &str = "edet-partner";
const OURS: &str = "edet-dev";

fn tx_id() -> [u8; 32] {
    let mut id = [0u8; 32];
    id[..16].copy_from_slice(&next_nonce());
    id
}

/// A ledger of three founders (each a seed member, the dev validator set)
/// under `chain_id`.
fn chain(chain_id: &str) -> State {
    let mut st = dev_genesis(3);
    st.chain_id = chain_id.to_string();
    st
}

/// The three founders propose and assent `kind` until it enacts.
fn enact(st: &mut State, kind: ProposalKind) {
    let pid = st.next_proposal;
    let key = |m: u8| pubkey_of(&dev_secret(m));
    apply(st, Tx::Propose { author: 0, kind }, tx_id(), 30, &[key(0)], 0).expect("a founder proposes");
    for member in 0..3u8 {
        if st.proposals[&pid].enacted {
            break;
        }
        apply(st, Tx::Assent { member: member.into(), proposal: pid }, tx_id(), 30, &[key(member)], 0)
            .expect("a founder assents");
    }
    assert!(st.proposals[&pid].enacted, "three founders of three carry a two-thirds act");
}

fn open(st: &mut State, partner: &str, set: Vec<(Key, u64)>) {
    open_with(st, partner, set, false);
}

/// `open`, with the forwarding dial as the vote sets it.
fn open_with(st: &mut State, partner: &str, set: Vec<(Key, u64)>, forwarding: bool) {
    enact(
        st,
        ProposalKind::OpenCorridor {
            partner_chain_id: partner.into(),
            partner_set: set,
            partner_height: 1,
            partner_unit: 100_000,
            forwarding,
        },
    );
}

/// A chain's set as it serves it.
fn set_of(st: &State) -> Vec<(Key, u64)> {
    let body = network_validators_on(st);
    let mut out: Vec<(Key, u64)> = body["validators"]
        .as_array()
        .expect("validators")
        .iter()
        .map(|v| {
            (
                crate::block::unhex32(v["consensus_key"].as_str().expect("key")).expect("hex"),
                v["power"].as_u64().expect("power"),
            )
        })
        .collect();
    out.sort();
    out
}

fn validator_signers(n: u8) -> Vec<SigningKey> {
    (0..n)
        .map(|i| SigningKey::from_bytes(&crate::block::dev_consensus_secret(i)))
        .collect()
}

/// `body` as `chain` served it at `height` for `path`, attested by `signers`.
fn attested(chain: &str, signers: &[SigningKey], height: u64, path: &str, body: &Value) -> Evidence {
    let body = serde_json::to_vec(body).expect("json");
    let nonce = [7u8; 16];
    let digest = attest_digest(chain, height, "GET", path, &nonce, &body);
    let mut attestations: Vec<(Key, u64, [u8; 64])> = signers
        .iter()
        .map(|s| (s.verifying_key().to_bytes(), height, s.sign(&digest).to_bytes()))
        .collect();
    attestations.sort();
    Evidence { path: path.into(), body, nonce, attestations }
}

/// **A send of member 2's numbered `n` across the corridor to
/// `partner`, recorded as the ledger records one**: a contract row of the
/// sender's carrying the record (`Contract.send`), and while it is `Sent`
/// the corridor's index of what is in flight and the sender's own set;
/// `next_send` past it. The row's id.
fn a_send(st: &mut State, partner: &str, n: u64, beneficiary: Key, day: u64, status: SendStatus) -> ContractId {
    book(st, partner, n, 2, beneficiary, day, status, Vec::new())
}

/// `a_send` by `sender`, routed on through the partner along `route`.
#[allow(clippy::too_many_arguments)]
fn book(
    st: &mut State,
    partner: &str,
    n: u64,
    sender: MemberId,
    beneficiary: Key,
    day: u64,
    status: SendStatus,
    route: Vec<String>,
) -> ContractId {
    let row = st.corridors[partner].row;
    let id = st.next_contract;
    st.next_contract += 1;
    st.contracts.insert(
        id,
        Contract {
            id,
            debtor: sender,
            creditor: row,
            outstanding: 0,
            original: 10_000,
            maturity_epoch: 30,
            status: ContractStatus::Settled,
            created_epoch: 0,
            accepted_epoch: 0,
            covered: true,
            uncovered: 0,
            held: Default::default(),
            pooled: 0,
            sources: Vec::new(),
            arb: None,
            arb_attestations: Default::default(),
            arb_awarded: false,
            arb_award: 0,
            guarantor: None,
            owed: Owed::Creditor,
            lent: 0,
            send: Some(SendRecord {
                row,
                n,
                beneficiary,
                amount_minor: 10_000,
                day,
                status,
                route,
                forwarded_from: None,
            }),
        },
    );
    let c = st.corridors.get_mut(&partner.to_string()).expect("the corridor");
    if status == SendStatus::Sent {
        c.in_flight.insert(n, id);
        c.waiting.entry(sender).or_default().insert(n);
    }
    c.next_send = c.next_send.max(n + 1);
    id
}

/// The record of our send `n` to `partner`, by a scan of the book.
fn record(st: &State, partner: &str, n: u64) -> SendRecord {
    let row = st.corridors[partner].row;
    st.contracts
        .values()
        .find_map(|c| c.send.clone().filter(|s| s.row == row && s.n == n))
        .expect("the send's record")
}

/// A partner ledger with a corridor to `OURS` holding five sends, one of
/// them in flight and the others settled or lost, a run of numbers
/// mirrored below the watermark and the numbers there in no run, a number
/// refused, one mirrored and one forwarded ahead of it, so every status
/// is served.
fn partner_with_traffic() -> State {
    let mut p = chain(PARTNER);
    let ours = set_of(&chain(OURS));
    open(&mut p, OURS, ours);
    let beneficiary = pubkey_of(&dev_secret(0));
    a_send(&mut p, OURS, 0, beneficiary, 0, SendStatus::Sent);
    a_send(&mut p, OURS, 1, beneficiary, 0, SendStatus::Mirrored);
    a_send(&mut p, OURS, 2, beneficiary, 0, SendStatus::Refunded);
    a_send(&mut p, OURS, 3, beneficiary, 0, SendStatus::Refused);
    a_send(&mut p, OURS, 4, beneficiary, 0, SendStatus::Lost);
    let row = p.corridors[OURS].row;
    let c = p.corridors.get_mut(&OURS.to_string()).expect("the corridor");
    c.mirrored = vec![(5, 5, 0)];
    c.handled.insert(10, Handled { epoch: 0 });
    c.next_mirror = 8;
    c.refused.insert(9);
    c.forwards.insert(11, Forward { row, m: 0 });
    p
}

/// A page of `rows` of the partner's line toward `OURS` from `from`, as
/// the partner's view serves one (`corridor::SendsPage`).
fn page_of(from: u64, rows: Vec<Value>) -> Value {
    let next_send = rows.iter().filter_map(|r| r["n"].as_u64()).max().map_or(from, |n| n + 1);
    json!({
        "partner": OURS, "chain_id": PARTNER, "protocol": edet_state::codec::PROTOCOL_VERSION, "from": from,
        "next_send": next_send, "sends": rows,
    })
}

/// A page of the partner's record of `OURS`'s line from `from`, with the
/// rows given, as the partner's view serves one (`corridor::MirrorsPage`).
fn mirrors_body(from: u64, rows: &[(u64, &str)]) -> Value {
    json!({
        "partner": OURS, "chain_id": PARTNER, "protocol": edet_state::codec::PROTOCOL_VERSION, "from": from,
        "next_mirror": from,
        "rows": rows.iter().map(|(n, status)| json!({ "n": n, "status": status })).collect::<Vec<_>>(),
    })
}

async fn get_bytes(client: &reqwest::Client, port: u16, path: &str) -> (reqwest::StatusCode, Vec<u8>) {
    let res = client.get(format!("http://127.0.0.1:{port}{path}")).send().await.expect("get");
    let status = res.status();
    (status, res.bytes().await.expect("body").to_vec())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A read of `path` on a node of `chain`, signed with `sk` by its key, or
/// as member `member` where one is named; `attest` asks for an attestation
/// to that nonce.
async fn read_signed(
    client: &reqwest::Client,
    port: u16,
    chain: &str,
    path: &str,
    sk: &SigningKey,
    member: Option<u64>,
    attest: Option<[u8; 16]>,
) -> reqwest::Response {
    let ts = now_secs();
    let cred_nonce = viewer_nonce();
    let sig = sk.sign(&viewer_auth_message(chain, "GET", path, &body_digest(b""), ts, &cred_nonce));
    let mut req = client.get(format!("http://127.0.0.1:{port}{path}"));
    req = match member {
        Some(id) => req.header("x-edet-viewer", id.to_string()),
        None => req.header("x-edet-viewer-key", hex32(&sk.verifying_key().to_bytes())),
    };
    req = req
        .header("x-edet-viewer-sig", hex(&sig.to_bytes()))
        .header("x-edet-viewer-ts", ts.to_string())
        .header("x-edet-viewer-nonce", cred_nonce);
    if let Some(nonce) = attest {
        req = req.header(crate::attest::NONCE_HEADER, hex(&nonce));
    }
    req.send().await.expect("get")
}

/// A partner node that answers a page of its line with the rows of
/// `body` (one row, or a list of them) inside the page asked, attested by
/// the key it holds now, to the nonce the request carried; a 404 while
/// `body` is none.
struct Stub {
    signer: Mutex<SigningKey>,
    body: Mutex<Option<Value>>,
}

async fn stub_partner(stub: Arc<Stub>) -> String {
    let app = axum::Router::new().route(
        "/corridor/:ours/sends",
        get(move |OriginalUri(uri): OriginalUri, headers: HeaderMap| {
            let stub = stub.clone();
            async move {
                let Some(body) = stub.body.lock().unwrap().clone() else {
                    return StatusCode::NOT_FOUND.into_response();
                };
                let query: std::collections::HashMap<String, u64> = uri
                    .query()
                    .unwrap_or("")
                    .split('&')
                    .filter_map(|kv| kv.split_once('='))
                    .map(|(k, v)| (k.to_string(), v.parse().expect("a page query")))
                    .collect();
                let (from, limit) = (query["from"], query["limit"]);
                let rows: Vec<Value> = match body {
                    Value::Array(rows) => rows,
                    row => vec![row],
                };
                let in_page: Vec<Value> = rows
                    .into_iter()
                    .filter(|r| r["n"].as_u64().is_some_and(|n| n >= from && n - from < limit))
                    .collect();
                let mut page = page_of(from, in_page);
                if page["next_send"].as_u64() < Some(from) {
                    page["next_send"] = json!(from);
                }
                let bytes = serde_json::to_vec(&page).expect("json");
                let mut res = bytes.clone().into_response();
                let nonce = headers
                    .get(crate::attest::NONCE_HEADER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(crate::attest::parse_nonce);
                if let Some(nonce) = nonce {
                    let path = uri.path_and_query().expect("a path").as_str();
                    let height = 12u64;
                    let digest = attest_digest(PARTNER, height, "GET", path, &nonce, &bytes);
                    let signer = stub.signer.lock().unwrap();
                    let value = format!(
                        "{height}.{}.{}",
                        hex32(&signer.verifying_key().to_bytes()),
                        signer
                            .sign(&digest)
                            .to_bytes()
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect::<String>()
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

fn sent_body(beneficiary: &Key, day: u64) -> Value {
    json!({
        "partner": OURS, "chain_id": PARTNER, "n": 0, "sender": 2,
        "beneficiary": hex32(beneficiary), "amount_minor": 10_000u64, "day": day, "status": "sent",
    })
}

/// Our ledger on day `epoch`, a corridor to `PARTNER` whose one validator
/// is `honest`, opened on day 0 (the day its window's numbers entered
/// it), and a stake on the row so a stranger's mirror can seat.
fn ours_at(epoch: u64, honest: &SigningKey) -> State {
    let mut st = chain(OURS);
    open(&mut st, PARTNER, vec![(honest.verifying_key().to_bytes(), 1)]);
    st.epoch = epoch;
    let row = st.corridors[PARTNER].row;
    st.place_stake(0, row, 5_000.0);
    st
}

/// A validator of `OURS` whose key a partner records signs the service's
/// reads, as `engine_node` wires the ring.
fn reads_as_a_validator(node: &Arc<Node>) {
    let key = validator_signers(1).remove(0);
    let _ = node
        .read_signer
        .set(Box::new(move |message| Some((key.verifying_key().to_bytes(), key.sign(message).to_bytes()))));
}

fn service(node: &Arc<Node>, url: &str, lines: &Arc<Mutex<Vec<String>>>) -> Arc<Service> {
    reads_as_a_validator(node);
    let sink = lines.clone();
    Arc::new(Service::new(
        node.clone(),
        CorridorsConfig { poll_secs: 1, partners: [(PARTNER.to_string(), vec![url.to_string()])].into() },
        Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_string())),
    ))
}

/// Sends of ours in flight to the partner, numbered as given.
fn with_sends_in_flight(numbers: impl IntoIterator<Item = u64>, honest: &SigningKey) -> State {
    let mut ledger = ours_at(10, honest);
    for n in numbers {
        a_send(&mut ledger, PARTNER, n, [9u8; 32], 0, SendStatus::Sent);
    }
    ledger
}

/// A partner node: `partner` served on a port of its own, attesting as
/// `attestor` at height `height`.
async fn partner_node(mut partner: State, height: u64, attestor: &SigningKey) -> (Arc<Node>, String) {
    partner.chain_id = PARTNER.to_string();
    let (node, port) = start_solo(partner).await;
    {
        // Written behind what the commit publishes, so said (`moved`): a read
        // is attested at the published height.
        let mut core = node.lock();
        core.replica.height = height;
        core.moved();
    }
    let key = attestor.clone();
    let _ = node
        .attestor
        .set(Box::new(move |_height, digest| Some((key.verifying_key().to_bytes(), key.sign(digest).to_bytes()))));
    (node, format!("http://127.0.0.1:{port}"))
}

/// The partner's nodes, one a validator: `partner` served by each, the
/// validator at index `stale` at height 0 (at or below what the ledger
/// records) and every other at 12. Their URLs, and the nodes kept running.
async fn partner_nodes(partner: &State, keys: &[SigningKey], stale: usize) -> (Vec<Arc<Node>>, Vec<String>) {
    let (mut nodes, mut urls) = (Vec::new(), Vec::new());
    for (i, key) in keys.iter().enumerate() {
        let (node, url) = partner_node(partner.clone(), if i == stale { 0 } else { 12 }, key).await;
        nodes.push(node);
        urls.push(url);
    }
    (nodes, urls)
}

fn service_over(node: &Arc<Node>, urls: Vec<String>, lines: &Arc<Mutex<Vec<String>>>) -> Arc<Service> {
    let sink = lines.clone();
    Arc::new(Service::new(
        node.clone(),
        CorridorsConfig { poll_secs: 1, partners: [(PARTNER.to_string(), urls)].into() },
        Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_string())),
    ))
}

fn queued(node: &Arc<Node>, which: fn(&Tx) -> bool) -> Vec<SignedTx> {
    let core = node.lock();
    core.mempool
        .iter()
        .map(|(tx, _)| tx.clone())
        .filter(|tx| which(&tx.tx))
        .collect()
}

/// Commit what the node's mempool holds as the next block, at `secs`.
fn commit_queued(node: &Arc<Node>, secs: u64) {
    let mut core = node.lock();
    let txs: Vec<SignedTx> = core.mempool.iter().map(|(tx, _)| tx.clone()).collect();
    let block =
        crate::block::Block { height: core.head() + 1, time_secs: secs, app_hash: core.replica.app_hash(), txs };
    core.commit_decided(&block, b"certificate").expect("commit the block");
}
