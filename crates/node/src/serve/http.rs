//! The HTTP API a node serves to clients: read/query/submit endpoints (the
//! same surface the Tauri app reaches in-process via `views`), plus the
//! `/p2p/*` endpoints that carry transactions and pending-pool signatures
//! between validators, each post signed by its sender's consensus key
//! (`super::p2p`).
//!
//! There is no propose/vote surface here. Consensus is the embedded Malachite
//! engine's, over its own authenticated libp2p mesh; this crate does not also
//! serve a dev consensus's `/p2p/propose` and `/p2p/vote` over plain HTTP.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use tower_http::cors::CorsLayer;

use super::auth::CorridorReader;
use super::driver::{Node, Wire};
use super::pending::{PendingDeclineReq, PendingSignReq};
use super::{views, Config, Viewer, ViewerParty};

/// The API a node serves: reads, submit and the pending pool, plus the
/// tx/pending gossip ingress (`/p2p/tx`, `/p2p/pending-*`) that
/// carries a submission to every validator's mempool — Malachite gossips
/// consensus messages, not transactions, so without this hop a transaction
/// could only ever be proposed by the one node it was submitted to.
///
/// A gossip post is admitted only under the signature of a validator of the
/// set this ledger names (`p2p::admit`, in `read_rate_limit`, which prices the
/// check), and the routes run only behind that admission (`p2p_guard`); the
/// transactions inside are verified at the ingress like any other
/// (`driver::submit`).
pub fn client_router(node: Arc<Node>) -> Router {
    client_router_with(node, &super::ListenerLimits::default())
}

/// `client_router` under the listener's request and body timeouts
/// (`ListenerLimits`). They sit inside the CORS layer, so a browser reads the
/// 408 they answer, and outside the halt guard and everything below it, so
/// every handler and every extractor is bounded and the order of the layers
/// that attest, seal and price is the one `client_router` always had.
pub(crate) fn client_router_with(node: Arc<Node>, limits: &super::ListenerLimits) -> Router {
    let [tx_path, sign_path, decline_path] = GOSSIP_PATHS;
    let gossip = Router::new()
        .route(tx_path, post(p2p_tx))
        .route(sign_path, post(p2p_pending))
        .route(decline_path, post(p2p_pending))
        // On the gossip routes alone: a layer would wrap the fallback too, and
        // answer a path nobody serves as a refused post.
        .route_layer(middleware::from_fn(p2p_guard));

    client_routes()
        .merge(gossip)
        // Innermost, so it seals exactly the body the handler built, to the
        // key the handler's extractor verified.
        .layer(middleware::from_fn_with_state(node.clone(), seal_answer))
        // Around the sealing, so what it signs is the body as served — the
        // envelope, for a signed read — and a refusal from any layer outside
        // it is never signed.
        .layer(middleware::from_fn_with_state(node.clone(), attest_answer))
        // Inside the rate limiter, so a body is read for its credential only
        // once the request has paid for it.
        .layer(middleware::from_fn(bind_body))
        .layer(middleware::from_fn_with_state(node.clone(), read_rate_limit))
        // Outside the rate limiter, because a halted node owes the same
        // answer to every caller however often they ask, and inside CORS,
        // because a browser must be able to READ that answer.
        .layer(middleware::from_fn_with_state(node.clone(), halt_guard))
        // A request that is not answered in `limits.request` answers 408, and a
        // body that stops arriving for `limits.body` ends the read that waits
        // on it (`body_refusal`).
        .layer(tower_http::timeout::RequestBodyTimeoutLayer::new(limits.body))
        .layer(tower_http::timeout::TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, limits.request))
        .layer(cors_layer(&node.cfg))
        // Outermost, so an oversized body is refused before any handler,
        // extractor or signature verification runs.
        .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(node)
}

/// **Sign a read's answer when the caller asks** (`crate::attest`): a GET
/// carrying a nonce comes back with `x-edet-attest`, the consensus key the
/// ledger names for this validator over the exact bytes of the body. A wallet
/// believes a figure when validators holding more than a third of the voting
/// power signed the same one (`ui/wallet/src/lib/attest.ts`).
///
/// The height is read BEFORE the handler runs, so it is a lower bound on the
/// state the body was read from and never a claim about a later one; and the
/// signature is made with no lock held, the key read off what the last commit
/// published (`KeyRing::publish`). Only a 200 is signed: an error is no
/// figure anybody should act on.
async fn attest_answer(State(node): State<Arc<Node>>, req: axum::extract::Request, next: Next) -> Response {
    let nonce = if req.method() == Method::GET {
        req.headers()
            .get(crate::attest::NONCE_HEADER)
            .and_then(|v| v.to_str().ok())
            .and_then(crate::attest::parse_nonce)
    } else {
        None
    };
    let (Some(nonce), Some(attestor)) = (nonce, node.attestor.get()) else {
        return next.run(req).await;
    };
    let path = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| req.uri().path().to_string());
    // A harness's lagging validator names a height `attest_lag_blocks` below
    // its head (`super::Faults`), as a node catching up would, and signs with
    // the key the ledger names at its head.
    let lag = node.faults.get().map_or(0, |f| f.attest_lag_blocks);
    let head = node.reads.published().height();
    let chain = node.reads.chain_id();
    let height = head.saturating_sub(lag);
    let res = next.run(req).await;
    if res.status() != StatusCode::OK {
        return res;
    }
    let (mut parts, body) = res.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let digest = crate::attest::attest_digest(chain, height, "GET", &path, &nonce, &bytes);
    if let Some((key, sig)) = attestor(head, &digest) {
        let value = format!("{height}.{}.{}", crate::block::hex32(&key), hex_of(&sig));
        if let Ok(v) = HeaderValue::from_str(&value) {
            parts.headers.insert(crate::attest::ATTEST_HEADER, v);
        }
    }
    // **A partner's reads are attested under the keys it may still record**
    // (`crate::attest::PRIOR_HEADER`): a validator that rotated its consensus
    // key signs a corridor view under the key it rotated from too, while it
    // holds it, so a partner whose record names the old key still counts it
    // until its set update lands.
    if crate::attest::partner_reads(&path) {
        if let Some(prior) = node.prior_attestor.get() {
            let value = prior(head, &digest)
                .iter()
                .take(crate::attest::MAX_PRIOR)
                .map(|(key, sig)| format!("{height}.{}.{}", crate::block::hex32(key), hex_of(sig)))
                .collect::<Vec<_>>()
                .join(",");
            if let Ok(v) = HeaderValue::from_str(&value) {
                if !value.is_empty() {
                    parts.headers.insert(crate::attest::PRIOR_HEADER, v);
                }
            }
        }
    }
    Response::from_parts(parts, axum::body::Body::from(bytes))
}

fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// **Seal a signed read's answer to the key that signed it** (`super::sealed`).
///
/// The rule is the request's, never the endpoint's: an extractor that VERIFIES
/// a viewer credential (`auth::Viewer`, `auth::ViewerParty`) names the key in
/// the slot this layer hands it (`auth::SealTo`), and the body that comes back
/// is sealed to that key whatever it is — a member's record, a public listing,
/// a refusal. A read with no credential, or with one that did not verify,
/// leaves the slot empty and is answered in the clear. So no endpoint is judged
/// sensitive or not, and the BODY an observer of the wire sees is ciphertext
/// whether the viewer is a party to what it asked about or not.
///
/// **What sealing does not hide** is the rest of the response and the request:
/// the status (a 404 where the viewer is no party, a 200 where it is), the
/// length (an envelope's follows its body's, which is padded to a power of
/// two and a floor, `sealed::pad_json`, so it says the size class and no
/// more), the path and query, and the key the credential names all travel in
/// the clear, so an observer can tell a refusal from an answer and which key
/// asked for what. And a seal
/// authenticates no sender: anybody holding the viewer's public key can build
/// an envelope to it, so an answer is believed for the validators' attestation,
/// which `attest_answer` makes over a GET only; a POST's answer (`/tx`,
/// `/tx/check`) is sealed and not attested.
///
/// **Inside `attest_answer`**, so what a validator signs is the envelope as
/// served: a wallet verifies the attestation over the bytes that arrived and
/// then opens them, and two nodes' envelopes for one answer differ while the
/// bodies inside agree (`ui/wallet/src/lib/vouch.ts::confirmedRead` compares
/// the opened bodies).
///
/// There is no second transport to decide for: the client embeds no node and
/// reads none over Tauri IPC, so every answer a wallet receives crosses this
/// layer. An embedder reading `views` in-process already holds the node's
/// memory, and sealing to itself would hide nothing.
async fn seal_answer(State(node): State<Arc<Node>>, mut req: axum::extract::Request, next: Next) -> Response {
    let slot = super::auth::SealTo::default();
    req.extensions_mut().insert(slot.clone());
    let res = next.run(req).await;
    let Some(to) = slot.get() else {
        return res;
    };
    let (mut parts, body) = res.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let chain = node.reads.chain_id();
    // A JSON answer is padded to hide its size (`sealed::pad_json`); any other
    // body (a refusal's sentence) is sealed as it is, and is no more than a
    // fixed string.
    let is_json = parts
        .headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    let bytes = if is_json { super::sealed::pad_json(bytes.to_vec()) } else { bytes.to_vec() };
    match super::sealed::seal(chain, &to, &bytes) {
        Ok(envelope) => {
            parts.headers.remove(axum::http::header::CONTENT_LENGTH);
            parts
                .headers
                .insert(axum::http::header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
            parts
                .headers
                .insert(super::sealed::SEALED_HEADER, HeaderValue::from_static(super::sealed::SEALED_VERSION));
            Response::from_parts(parts, axum::body::Body::from(envelope))
        }
        // A key whose exchange is not contributory would open for anybody,
        // so nothing of the answer is sent.
        Err(super::sealed::SealError::BadKey) => {
            (StatusCode::UNAUTHORIZED, "an answer cannot be sealed to this key").into_response()
        }
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, "an answer could not be sealed").into_response(),
    }
}

/// **Read the body a credential is signed over, before any extractor runs**
/// (`auth::viewer_auth_message`, `auth::BodyDigest`).
///
/// A credential binds the bytes the request carries, and the extractor that
/// checks it (`auth::Viewer`) sees the head alone: the handler's own extractor
/// consumes the body after it. So a request carrying any viewer header has its
/// body read here, up to `MAX_BODY_BYTES` and refused past it (413) as the rate
/// limiter refuses one, its SHA-256 put in the extensions and the same bytes
/// handed on. The digest is of the bytes as they arrived, a sealed envelope as
/// the envelope (`SealedJson` opens it later, behind the extractor that checks
/// the credential), since those are the bytes a hop on the path could rewrite. A
/// request with no viewer header carries no credential to check, and its body
/// is not read here.
async fn bind_body(req: axum::extract::Request, next: Next) -> Response {
    if !super::auth::has_any_viewer_header(req.headers()) {
        return next.run(req).await;
    }
    let (mut parts, body) = req.into_parts();
    let bytes = match axum::body::to_bytes(body, MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(e) => return body_refusal(&e),
    };
    parts
        .extensions
        .insert(super::auth::BodyDigest(super::auth::body_digest(&bytes)));
    next.run(axum::extract::Request::from_parts(parts, axum::body::Body::from(bytes)))
        .await
}

/// **Why a request body could not be read:** 408 where the sender stopped
/// sending (`ListenerLimits::body`), 413 where it sent past `MAX_BODY_BYTES`
/// or the read failed otherwise. Every place that reads a body names its
/// refusal here, so a stalled sender is told so wherever it stalls.
fn body_refusal(e: &axum::Error) -> Response {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(c) = cause {
        if c.is::<tower_http::timeout::TimeoutError>() {
            return (StatusCode::REQUEST_TIMEOUT, "the request body stopped arriving").into_response();
        }
        cause = c.source();
    }
    (StatusCode::PAYLOAD_TOO_LARGE, "request body too large or unreadable").into_response()
}

/// A read a client makes, named independently of how it travels.
///
/// A viewer credential is signed over the request's target, its path and
/// query, and its body (`auth::viewer_auth_message`), so the path a read is
/// served at IS part of the credential, and so is the page it asks for. The
/// client embeds no node, so every read is HTTP; a caller
/// that reached these reads without a request (an embedder reading
/// in-process) would sign over the path its read has HERE rather than invent
/// a second naming scheme — two schemes meaning one credential could not be
/// verified by one function, and the two would drift. `Read::path` is that
/// one answer.
///
/// A credential is consequently interchangeable across transports, which is
/// the point rather than an oversight: it proves possession of a key, and
/// that fact does not change with how the request arrived. Every other
/// property of the credential — the 60-second window, single use, the binding
/// to one path, query and body — is inherited unchanged.
pub enum Read {
    Network,
    Members,
    Member(u64),
    Contracts,
    Params,
    Proposals,
    Pending(u64),
    /// The same queue addressed by KEY, for a device whose first trade has not
    /// been assembled yet and which therefore has no member id . The
    /// hex key here IS the caller's own — it is the only name they have — and
    /// the credential must prove possession of it.
    PendingByKey(String),
    /// The needle being resolved (key or address, hex) — NOT the caller's own
    /// key, which travels in the credential itself.
    Whois(String),
    TxOutcome(String),
    /// The dry-run endpoint. A read in the sense that matters here: it
    /// discloses a transaction outcome, and that outcome is gated on the
    /// caller being a party (`views::check_tx`).
    TxCheck,
    /// P-4: a record's inclusion proof. The most disclosing read there is —
    /// the leaf is the whole record, verbatim — so it carries the same
    /// `full_access` rule the record's own view does.
    ProofMember(u64),
    ProofContract(u64),
}

impl Read {
    /// The concrete path this read is served at, and thus the path its viewer
    /// credential must be signed over. Pinned to the routes below by
    /// `serve::tests::every_read_path_names_a_route_this_node_serves`.
    pub fn path(&self) -> String {
        match self {
            Read::Network => "/network".to_string(),
            Read::Members => "/members".to_string(),
            Read::Member(id) => format!("/member/{id}"),
            Read::Contracts => "/contracts".to_string(),
            Read::Params => "/params".to_string(),
            Read::Proposals => "/proposals".to_string(),
            Read::Pending(member) => format!("/pending/{member}"),
            Read::PendingByKey(key) => format!("/pending/key/{key}"),
            Read::Whois(needle) => format!("/whois/{needle}"),
            Read::TxOutcome(hash) => format!("/tx/outcome/{hash}"),
            Read::TxCheck => "/tx/check".to_string(),
            Read::ProofMember(id) => format!("/proof/member/{id}"),
            Read::ProofContract(id) => format!("/proof/contract/{id}"),
        }
    }
}

/// Hard cap on a client request body.
///
/// `/tx` runs one Ed25519 verification per CLAIMED signer before any rate
/// limit, and `signers` is caller-supplied with no length bound of its own —
/// one 1.38 MB request bought 118 ms of verification on a live validator and
/// returned `200 OK`. A legitimate envelope is a transaction plus a handful of
/// 32-byte keys and 64-byte signatures; 64 KiB is orders of magnitude above
/// any real one and orders below what makes the work worth buying.
const MAX_BODY_BYTES: usize = 64 * 1024;

/// Cap on how many signatures one envelope may claim, checked before any of
/// them is verified. The body limit already bounds the work; this bounds it
/// again in the unit that actually costs — a curve operation each — and gives
/// a named refusal instead of a truncated parse.
pub const MAX_SIGNERS: usize = 32;

/// **A submission's JSON body, in the clear or sealed to this validator**
/// (`super::sealed`).
///
/// A wallet seals what it submits — a purchase carries its amount — to the
/// consensus key that attested its last attested read from this node's URL
/// (`ui/wallet/src/lib/api/transport.ts::sealedBody`), and posts it with
/// `x-edet-sealed`; this opens it with the key ring's half of the exchange
/// (`Node::agreement`), so the consensus secret never leaves the ring. A URL
/// that never attested — a node with no consensus power — is posted to in the
/// clear, and a plain body is taken as it always was: the transit sealing of a
/// submission holds against validators' nodes. Every route that takes a body a
/// wallet writes reads it through this: `/tx`, `/tx/check`, `/tx/digest`,
/// `/pending/sign`, `/pending/decline`. Gossip between validators (`/p2p/*`)
/// does not: it travels in the clear, each post signed by its sender's
/// consensus key (`super::p2p`).
///
/// Rejections mirror `axum::Json`'s, so a caller tells a malformed body from a
/// refused one the same way — 415 without a JSON content type, 400 for bytes
/// that are not JSON, 422 for JSON of the wrong shape — and a sealed body this
/// node cannot open (sealed to a key it does not hold, or on another chain)
/// is a 400, never a fall-through to the clear.
///
/// A viewer credential on the same request (`/tx/check`) is signed over the
/// bytes this reads, the envelope where the body is sealed (`bind_body`
/// digests them first), and its extractor runs ahead of this one, so nothing
/// is opened for a credential that does not verify.
pub(crate) struct SealedJson<T>(pub T);

#[async_trait::async_trait]
impl<T: serde::de::DeserializeOwned + Send> axum::extract::FromRequest<Arc<Node>> for SealedJson<T> {
    type Rejection = Response;

    async fn from_request(req: axum::extract::Request, node: &Arc<Node>) -> Result<Self, Response> {
        let is_json = req
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("application/json"));
        if !is_json {
            return Err((StatusCode::UNSUPPORTED_MEDIA_TYPE, "expected an application/json body").into_response());
        }
        let sealed = req.headers().contains_key(super::sealed::SEALED_HEADER);
        let bytes = axum::body::to_bytes(req.into_body(), MAX_BODY_BYTES)
            .await
            .map_err(|e| body_refusal(&e))?;
        let plain = if sealed {
            let Some(agreement) = node.agreement.get() else {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "this node holds no consensus key to open a sealed body; send it in the clear",
                )
                    .into_response());
            };
            let chain = node.reads.chain_id();
            super::sealed::open(chain, &bytes, |to, epk| agreement(to, epk)).map_err(|e| {
                (StatusCode::BAD_REQUEST, format!("a sealed body this node cannot open: {e:?}")).into_response()
            })?
        } else {
            bytes.to_vec()
        };
        serde_json::from_slice::<T>(&plain).map(SealedJson).map_err(|e| {
            let status = match e.classify() {
                serde_json::error::Category::Data => StatusCode::UNPROCESSABLE_ENTITY,
                _ => StatusCode::BAD_REQUEST,
            };
            (status, format!("malformed body: {e}")).into_response()
        })
    }
}

fn client_routes() -> Router<Arc<Node>> {
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/head", get(head))
        .route("/network", get(network))
        .route("/network/validators", get(network_validators))
        .route("/corridors", get(corridors))
        .route("/corridors/:partner", get(corridor_row))
        .route("/corridor/unit", get(corridor_unit))
        .route("/corridor/route", get(corridor_route))
        .route("/corridor/:partner/send/:n", get(corridor_send))
        .route("/corridor/:partner/sends", get(corridor_sends_page))
        .route("/corridor/:partner/sends/:member", get(corridor_sends))
        .route("/corridor/:partner/mirror/:n", get(corridor_mirror))
        .route("/corridor/:partner/mirrors", get(corridor_mirrors_page))
        .route("/members", get(members))
        .route("/member/:id", get(member))
        .route("/pass/:id", get(pass_read))
        .route("/contracts", get(contracts))
        .route("/params", get(params))
        .route("/proposals", get(proposals))
        .route("/whois/:key", get(whois))
        .route("/tx", post(submit_tx))
        .route("/tx/check", post(check_tx))
        .route("/tx/digest", post(tx_digest))
        .route("/tx/outcome/:hash", get(tx_outcome))
        .route("/proof/member/:id", get(proof_member))
        .route("/proof/contract/:id", get(proof_contract))
        .route("/pending/:member", get(pending_list))
        .route("/pending/key/:key", get(pending_by_key))
        .route("/pending/sign", post(pending_sign))
        .route("/pending/decline", post(pending_decline))
}

/// A tight CORS allowlist instead of `CorsLayer::permissive()`.
///
/// **The desktop and mobile app is a browser here too.** It embeds no
/// node and read it over IPC, so this layer only had to serve dev UIs; the
/// app runs no node now and every read it makes is a cross-origin fetch from
/// the WebView's own origin. Which origin that is depends on the platform and
/// on `useHttpsScheme`: wry serves the app from `tauri://localhost` on Linux
/// and macOS, and from `http://tauri.localhost` on Android with the scheme
/// left at its default (`https://tauri.localhost` when it is turned on).
/// Read off a handset rather than assumed — `location.href` there is
/// `http://tauri.localhost/`.
///
/// An origin missing here does not degrade to an unauthenticated read: the
/// browser refuses to send the request at all, so the app shows an
/// unreachable node against one that is answering perfectly well.
///
/// `Config::cors_ports` is the documented opt-in for the multi-instance
/// browser dev cluster (`just dev N`, one Vite server per node on `5173+i`).
fn cors_layer(cfg: &Config) -> CorsLayer {
    let mut origins: Vec<HeaderValue> = vec![
        HeaderValue::from_static("http://localhost:5173"),
        HeaderValue::from_static("http://127.0.0.1:5173"),
        // The Tauri webview's origins — all three, see above.
        HeaderValue::from_static("tauri://localhost"),
        HeaderValue::from_static("http://tauri.localhost"),
        HeaderValue::from_static("https://tauri.localhost"),
    ];
    for port in &cfg.cors_ports {
        if let Ok(v) = HeaderValue::from_str(&format!("http://localhost:{port}")) {
            origins.push(v);
        }
        if let Ok(v) = HeaderValue::from_str(&format!("http://127.0.0.1:{port}")) {
            origins.push(v);
        }
    }
    // Authenticated-reads §Standing signed-header scheme: a browser UI signing its
    // own reads needs every viewer header allowed through CORS preflight
    // like any other custom header. Taken from `auth::VIEWER_HEADERS` rather
    // than re-listed, because a header this layer forgets does not degrade
    // to an unauthenticated read — the browser refuses to send the request
    // at all, and the failure surfaces as an opaque transport error far from
    // its cause.
    let mut allowed = vec![
        axum::http::header::CONTENT_TYPE,
        // A submission sealed to this validator says so (`SealedJson`).
        axum::http::HeaderName::from_static(super::sealed::SEALED_HEADER),
    ];
    allowed.extend(super::auth::VIEWER_HEADERS.iter().map(|h| h.parse().unwrap()));
    allowed.push(crate::attest::NONCE_HEADER.parse().unwrap());
    // A response header a page may read must be EXPOSED, or the browser hides
    // it: every answer reads unsigned, and every sealed one reads as a signed
    // read answered in the clear.
    CorsLayer::new()
        .allow_origin(origins)
        .allow_methods([Method::GET, Method::POST])
        .allow_headers(allowed)
        .expose_headers([
            axum::http::HeaderName::from_static(crate::attest::ATTEST_HEADER),
            axum::http::HeaderName::from_static(super::sealed::SEALED_HEADER),
        ])
        // A custom request header makes every signed read a preflighted one,
        // and the wallet asks every declared node every poll: cached, the
        // browser asks permission once in ten minutes instead of once a read.
        .max_age(std::time::Duration::from_secs(600))
}

/// **A `/p2p/*` handler runs only behind an admitted signature.** The
/// admission is made where the post is priced (`read_rate_limit`, `p2p::admit`),
/// which leaves its mark (`p2p::Admitted`); a gossip route reached without one,
/// by a layer moved or a path the meter no longer names, is refused here
/// rather than served. Fail closed.
async fn p2p_guard(req: axum::extract::Request, next: Next) -> Response {
    if req.extensions().get::<super::p2p::Admitted>().is_some() {
        next.run(req).await
    } else {
        super::p2p::Refusal::NoCredential.into_response()
    }
}

/// Which per-source budget a request spends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Meter {
    /// None: `/health`, since a liveness probe must never be throttled.
    Free,
    /// The client surface's, `core::READ_BUCKET_CAPACITY`.
    Read,
    /// The gossip surface's, `core::GOSSIP_BUCKET_CAPACITY`: a peer relays
    /// every member's traffic, so it is not held to one client's rate, and is
    /// held to a rate all the same.
    Gossip,
}

/// Which budget a request of `path` spends.
///
/// **Every client path is metered per source address**, the write paths
/// included. `/tx` and the pending-pool endpoints have their own per-SIGNER
/// buckets behind them, but those are keyed on a verified signer, so the
/// signature verification itself — up to `MAX_SIGNERS` curve operations per
/// request — ran before any limit at all. The per-IP bucket ahead of it
/// bounds that work in the unit that costs (`read_cost`).
///
/// **A read that carries a credential is charged to who signed it**
/// (`auth::bill_signed_read`): a credential that verifies spends its member's
/// bucket, wherever it comes from, and everything else, an anonymous read and a
/// credential that does not verify alike, spends the source's. The curve
/// operation of the check is bounded per address all the same: by the source's
/// read tokens and a small allowance of failed checks past them
/// (`ReadSide::claim_gate`); and the entries a verified credential adds to the
/// replay window (`replay.rs`) are bounded by its member's bucket, which admits
/// fewer in a window than the member's share holds.
///
/// **So is the gossip surface**: `/p2p/tx` verifies up to `MAX_SIGNERS`
/// signatures a request like `/tx`. A post a validator of the set signed
/// spends that validator's own bucket, and anything else its source's
/// (`p2p::admit`), the check of a claimed key paid for before it is made.
///
/// **The gossip budgets and the admission are the gossip routes'**
/// (`GOSSIP_PATHS`): any other path under `/p2p/` is a read of a route
/// nobody serves, answered 404 like one.
fn meter(path: &str) -> Meter {
    if path == "/health" {
        Meter::Free
    } else if GOSSIP_PATHS.contains(&path) {
        Meter::Gossip
    } else {
        Meter::Read
    }
}

/// The routes the gossip between validators posts to (`client_router_with`),
/// each admitted by `p2p::admit` alone.
const GOSSIP_PATHS: [&str; 3] = ["/p2p/tx", "/p2p/pending-sign", "/p2p/pending-decline"];

/// Whether a credential on `path` is one its handler reads, and so one the
/// read is charged to the member of (`auth::bill_signed_read`). Not a write
/// that verifies its own signatures from its body (`priced_by_body`), not the
/// digest endpoint, which reads nobody, and not a corridor view, whose reader
/// is a partner validator or a party to a crossing and is held to the set the
/// path's corridor records (`auth::CorridorReader`): those spend the source's.
fn takes_credential(path: &str) -> bool {
    !priced_by_body(path) && path != "/tx/digest" && !path.starts_with("/corridor/")
}

/// Whether `path` is priced on its body (`read_cost`), and so read before it
/// is charged.
fn priced_by_body(path: &str) -> bool {
    matches!(path, "/tx" | "/pending/sign" | "/pending/decline") || path.starts_with("/p2p/")
}

/// What a page of a listing costs, in read-budget tokens, whichever listing
/// it is: `/members` and `/contracts` alike.
///
/// A page is up to `views::MAX_VIEW_ITEMS` rows. A `/members` page answers up
/// to `core::MAX_COLD_CAPACITY_PER_READ` max-flows, milliseconds each at
/// community scale; a `/contracts` page reads each of its rows' creditor legs
/// for the in-kind part. Both are built off the node lock, on the generation's
/// copy (`core::Generation`), and both are still a page of work for the
/// handler's thread against a struct read for `/params`: priced at one token,
/// as `/contracts` was, a source's 30 tokens a second bought thirty pages a
/// second of it.
pub(crate) const PAGE_COST: f64 = super::core::MAX_COLD_CAPACITY_PER_READ as f64;

/// What one read of `path` may cost this node, in read-budget tokens.
///
/// **A budget by request count is a budget on the cheapest request.**
/// A page of a listing is hundreds of rows, and `/members` answers a max-flow
/// per member it computes — bounded per read by
/// `core::MAX_COLD_CAPACITY_PER_READ`, each milliseconds at community scale —
/// against microseconds for `/params`. One price for both either lets the
/// expensive read run at the cheap one's rate or refuses ordinary polling, so
/// a page costs `PAGE_COST`.
///
/// The worst case rather than the measured cost, so the price is a property of
/// the endpoint that a caller can predict and a reader can check: a listing
/// served entirely from the capacity cache is charged the same as one that
/// filled it, which over-charges by exactly the amount the cache saved.
///
/// **A PAGE is a read**, at the same price, and that is deliberate. The
/// cold-capacity budget is per read, so a walk of N pages does N reads' worth
/// of work and pays for N reads. Pricing by rows served instead would make
/// `?limit=1` the cheapest way to drive the whole listing.
///
/// **A write is priced by the verification it forces.** `/tx`, the
/// pending-pool endpoints and their gossip twins (`/p2p/*`) verify one
/// signature per claimed signer before their own per-signer bucket can key on
/// anything — up to `MAX_SIGNERS` curve operations per unauthenticated
/// request. The body is not parsed at this layer; its size bounds the signers
/// it can carry (a key is 32 bytes and a signature 64), so the charge is one
/// token for the request and one more per eight signers the body could hold.
/// **The size is the body's own, read under the transport cap before the
/// charge** (`read_rate_limit`), never a `Content-Length` the sender wrote: a
/// chunked body carries none, and was charged one token for 64 KiB. A body
/// sealed to this validator (`SealedJson`) is priced on the bytes that arrive,
/// hex twice over and an envelope around it, so it pays for more signers than
/// it can carry: the over-charge runs toward the sender, never toward the
/// node. A wallet pads what it submits to a power of two over 512 bytes
/// (`sealed::pad_json`), so a small submission weighs 1,284 bytes on the wire
/// and costs under three tokens, and one padded to 1,024 weighs 2,308 and
/// costs four.
pub(super) fn read_cost(path: &str, body_len: usize) -> f64 {
    match path {
        // `/tx/check` is one read HERE and no more: the ledger copy a party's
        // dry run takes, and the claimed signers it verifies first, are bounded
        // by the party's own bucket (`ReadSide::allow_dry_run`), keyed on the
        // viewer and charged before either, since a price on this
        // address-keyed bucket throttles a wallet's decision round behind a
        // shared address and barely slows a key behind many.
        // `/corridors` is a page too: up to `CORRIDORS_PAGE` rows with their
        // sends counted, read off the generation's copy like the others, and
        // one corridor's row (`/corridors/<P>`, what a partner's rate duty and
        // a route search read) is priced as the page. A page of a corridor's
        // line or of its mirrors (`views::corridor_sends_page_on`,
        // `views::corridor_mirrors_page_on`) is priced by what it asks
        // (`sends_page_cost`): a partner's node reads the window once a poll
        // and then a page of one row for every number it acts on, and a page
        // of one row priced as a listing would spend the partner's whole
        // budget on a dozen of them. A route search is priced where it is
        // charged (`route_cost`), by the partners it asks.
        "/members" | "/contracts" | "/corridors" => PAGE_COST,
        p if p.starts_with("/corridors/") => PAGE_COST,
        p if is_corridor_page(p) => sends_page_cost(p),
        p if priced_by_body(p) => 1.0 + body_len as f64 / (96.0 * 8.0),
        _ => 1.0,
    }
}

/// Whether `path` is a page of a corridor's line, `/corridor/<P>/sends`
/// (`corridor_sends_page`), or of how this chain handled the partner's,
/// `/corridor/<P>/mirrors` (`corridor_mirrors_page`), with or without its
/// query.
fn is_corridor_page(path: &str) -> bool {
    path.split('?')
        .next()
        .is_some_and(|p| p.starts_with("/corridor/") && (p.ends_with("/sends") || p.ends_with("/mirrors")))
}

/// **What a page of a corridor's line or mirrors costs**: one read and a
/// sixteenth more for every row asked (`limit`), a listing's price
/// (`PAGE_COST`) at the most, which a page of more than a hundred rows
/// reaches; a page asking one row is about one read. **The `limit` is the one
/// the extractor decodes** (`Query<SendsPageQuery>`, so an escaped spelling is
/// the same value); a path whose query it would refuse is priced as a
/// listing.
fn sends_page_cost(path: &str) -> f64 {
    let limit = path
        .parse::<axum::http::Uri>()
        .ok()
        .and_then(|uri| Query::<SendsPageQuery>::try_from_uri(&uri).ok())
        .map(|Query(page)| page.limit);
    match limit {
        Some(limit) => (1.0 + limit as f64 / 16.0).min(PAGE_COST),
        None => PAGE_COST,
    }
}

/// Whose budget this read spends.
///
/// The socket's peer address, unless the operator has asserted that a reverse
/// proxy in front of this node sets `X-Forwarded-For`
/// (`Config::trust_forwarded_for`). **Trusting that header by default would
/// turn the read budget off**: any client can set it, so every request would
/// arrive with a fresh bucket. Not trusting it behind a proxy has the mirror
/// cost and a much smaller one — every reader shares the proxy's bucket, so
/// the community throttles itself rather than the node being defenceless.
///
/// The FIRST entry, which is the original client where the proxy appends and
/// the client's claim where it does not. That is exactly why this is an
/// operator's assertion: it is only sound when the proxy overwrites the header
/// and nothing else can reach this port, and neither is checkable here.
///
/// An ADDRESS, not yet a budget: `core::source_key` keys it, an IPv6 address
/// by its prefix and beside it the /48 holding it, and an IPv4-mapped one as
/// its IPv4, whichever way it arrived.
fn reader_ip(node: &Arc<Node>, req: &axum::extract::Request, remote: IpAddr) -> IpAddr {
    if !node.cfg.trust_forwarded_for {
        return remote;
    }
    req.headers()
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(remote)
}

/// **A halted node answers nothing but its halt.**
///
/// Four things stop a node, and a client is told which: the invariant audit
/// refusing a block, the block log, the certificate log or a snapshot refusing a write,
/// the consensus engine hanging on a failure of its own log, and a block the
/// validators certified that this node's own checks refuse (`HaltCause`). The last two leave a
/// sound ledger that no longer advances, which is still not a height to read
/// from.
///
/// A block applies in place, so a block the audit refused leaves the ledger
/// it refused in memory; the engine's answer is to bring the process down,
/// and that takes a moment during which this surface is still bound. Serving
/// a state the invariants say cannot exist — even for a moment, even
/// read-only — is the one thing a fail-stop exists to prevent, so every
/// route answers 503 with the height it stopped at.
///
/// **The clause stays in the operator's log.** An audit clause names the
/// figures it compared — a member's cached debt against the book, a
/// committed total — so serving it would hand a stranger the exact amounts a
/// sealed chain rounds in every other view. The engine prints it at the halt.
///
/// 503 rather than 500: the node is not broken, it has stopped on purpose,
/// and a client's right answer is to read another node
/// (`views::head`'s cross-check).
async fn halt_guard(State(node): State<Arc<Node>>, req: axum::extract::Request, next: Next) -> Response {
    let halt = node.reads.halted().cloned();
    match halt {
        Some(h) => {
            let (error, reason) = match h.cause {
                crate::replica::HaltCause::Invariant => (
                    "this node stopped: a committed block left the ledger in a state the invariants say cannot exist",
                    "the invariant audit refused this block; the clause it failed is in this node's log",
                ),
                crate::replica::HaltCause::Store => (
                    "this node stopped: its store refused a block it had applied",
                    "the block log, the certificate log or a snapshot could not be written; the I/O error is in this \
                     node's log, and an operator repairs the disk and restarts it",
                ),
                crate::replica::HaltCause::ConsensusLog => (
                    "this node stopped: its consensus log failed, and restarting it unattended could sign twice",
                    "the consensus engine's safety failure is in this node's log; an operator restarts it",
                ),
                crate::replica::HaltCause::Diverged => (
                    "this node stopped: the validators certified a block its own checks refuse",
                    "its clock is more than ten minutes behind the block's time, or its ledger diverged from the \
                     validators'; the operator's runbook says which (sections 5 and 10)",
                ),
            };
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": error, "halted_at_height": h.height, "reason": reason })),
            )
                .into_response()
        }
        None => next.run(req).await,
    }
}

/// Per-source token-bucket guard over the client and gossip surfaces (see
/// `meter`), so an anonymous caller cannot drive unbounded full-state
/// serialization (`/members`, `/contracts`), dry-run/encoding work
/// (`/tx/check`, `/tx/digest`) or signature verification (`/tx`, `/p2p/tx`)
/// in a tight loop. Applied as an outer layer over the merged router (client
/// routes + `/p2p/*`) rather than per-route — the path check inside is what
/// keeps `/health` free and gives `/p2p/*` its own budgets and its admission
/// (`p2p::admit`), since a middleware `Router::layer` call has no per-route
/// granularity of its own.
///
/// **A body priced on its size is read here first**, up to `MAX_BODY_BYTES`
/// and refused past it (413), and charged on the bytes that arrived; the
/// handler then reads the same bytes. The length a sender declares is no
/// price: a chunked body declares none.
async fn read_rate_limit(
    State(node): State<Arc<Node>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    req: axum::extract::Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();
    let meter = meter(&path);
    if meter == Meter::Free {
        return next.run(req).await;
    }
    let ip = reader_ip(&node, &req, remote.ip());
    let source = super::core::source_key(ip, node.cfg.ipv6_source_prefix);
    // **A credential is checked over the body it arrived with**, so a request
    // that carries one to a path that reads it has the body read here, as a
    // body priced on its size does (`priced_by_body`).
    let signed = meter == Meter::Read && takes_credential(&path) && super::auth::has_any_viewer_header(req.headers());
    let (mut req, body_len, digest) = if priced_by_body(&path) || signed {
        let (parts, body) = req.into_parts();
        let bytes = match axum::body::to_bytes(body, MAX_BODY_BYTES).await {
            Ok(bytes) => bytes,
            Err(e) => return body_refusal(&e),
        };
        let len = bytes.len();
        let digest = super::auth::body_digest(&bytes);
        (axum::extract::Request::from_parts(parts, axum::body::Body::from(bytes)), len, digest)
    } else {
        (req, 0, super::auth::body_digest(b""))
    };
    // A page of a corridor's line or mirrors is priced by the rows its query
    // asks (`sends_page_cost`), a route search by the partners it would ask
    // (`route_cost`); every other read by its path alone.
    let cost = if path == ROUTE_PATH {
        route_cost(&node, req.uri())
    } else if is_corridor_page(&path) {
        let priced = req.uri().path_and_query().map_or(path.clone(), |p| p.as_str().to_string());
        read_cost(&priced, body_len)
    } else {
        read_cost(&path, body_len)
    };
    // **A gossip post is admitted by its signature or not at all**
    // (`p2p::admit`): before its body is parsed, charged to the validator that
    // signed it, and a claim that fails charged to its source.
    if meter == Meter::Gossip {
        let target = super::auth::request_target(req.uri()).to_string();
        let method = req.method().as_str().to_string();
        let now = super::auth::now_unix_secs();
        return match super::p2p::admit(&node, &method, &target, req.headers(), &digest, &source, cost, now) {
            Ok(_) => {
                req.extensions_mut().insert(super::p2p::Admitted);
                next.run(req).await
            }
            Err(why) => {
                node.p2p_refusals.note(why, ip);
                why.into_response()
            }
        };
    }
    // **A recorded partner validator reading its page, or confirming the
    // set, the unit or its row, spends its own bucket**
    // (`auth::corridor_partner`): its service reads at the pace of the
    // numbers it acts on and of its duties, and anonymous traffic from its
    // address, the route searches it makes for others among it, must not
    // starve it. A claim of its key that fails is charged to the source here
    // like any read.
    let partner = if meter == Meter::Read && (is_corridor_page(&path) || super::auth::is_partner_duty(&path)) {
        super::auth::corridor_partner(&node, &req, &source)
    } else {
        None
    };
    // **A credential that verifies is the member's, and the read spends the
    // member's bucket** (`auth::bill_signed_read`): members behind one address
    // are not one party, and what nobody signed spends the address's alone. A
    // credential that does not verify is charged to the source like any read.
    let billed = if signed && partner.is_none() {
        super::auth::bill_signed_read(&node, &mut req, &digest, &source, cost)
    } else {
        super::auth::Billed::Source
    };
    let allowed = match (partner, billed) {
        (Some(key), _) => node.reads.allow_partner_cost(&key, cost),
        (_, super::auth::Billed::Member) => true,
        (_, super::auth::Billed::MemberDry) => false,
        (_, super::auth::Billed::Source) => node.reads.allow_read_cost(&source, cost),
    };
    if allowed {
        next.run(req).await
    } else {
        (StatusCode::TOO_MANY_REQUESTS, "too many requests").into_response()
    }
}

// **A read takes no node lock**, the lock every commit needs: it builds its
// answer on the ledger the last commit that wrote published, an `Arc` the
// read side hands out (`Node::read_base`, `core::ReadSide`), with the few
// figures that move with every block beside it, and charges, admits and looks
// up in the read side's own tables, each behind a lock of its own held for the
// lookup (`one_read_does_not_hold_the_node_lock_for_long`). What still takes
// the node lock is a proof, from the root cache the last block left, a path's
// worth of hashes; the copy a read finds missing (a node just opened) is
// taken under it once.

async fn head(State(node): State<Arc<Node>>, Viewer(viewer): Viewer) -> Json<Value> {
    let base = node.read_base();
    Json(views::head_on(&base, viewer))
}

async fn network(State(node): State<Arc<Node>>, Viewer(viewer): Viewer) -> Json<Value> {
    let base = node.read_base();
    Json(views::network_on(&base, &node.cfg, viewer))
}

/// The validator set a corridor partner records for this chain, the same bytes
/// from every validator (`views::network_validators_on`). Takes no viewer: a
/// body sealed to a caller's key is a body no second validator can attest.
async fn network_validators(State(node): State<Arc<Node>>) -> Json<Value> {
    let base = node.read_base();
    Json(views::network_validators_on(base.state()))
}

/// The query of a page of `/corridors`: `?after=<partner id>`.
#[derive(serde::Deserialize)]
struct CorridorsQuery {
    after: Option<String>,
}

/// The corridors this ledger holds (`views::corridors_on`), a page by partner
/// id from the one past `after`, anonymous, with the partner's rate and
/// forwarding dial as this node last saw them.
async fn corridors(State(node): State<Arc<Node>>, Query(page): Query<CorridorsQuery>) -> Json<Value> {
    let base = node.read_base();
    let rates = node.partner_rates.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Json(views::corridors_on(base.state(), &rates, page.after.as_deref()))
}

/// One corridor's row of `/corridors` (`views::corridor_row_on`), anonymous;
/// 404 where this ledger holds no corridor to `partner`.
async fn corridor_row(State(node): State<Arc<Node>>, Path(partner): Path<String>) -> Response {
    let base = node.read_base();
    let rates = node.partner_rates.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match views::corridor_row_on(base.state(), &rates, &partner) {
        Some(v) => Json(v).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The path of a route search (`corridor_route`).
const ROUTE_PATH: &str = "/corridor/route";

/// The query of a route search: `?to=<chain id>`, and `&hops=<1|2>`, how many
/// partners deep it goes (`hops_of`), 1 where absent.
#[derive(serde::Deserialize)]
struct RouteQuery {
    to: String,
    hops: Option<String>,
}

impl RouteQuery {
    /// **The search this query asks, decoded once**: the chain id a path can
    /// carry and the depth, or why it is no search. The handler's extractor
    /// and the price (`route_cost`) both read the query through this, so what
    /// is charged is what runs.
    fn asked(&self) -> Result<(&str, u8), &'static str> {
        if !edet_state::corridor::path_safe(&self.to) || self.to.len() > edet_state::corridor::MAX_CHAIN_ID_LEN {
            return Err("not a chain id a path can carry");
        }
        let hops = hops_of(self.hops.as_deref()).ok_or("hops is 1 or 2")?;
        Ok((&self.to, hops))
    }
}

/// How many partners deep a route search goes: `1` (also where the query
/// names none) or `2`; any other value is not a depth.
fn hops_of(hops: Option<&str>) -> Option<u8> {
    match hops {
        None | Some("1") => Some(1),
        Some("2") => Some(2),
        Some(_) => None,
    }
}

/// **What a route search costs the reader**: a page (`PAGE_COST`) for every
/// read it would make (`corridor::route_reads`: a read of each partner whose
/// answer for the destination is not cached and, at `hops=2`, of each whose
/// deeper answer is not cached either, since nobody knows beforehand whether
/// the first level will find nothing), a source's whole bucket at the most,
/// so a node with more partners than the bucket holds pages can still answer;
/// one read where every answer is cached or nobody is to be asked. **The
/// query is decoded by the extractor's own parser** (`Query<RouteQuery>`), so
/// an escaped spelling of a chain id or a depth costs what the plain one does;
/// a query that names no destination, or a depth that is none, is one read,
/// and answered 400.
fn route_cost(node: &Arc<Node>, uri: &axum::http::Uri) -> f64 {
    let reads = match Query::<RouteQuery>::try_from_uri(uri) {
        Ok(Query(q)) => match q.asked() {
            Ok((to, hops)) => crate::corridor::route_reads(node, to, hops),
            Err(_) => 0,
        },
        Err(_) => 0,
    };
    if reads == 0 {
        return 1.0;
    }
    (PAGE_COST * reads as f64).min(super::core::READ_BUCKET_CAPACITY)
}

/// **`GET /corridor/route?to=<chain>&hops=<1|2>`**: how this node would reach
/// `to` (`corridor::route_on`): directly, where this ledger holds an open
/// corridor to it, and through each configured partner that holds an open
/// corridor to it with its `forwarding` dial on, as more than a third of the
/// set this ledger records for that partner attested. **At `hops=2`, where
/// that names no partner and there is no direct corridor, it asks each
/// partner's own node for its plain search and names the partner's partners
/// that forward to `to`** (`next`), attested the same way: a way two partners
/// deep, which is the partner's node's word and which each hop's ledger checks
/// again when the send is forwarded. `hops` is 1 where absent and `hops=1`
/// answers exactly as it did before there was a second level. Anonymous; a
/// chain id a path cannot carry, and a `hops` other than 1 or 2, is a 400.
async fn corridor_route(State(node): State<Arc<Node>>, Query(q): Query<RouteQuery>) -> Response {
    match q.asked() {
        Ok((to, hops)) => Json(crate::corridor::route_on(&node, to, hops).await).into_response(),
        Err(why) => (StatusCode::BAD_REQUEST, why).into_response(),
    }
}

/// This chain's id and unit (`edet_view::disclose::corridor_unit`), what a
/// partner's `CorridorPartnerUnit` reads. Takes no viewer, as the validator
/// set does: the same bytes from every validator, attested to a nonce.
async fn corridor_unit(State(node): State<Arc<Node>>) -> Json<edet_state::corridor::UnitBody> {
    let base = node.read_base();
    Json(edet_view::disclose::corridor_unit(base.state()))
}

/// The body a corridor view serves, or what a harness's lying validator serves
/// in its place (`super::Faults::corridor_lie`).
fn corridor_body(node: &Node, body: Value) -> Response {
    let lie = node.faults.get().is_some_and(|f| f.corridor_lie);
    Json(if lie { views::corridor_lie(body) } else { body }).into_response()
}

/// One of this chain's sends across a corridor, to whom
/// `views::corridor_send_access` admits: a partner validator in the clear, the
/// sender or the beneficiary sealed to its key (`CorridorReader`). Anybody
/// else, and a number not reached, is a 404, so the answer does not say
/// whether the send exists; a number given up and pruned is served `lost` to a
/// partner validator (`views::corridor_send_on`).
async fn corridor_send(
    State(node): State<Arc<Node>>,
    Path((partner, n)): Path<(String, u64)>,
    reader: CorridorReader,
) -> Response {
    let base = node.read_base();
    if !views::corridor_send_access(base.state(), &partner, n, &reader) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match views::corridor_send_on(base.state(), &partner, n) {
        Some(v) => corridor_body(&node, v),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The query of a page of a corridor's line: `?from=<n>&limit=<l>`.
#[derive(serde::Deserialize)]
struct SendsPageQuery {
    from: u64,
    limit: u64,
}

/// **A page of this chain's line across a corridor**
/// (`views::corridor_sends_page_on`), to the partner's validators only, in
/// the clear and attested (`CorridorReader::Partner`): the body the partner's
/// ledger reads to mirror and refuse what is on it, the request target with
/// its query signed as the path. 404 to anybody else, where the corridor is
/// not there, and for a page asking nothing or more than the window.
async fn corridor_sends_page(
    State(node): State<Arc<Node>>,
    Path(partner): Path<String>,
    Query(page): Query<SendsPageQuery>,
    reader: CorridorReader,
) -> Response {
    if !matches!(reader, CorridorReader::Partner) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let base = node.read_base();
    match views::corridor_sends_page_on(base.state(), &partner, page.from, page.limit) {
        Some(v) => corridor_body(&node, serde_json::to_value(v).unwrap_or(Value::Null)),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The sends one member made across a corridor (`views::corridor_sends_on`),
/// to that member's own credential, sealed to its key; 404 to anybody else
/// and where the corridor is not there.
async fn corridor_sends(
    State(node): State<Arc<Node>>,
    Path((partner, member)): Path<(String, u64)>,
    Viewer(viewer): Viewer,
) -> Response {
    if viewer != Some(member) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let base = node.read_base();
    match views::corridor_sends_on(base.state(), &partner, member) {
        Some(v) => Json(v).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// **A page of how this chain handled the partner's line**
/// (`views::corridor_mirrors_page_on`), to the partner's validators only, in
/// the clear and attested (`CorridorReader::Partner`): the body the partner's
/// ledger reads to settle its sends, the request target with its query signed
/// as the path. 404 to anybody else, where the corridor is not there, and for
/// a page asking nothing or more than the window.
async fn corridor_mirrors_page(
    State(node): State<Arc<Node>>,
    Path(partner): Path<String>,
    Query(page): Query<SendsPageQuery>,
    reader: CorridorReader,
) -> Response {
    if !matches!(reader, CorridorReader::Partner) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let base = node.read_base();
    match views::corridor_mirrors_page_on(base.state(), &partner, page.from, page.limit) {
        Some(v) => corridor_body(&node, serde_json::to_value(v).unwrap_or(Value::Null)),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// How this chain handled one of the partner's sends
/// (`views::corridor_mirror_on`), to the partner's validators only, in the
/// clear (`CorridorReader::Partner`); 404 to anybody else and where it cannot
/// say.
async fn corridor_mirror(
    State(node): State<Arc<Node>>,
    Path((partner, n)): Path<(String, u64)>,
    reader: CorridorReader,
) -> Response {
    if !matches!(reader, CorridorReader::Partner) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let base = node.read_base();
    match views::corridor_mirror_on(base.state(), &partner, n) {
        Some(v) => corridor_body(&node, v),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// **Every page is one read at the endpoint's price** (`PAGE_COST`), and the
/// cold-capacity budget is per read — so a walk of N pages costs N reads and N
/// budgets, which is the point. Pricing a page cheaper than a whole listing
/// would make `?limit=1` the cheapest way to drive the same total work.
/// The page and the cached capacities are built on the generation's copy, on
/// this handler's thread; the up to `MAX_COLD_CAPACITY_PER_READ` max-flows it
/// still owes run under a permit (`Node::heavy_permit`) on a blocking thread,
/// and what they compute is kept with the copy for the next read: a commit
/// never waits behind a row or a capacity query, and a page with none owed
/// takes no permit.
async fn members(State(node): State<Arc<Node>>, Viewer(viewer): Viewer, Query(page): Query<views::Page>) -> Response {
    let base = node.read_base();
    let rows = views::members_rows(&base, viewer, page);
    if !rows.owes_cuts() {
        return Json(rows.finish(&base.copy)).into_response();
    }
    let Some(permit) = node.heavy_permit().await else { return busy() };
    blocking(permit, move || rows.finish(&base.copy)).await
}

/// **The refusal of a dry run or a cold capacity page the node has no permit
/// for** (`Node::heavy_permit`): 429, `Retry-After: 1`, and a body naming what
/// is full.
fn busy() -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [(axum::http::header::RETRY_AFTER, "1")],
        "too many dry runs and capacity pages at once, retry in a second",
    )
        .into_response()
}

/// `work` on a blocking thread, holding `permit` until it is done, answered as
/// JSON. A computation that panics answers 500 and frees its permit.
async fn blocking(
    permit: tokio::sync::OwnedSemaphorePermit,
    work: impl FnOnce() -> Value + Send + 'static,
) -> Response {
    let ran = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await;
    match ran {
        Ok(v) => Json(v).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// The same as `members`, for one member's one cut.
async fn member(State(node): State<Arc<Node>>, Path(id): Path<u64>, Viewer(viewer): Viewer) -> Response {
    let base = node.read_base();
    let detail = views::member_detail(&base, id, viewer);
    if !detail.owes_cut() {
        return Json(detail.finish(&base.copy)).into_response();
    }
    let Some(permit) = node.heavy_permit().await else { return busy() };
    blocking(permit, move || detail.finish(&base.copy)).await
}

/// **A pass** (`crate::pass`): the member's own read, billed to its own
/// bucket and answered sealed to it like any signed read, refused for a
/// member that is not active or asked to leave (`views::pass_draft`). The
/// cut its ceiling is read off is answered from the copy where a read at
/// this generation computed it, and otherwise computed under a permit on a
/// blocking thread, as the member detail's is.
///
/// **The signature is inside the answer**: the validator's consensus key, at
/// the height the read was served from, over `pass::digest` of the pass's
/// canonical bytes, so a seller holding the bytes, the key and the signature
/// verifies them with no node and no seal (`pass::verify`). A node that signs
/// for no validator issues no pass.
async fn pass_read(State(node): State<Arc<Node>>, Path(id): Path<u64>, Viewer(viewer): Viewer) -> Response {
    let base = node.read_base();
    let draft = match views::pass_draft(base.state(), id, viewer) {
        Ok(draft) => draft,
        Err(refusal) => return Json(json!({ "error": refusal.say() })).into_response(),
    };
    let Some(attestor) = node.attestor.get() else {
        return Json(json!({ "error": "no pass: this node signs for no validator" })).into_response();
    };
    let capacity = match base.copy.capacity_cached_minor(id) {
        Some(capacity) => capacity,
        None => {
            let Some(permit) = node.heavy_permit().await else { return busy() };
            let copy = base.copy.clone();
            let cut = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                copy.capacity_minor(id)
            })
            .await;
            match cut {
                Ok(capacity) => capacity,
                Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            }
        }
    };
    let pass = draft.finish(capacity);
    let bytes = pass.to_bytes();
    let Some((key, signature)) = attestor(base.height, &crate::pass::digest(&bytes)) else {
        return Json(json!({ "error": "no pass: the ledger names no key this node holds" })).into_response();
    };
    Json(json!({
        "pass": hex_of(&bytes),
        "key": crate::block::hex32(&key),
        "signature": hex_of(&signature),
    }))
    .into_response()
}

async fn contracts(
    State(node): State<Arc<Node>>,
    Viewer(viewer): Viewer,
    Query(page): Query<views::Page>,
) -> Json<Value> {
    let base = node.read_base();
    Json(views::contracts_on(base.state(), viewer, page))
}

async fn params(State(node): State<Arc<Node>>, Viewer(viewer): Viewer) -> Json<Value> {
    let base = node.read_base();
    Json(views::params_on(base.state(), viewer))
}

async fn proposals(State(node): State<Arc<Node>>, Viewer(viewer): Viewer) -> Json<Value> {
    let base = node.read_base();
    Json(views::proposals_on(base.state(), viewer))
}

/// Dry-run a transaction against current state; returns the bond quote to
/// anyone, and `{ok}` or the rejection code to a party (see `views::check_tx`
/// for why the outcome is the sensitive half).
///
/// The extractor must come BEFORE the `Json` body: axum runs extractors in
/// declaration order and `Json` consumes the request, so a body extractor
/// ahead of a header one fails to compile rather than silently skipping it.
async fn check_tx(
    State(node): State<Arc<Node>>,
    Viewer(viewer): Viewer,
    SealedJson(tx): SealedJson<crate::block::SignedTx>,
) -> Response {
    let now = node.propose_time();
    // Four steps, none under the node lock: who asks and the dry-run token;
    // the claimed signers' signatures, verified; the quote, on the ledger as
    // published (`Node::read_base`); the dry run on a copy of that, under a
    // permit (`Node::heavy_permit`) on a blocking thread.
    let begun = views::check_tx_begin(&node.reads, node.read_base().state(), &tx, viewer);
    let verify = match begun {
        views::Begun::Done(v) => return Json(v).into_response(),
        views::Begun::Throttled { .. } => {
            return (StatusCode::TOO_MANY_REQUESTS, "too many dry runs").into_response();
        }
        views::Begun::Verify(v) => v,
    };
    let verified = verify.verify();
    // The dry run is a pass over the whole ledger, so it runs under a permit
    // on a blocking thread, and a node with none free answers 429 and hands
    // the party its token back (`ReadSide::refund_dry_run`).
    let Some(permit) = node.heavy_permit().await else {
        if let Some(viewer) = viewer {
            node.reads.refund_dry_run(viewer);
        }
        return busy();
    };
    let base = node.read_base();
    let copy = base.copy.clone();
    let checked = views::check_tx_prepare(&node.reads, copy.state(), base, &tx, verified);
    blocking(permit, move || checked.finish(now)).await
}

/// What this node knows became of a submitted transaction: committed
/// and applied, committed and rejected (with the ET code), still pending,
/// or unknown.
async fn tx_outcome(
    State(node): State<Arc<Node>>,
    Path(hash): Path<String>,
    ViewerParty(viewer): ViewerParty,
) -> Json<Value> {
    Json(views::tx_outcome_on(&node.reads, node.read_base().state(), &hash, viewer.as_ref()))
}

/// The digest a client must sign for this transaction envelope: the
/// client supplies its own `nonce`/`not_after_epoch`, and the response is
/// bound to THIS node's `chain_id`.
async fn tx_digest(State(node): State<Arc<Node>>, SealedJson(req): SealedJson<views::TxDigestReq>) -> Json<Value> {
    Json(views::tx_digest(node.reads.chain_id(), &req))
}

/// Which member holds this public key (hex)?
async fn whois(State(node): State<Arc<Node>>, Path(key): Path<String>, Viewer(viewer): Viewer) -> Json<Value> {
    Json(views::whois_on(&node.reads, node.read_base().state(), &key, viewer))
}

/// P-4: a record's inclusion proof against this node's current state root,
/// with the root and height it was computed against. See `views::proof_member`
/// for why this is gated as tightly as the record's own view.
async fn proof_member(State(node): State<Arc<Node>>, Path(id): Path<u64>, Viewer(viewer): Viewer) -> Json<Value> {
    Json(views::proof_member(&node.lock(), id, viewer))
}

async fn proof_contract(State(node): State<Arc<Node>>, Path(id): Path<u64>, Viewer(viewer): Viewer) -> Json<Value> {
    Json(views::proof_contract(&node.lock(), id, viewer))
}

/// Multi-party proposals involving this member.
async fn pending_list(State(node): State<Arc<Node>>, Path(member): Path<u64>, Viewer(viewer): Viewer) -> Json<Value> {
    Json(views::pending_on(&node.reads, node.read_base().state(), member, viewer))
}

/// The same, for a caller the ledger cannot name yet: a device holding a key
/// whose first trade is still waiting for its counterparty's signature.
///
/// `ViewerParty` rather than `Viewer` is the whole difference — the latter
/// resolves an unattributed key to anonymous, which is right everywhere else
/// and would make this endpoint unreachable by the only callers it is for.
async fn pending_by_key(
    State(node): State<Arc<Node>>,
    Path(key): Path<String>,
    ViewerParty(viewer): ViewerParty,
) -> Json<Value> {
    let Some(bytes) = crate::block::unhex32(&key) else {
        return Json(serde_json::json!({ "error": "malformed key" }));
    };
    Json(views::pending_by_key_on(&node.reads, node.read_base().state(), bytes, viewer))
}

/// Sign (or open) a multi-party proposal.
async fn pending_sign(State(node): State<Arc<Node>>, SealedJson(req): SealedJson<PendingSignReq>) -> Json<Value> {
    Json(super::driver::pending_sign(&node, req).await)
}

/// Decline a multi-party proposal.
async fn pending_decline(State(node): State<Arc<Node>>, SealedJson(req): SealedJson<PendingDeclineReq>) -> Json<Value> {
    Json(super::driver::pending_decline(&node, req).await)
}

/// A client submits a transaction (JSON `SignedTx`). Queue + gossip.
async fn submit_tx(State(node): State<Arc<Node>>, SealedJson(tx): SealedJson<crate::block::SignedTx>) -> Json<Value> {
    // The hash the outcome is keyed on (`/tx/outcome/:hash`), handed back so
    // the wallet can learn that a queued transaction was refused at commit —
    // without it a member saw "sent" and nothing else, since the client cannot
    // reproduce the consensus encoding of the signed envelope itself.
    let hash = tx.hash().ok().map(|h| crate::block::hex32(&h));
    // And where it was not queued, which screen refused it: answered bare, a
    // refusal read as a bad signature whatever had refused it.
    Json(super::driver::submit_answer(super::driver::submit(&node, tx).await, hash))
}

// --- peer endpoints --------------------------------------------------------

async fn p2p_tx(State(node): State<Arc<Node>>, Json(w): Json<Wire>) -> Json<Value> {
    if let Wire::Tx { tx } = w {
        // A peer's relay is answered `ok` whatever this mempool did with it.
        let _ = super::driver::submit(&node, tx).await;
    }
    Json(json!({ "ok": true }))
}

/// Peer gossip of pending-pool signatures/declines: same handlers as the
/// client endpoints (idempotent; only new information re-floods).
async fn p2p_pending(State(node): State<Arc<Node>>, Json(w): Json<Wire>) -> Json<Value> {
    match w {
        Wire::PendingSign { req } => {
            super::driver::pending_sign(&node, req).await;
        }
        Wire::PendingDecline { req } => {
            super::driver::pending_decline(&node, req).await;
        }
        _ => {}
    }
    Json(json!({ "ok": true }))
}

#[cfg(test)]
mod limiter_tests {
    use super::*;
    use crate::serve::core::MAX_COLD_CAPACITY_PER_READ;

    /// Every client path but `/health` is metered per source, the gossip
    /// surface on a budget of its own, and a write is priced by the
    /// verification work its body can carry: one token for the request and one
    /// more per eight signers' worth of bytes, gossip included.
    #[test]
    fn every_path_but_health_is_metered_and_a_write_is_priced_by_its_signers() {
        assert_eq!(meter("/health"), Meter::Free);
        for path in ["/p2p/tx", "/p2p/pending-sign", "/p2p/pending-decline"] {
            assert_eq!(meter(path), Meter::Gossip, "{path} is metered on the gossip budgets");
            assert!(priced_by_body(path), "{path} is priced by its body");
        }
        assert_eq!(meter("/p2p/propose"), Meter::Read, "a path nobody serves is a read, answered 404");
        for path in ["/tx", "/pending/sign", "/pending/decline", "/members", "/head", "/tx/check"] {
            assert_eq!(meter(path), Meter::Read, "{path} is metered");
        }
        assert_eq!(read_cost("/members", 0), MAX_COLD_CAPACITY_PER_READ as f64);
        assert_eq!(read_cost("/tx/check", 64), 1.0, "a dry run is one read here; its copy is bucketed per party");
        assert_eq!(read_cost("/tx/digest", 0), 1.0, "an encoding is one read");
        assert_eq!(read_cost("/tx", 0), 1.0);
        assert_eq!(read_cost("/tx", MAX_SIGNERS * 96), 5.0, "thirty-two signers is five tokens");
        assert_eq!(read_cost("/p2p/tx", MAX_SIGNERS * 96), 5.0, "and the same through the gossip door");
        assert_eq!(read_cost("/pending/sign", 768), 2.0);
        assert_eq!(read_cost("/head", 100_000), 1.0, "a read's body is not its price");
    }

    /// **A page of contracts costs what a page of members costs.** Both are
    /// up to `MAX_VIEW_ITEMS` rows, and priced at one token `/contracts` let a
    /// source drive thirty full pages a second where `/members` let it drive
    /// under four. A page is a page whichever listing it is, and either costs
    /// more than one read: at least the eight tokens the members page's
    /// max-flows bought.
    ///
    /// Mutation that bites: drop `"/contracts"` or `"/corridors"` from
    /// `read_cost`'s page arm; it falls back to one token.
    #[test]
    fn a_page_of_contracts_costs_what_a_page_of_members_costs() {
        assert_eq!(read_cost("/contracts", 0), read_cost("/members", 0));
        assert_eq!(read_cost("/contracts", 0), PAGE_COST);
        assert_eq!(read_cost("/corridors", 0), PAGE_COST, "the corridors are a page as well");
        assert_eq!(
            read_cost("/corridor/edet-b/sends", 0),
            PAGE_COST,
            "a page of a corridor's line asking nothing readable"
        );
        assert_eq!(read_cost("/corridor/edet-b/sends?from=0&limit=1024", 0), PAGE_COST, "the window is a listing");
        assert!(
            (read_cost("/corridor/edet-b/sends?from=7&limit=1", 0) - 1.0625).abs() < 1e-9,
            "a page of one row is about one read"
        );
        assert_eq!(read_cost("/corridor/edet-b/send/3", 0), 1.0, "one send is one read");
        assert_eq!(read_cost("/corridors/edet-b", 0), PAGE_COST, "one corridor's row is priced as the page");
        assert_eq!(read_cost("/corridor/edet-b/mirrors?from=0&limit=1024", 0), PAGE_COST, "the record's window too");
        assert!(
            (read_cost("/corridor/edet-b/mirrors?from=7&limit=1", 0) - 1.0625).abs() < 1e-9,
            "a page of the record of one number is about one read"
        );
        assert!(PAGE_COST >= MAX_COLD_CAPACITY_PER_READ as f64);
        assert!(read_cost("/contracts", 0) > read_cost("/params", 0), "a page is more than one read");
    }

    /// **A page is priced on the `limit` the extractor decodes.** An escaped
    /// spelling of a value is the same value, and a query the extractor
    /// refuses (a field twice) is priced as a listing, never as the first
    /// value found in its text.
    ///
    /// Mutation that bites: read the `limit` from the raw query text; an
    /// escaped 16 is priced as a listing, and a repeated field as its first.
    #[test]
    fn a_page_is_priced_on_the_limit_the_extractor_decodes() {
        let plain = read_cost("/corridor/edet-b/sends?from=0&limit=16", 0);
        assert!((plain - 2.0).abs() < 1e-9);
        assert_eq!(read_cost("/corridor/edet-b/sends?from=0&limit=%31%36", 0), plain, "escaped digits");
        assert_eq!(read_cost("/corridor/edet-b/mirrors?%66rom=0&%6Cimit=16", 0), plain, "escaped names");
        assert_eq!(
            read_cost("/corridor/edet-b/sends?from=0&limit=1&limit=1024", 0),
            PAGE_COST,
            "a field twice is refused by the extractor, priced as a listing"
        );
    }
}
