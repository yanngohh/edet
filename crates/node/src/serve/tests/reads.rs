//! Tests of the read surface: one set of reads over two transports, authenticated reads,
//! rate limiting and truncation, and the charge a signed read pays.

use crate::block::{dev_secret, pubkey_of};
use crate::serve::core::{source_key, Source, CLAIM_ALLOWANCE_CAPACITY};
use crate::serve::{dev_genesis, Read};

use super::{free_listener, now_secs, solo_cfg, start_on, start_solo, viewer_headers};

// --- one read surface, two transports ---------------------------------------

/// `serve::Read` names the reads the embedded (Tauri IPC) client makes, and
/// its `path()` is what an IPC viewer credential is signed over. That is only
/// sound while those paths are the ones this node actually serves: a
/// credential signed over `/member/3` authenticates a read of `/member/3`,
/// and if the IPC side ever named it something else the two transports would
/// have quietly grown separate credential namespaces — with the IPC one
/// verifying against a path no route matches, i.e. authenticating nothing.
///
/// Asserted by asking the router, not by comparing two lists of strings.
#[tokio::test]
async fn every_read_path_names_a_route_this_node_serves() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();

    let reads = [
        Read::Network,
        Read::Members,
        Read::Member(0),
        Read::Contracts,
        Read::Params,
        Read::Proposals,
        Read::Pending(0),
        Read::PendingByKey("00".repeat(32)),
        Read::Whois("00".repeat(32)),
        Read::TxOutcome("00".repeat(32)),
    ];
    for read in reads {
        let path = read.path();
        let r = client.get(format!("http://127.0.0.1:{port}{path}")).send().await.expect("get");
        assert_ne!(r.status(), reqwest::StatusCode::NOT_FOUND, "{path} is not a route this node serves");
        assert_ne!(r.status(), reqwest::StatusCode::METHOD_NOT_ALLOWED, "{path} is not served as a GET");
    }
}

// --- authenticated reads ----------------------------------------------------

/// Authenticated reads, step 1 (the paper's §Implementation
/// a validly signed header set resolves; an absent header set
/// still reads fine (anonymous, unchanged from today); a claimed-but-invalid
/// one (bad sig / unknown member / stale timestamp) is a hard 401 — none of
/// this changes what `/members` returns (that's step 2), only whether the
/// request is accepted at all.
#[tokio::test]
async fn signed_header_reads_are_resolved_or_rejected_by_validity() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();
    let ts = now_secs();
    let url = format!("http://127.0.0.1:{port}/members");

    let signed_get = |headers: Vec<(&'static str, String)>| {
        let mut req = client.get(&url);
        for (k, v) in headers {
            req = req.header(k, v);
        }
        req
    };

    // No viewer headers at all: today's anonymous read, unchanged.
    let r = client.get(&url).send().await.expect("get");
    assert_eq!(r.status(), reqwest::StatusCode::OK, "an anonymous read must keep working exactly as before");

    // A validly signed request (member 0's dev secret) resolves.
    let r = signed_get(viewer_headers(0, 0, "GET", "/members", ts))
        .send()
        .await
        .expect("get");
    assert_eq!(r.status(), reqwest::StatusCode::OK, "a validly signed viewer read must be accepted");

    // Bad signature: signed by member 1's key but CLAIMED as member 0.
    let r = signed_get(viewer_headers(0, 1, "GET", "/members", ts))
        .send()
        .await
        .expect("get");
    assert_eq!(r.status(), reqwest::StatusCode::UNAUTHORIZED, "a signature by the wrong key must be rejected");

    // Unknown member id (99 was never admitted).
    let r = signed_get(viewer_headers(99, 0, "GET", "/members", ts))
        .send()
        .await
        .expect("get");
    assert_eq!(r.status(), reqwest::StatusCode::UNAUTHORIZED, "an unknown member id must be rejected");

    // Stale timestamp: signed a long time ago.
    let r = signed_get(viewer_headers(0, 0, "GET", "/members", ts.saturating_sub(3600)))
        .send()
        .await
        .expect("get");
    assert_eq!(r.status(), reqwest::StatusCode::UNAUTHORIZED, "a stale timestamp must be rejected");

    // A signature over a different path must not authenticate this one
    // (the path is inside the signed payload — a captured `/member/3` auth
    // must not replay against `/members`).
    let r = signed_get(viewer_headers(0, 0, "GET", "/member/3", ts))
        .send()
        .await
        .expect("get");
    assert_eq!(r.status(), reqwest::StatusCode::UNAUTHORIZED, "a signature over a different path must not verify here");
}

/// **There is no bearer credential.** A token minted from one signature is a
/// credential anybody on the path can replay for its whole lifetime, so every
/// read signs its own: `/session` is not served, and an `Authorization`
/// header names nobody — the read it rides on is answered as anonymous.
///
/// Mutation that bites: serve `/session` again, or resolve a bearer token in
/// `Viewer`; the mint answers, or the `whois` below names member 0.
#[tokio::test]
async fn a_read_is_authenticated_by_its_own_signature_and_nothing_else() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();
    let ts = now_secs();

    let mut req = client.post(format!("http://127.0.0.1:{port}/session"));
    for (k, v) in viewer_headers(0, 0, "POST", "/session", ts) {
        req = req.header(k, v);
    }
    let r = req.send().await.expect("post");
    assert_eq!(r.status(), reqwest::StatusCode::NOT_FOUND, "no route mints a token");

    let key0 = crate::block::hex32(&pubkey_of(&dev_secret(0)));
    let r = client
        .get(format!("http://127.0.0.1:{port}/whois/{key0}"))
        .header("authorization", "Bearer 00000000000000000000000000000000")
        .send()
        .await
        .expect("get");
    assert_eq!(r.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = r.json().await.expect("json");
    assert!(
        body.get("error").is_none() && body["member"].is_null(),
        "a bearer header is no credential: the lookup is anonymous, answered as for a key nobody holds ({body})"
    );
}

// --- read-surface rate limiting and view truncation --------------------

/// A genesis of `n` members with no relation to the dev-secret convention —
/// enough to exercise `/members`' truncation without the u8 ceiling
/// `dev_genesis`'s `members: u8` parameter would impose. No transaction ever
/// signs against these members, so the fake key/attestation bytes never need
/// to be real Ed25519 material.
fn many_members_genesis(n: u32) -> edet_state::State {
    let mut st = edet_state::State::default();
    for i in 0..n {
        let mut key = [0u8; 32];
        key[..4].copy_from_slice(&i.to_le_bytes());
        let mut attestation = [0u8; 32];
        attestation[4..8].copy_from_slice(&i.to_le_bytes());
        let _ = st.add_seed_member(vec![key], 25_000.0);
    }
    st
}

#[tokio::test]
async fn read_burst_past_capacity_gets_429_but_a_different_source_ip_still_succeeds() {
    use std::net::{IpAddr, Ipv4Addr};

    let (node, port) = start_solo(dev_genesis(5)).await;
    // A page costs eight tokens and the bucket refills thirty a second, so a
    // box slower than four pages a second would never see the 429.
    node.lock().freeze_limiters();

    // Two clients, bound to two distinct loopback source addresses (the
    // whole 127.0.0.0/8 block is loopback on Linux) — this is what makes
    // `ConnectInfo` see them as different callers, the same mechanism
    // `read_rate_limit` keys on.
    let client_a = reqwest::Client::builder()
        .local_address(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)))
        .build()
        .expect("client a");
    let client_b = reqwest::Client::builder()
        .local_address(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2)))
        .build()
        .expect("client b");

    // Burst well past READ_BUCKET_CAPACITY (120) from client A alone.
    let mut saw_429 = false;
    for _ in 0..150 {
        let r = client_a
            .get(format!("http://127.0.0.1:{port}/members"))
            .send()
            .await
            .expect("get");
        if r.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            saw_429 = true;
            break;
        }
    }
    assert!(saw_429, "a burst past READ_BUCKET_CAPACITY on /members must eventually be throttled");

    // Client B, a different source IP, has its own unspent bucket and is
    // unaffected by A's burst.
    let r = client_b
        .get(format!("http://127.0.0.1:{port}/members"))
        .send()
        .await
        .expect("get");
    assert_eq!(
        r.status(),
        reqwest::StatusCode::OK,
        "a different source IP must not be throttled by another IP's burst"
    );
}

// --- a signed read is charged to the member, an anonymous one to its address --

/// A signed GET of `path`, claimed as founder `member` and signed with
/// `secret`'s key (the same one for an honest credential, another for a forged
/// one), from the loopback source every client of these probes shares.
async fn signed_read(client: &reqwest::Client, port: u16, member: u64, secret: u8, path: &str) -> reqwest::StatusCode {
    let mut req = client.get(format!("http://127.0.0.1:{port}{path}"));
    for (k, v) in viewer_headers(member, secret, "GET", path, now_secs()) {
        req = req.header(k, v);
    }
    req.send().await.expect("get").status()
}

/// An anonymous GET of `path`.
async fn anonymous_read(client: &reqwest::Client, port: u16, path: &str) -> reqwest::StatusCode {
    client
        .get(format!("http://127.0.0.1:{port}{path}"))
        .send()
        .await
        .expect("get")
        .status()
}

/// The source every probe below reads from: the loopback address.
fn loopback() -> Source {
    source_key(std::net::IpAddr::from([127, 0, 0, 1]), 64)
}

/// **Two members behind one address each read their own full budget.** A
/// signed read is the member's, whichever address it comes from, and the
/// address's bucket is spent by what nobody signed: so members behind one
/// carrier's NAT are not one party. Each is refused at its own bucket's end
/// and no sooner, and the address, which neither of them touched, still reads.
///
/// Mutation that bites: charge a verified credential to the source (drop the
/// member arm of `read_rate_limit`); the second member's first read is a 429.
#[tokio::test]
async fn two_members_behind_one_address_each_read_their_full_budget() {
    let (node, port) = start_solo(dev_genesis(5)).await;
    node.lock().freeze_limiters();
    let client = reqwest::Client::new();
    let capacity = crate::serve::core::READ_BUCKET_CAPACITY as usize;
    for member in [0u64, 1] {
        for n in 0..capacity {
            let status = signed_read(&client, port, member, member as u8, "/params").await;
            assert_eq!(status, reqwest::StatusCode::OK, "member {member}'s read {n} of {capacity}");
        }
    }
    for member in [0u64, 1] {
        assert_eq!(
            signed_read(&client, port, member, member as u8, "/params").await,
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            "member {member} has spent its own"
        );
    }
    assert_eq!(
        anonymous_read(&client, port, "/params").await,
        reqwest::StatusCode::OK,
        "and the address, which neither spent, still reads"
    );
    let core = node.lock();
    assert!(core.member_read_tokens(0).is_some_and(|t| t < 1.0), "member 0's bucket is where it was spent");
    assert!(core.member_read_tokens(1).is_some_and(|t| t < 1.0), "and member 1's");
}

/// **An anonymous flood from an address leaves the members behind it their
/// budgets.** The address is spent by traffic nobody signed and refuses the
/// next anonymous read; the credentials of two members behind it are still
/// checked (out of the allowance of failed claims, which a credential that
/// verifies leaves whole) and each reads its full bucket, not a token of
/// which the flood took.
///
/// Mutation that bites: gate a signed read on the source's read tokens (drop
/// the allowance); the first signed read after the flood is a 429.
#[tokio::test]
async fn an_anonymous_flood_from_an_address_leaves_the_members_behind_it_their_budgets() {
    let (node, port) = start_solo(dev_genesis(5)).await;
    node.lock().freeze_limiters();
    let client = reqwest::Client::new();
    let capacity = crate::serve::core::READ_BUCKET_CAPACITY;
    assert!(node.lock().reads.allow_read_cost(&loopback(), capacity), "the flood spends the address");
    assert_eq!(anonymous_read(&client, port, "/params").await, reqwest::StatusCode::TOO_MANY_REQUESTS);
    for member in [0u64, 1] {
        for n in 0..capacity as usize {
            let status = signed_read(&client, port, member, member as u8, "/params").await;
            assert_eq!(status, reqwest::StatusCode::OK, "member {member}'s read {n} behind a spent address");
        }
    }
    assert_eq!(
        node.lock().reads.claims_verified(),
        2 * capacity as u64,
        "every one of them was checked, and none was charged to the address"
    );
    assert_eq!(anonymous_read(&client, port, "/params").await, reqwest::StatusCode::TOO_MANY_REQUESTS);
}

/// **A credential that does not verify is the address's.** Forged
/// credentials claiming a member are charged to the source they came from,
/// each as the read it is, and never to the member they name: a stranger at
/// the member's address (or anywhere) cannot spend its budget by naming it.
/// The member keeps its whole bucket, and the address is as spent as the
/// forgeries made it.
///
/// Mutation that bites: charge a credential to the member it NAMES before its
/// signature is checked; the member's bucket is where the forgeries left it.
#[tokio::test]
async fn forged_credentials_are_charged_to_the_address_and_never_to_the_member_they_name() {
    let (node, port) = start_solo(dev_genesis(5)).await;
    node.lock().freeze_limiters();
    let client = reqwest::Client::new();
    let capacity = crate::serve::core::READ_BUCKET_CAPACITY;
    let forged = 10usize;
    for n in 0..forged {
        // Member 0 claimed, member 1's key signing.
        let status = signed_read(&client, port, 0, 1, "/params").await;
        assert_eq!(status, reqwest::StatusCode::UNAUTHORIZED, "forgery {n}");
    }
    assert_eq!(node.lock().member_read_tokens(0), None, "the member they name was never charged");
    let left = capacity - forged as f64;
    assert!(node.lock().reads.allow_read_cost(&loopback(), left), "the address paid for them and holds the rest");
    assert!(!node.lock().reads.allow_read_cost(&loopback(), 0.5), "and nothing is left of it");
}

/// **A credential already spent is the address's, not the member's.** The same
/// signed read presented twice is a replay on its second presentation, charged
/// to the source that presented it: the member it names paid for the first and
/// is charged nothing for the second, so whoever holds a copy of a credential
/// off the wire cannot spend its member's bucket by presenting it again.
///
/// Mutation that bites: drop the `seen.holds` screen from `bill_signed_read`
/// and the refund after a spend that fails; the member's bucket is charged for
/// the replay too.
#[tokio::test]
async fn a_replayed_credential_is_charged_to_the_address_not_the_member() {
    let (node, port) = start_solo(dev_genesis(5)).await;
    node.lock().freeze_limiters();
    let client = reqwest::Client::new();
    let capacity = crate::serve::core::READ_BUCKET_CAPACITY;
    let headers = viewer_headers(0, 0, "GET", "/params", now_secs());
    let read = || {
        let mut req = client.get(format!("http://127.0.0.1:{port}/params"));
        for (k, v) in &headers {
            req = req.header(*k, v.clone());
        }
        req.send()
    };
    assert_eq!(read().await.expect("read").status(), reqwest::StatusCode::OK);
    assert_eq!(read().await.expect("read").status(), reqwest::StatusCode::UNAUTHORIZED, "spent");
    assert_eq!(node.lock().member_read_tokens(0), Some(capacity - 1.0), "the member paid for one read");
    assert!(
        node.lock().reads.allow_read_cost(&loopback(), capacity - 1.0),
        "and the address paid for the replay, one token"
    );
    assert!(!node.lock().reads.allow_read_cost(&loopback(), 0.5));
}

/// **A source forces a few signature checks and no more, whatever it names.**
/// With its read budget spent, a source's forged credentials are checked only
/// as many times as the allowance of failed claims holds and then refused
/// unchecked (`ReadSide::claim_gate`): the curve work stays bounded per
/// address. The flood holds off the members behind that address while it
/// lasts (the named cost of an allowance a forger can spend) and lifts with
/// the refill.
///
/// Mutation that bites: check every credential whatever the source holds (the
/// gate always open); every forgery is checked.
#[tokio::test]
async fn forged_credentials_from_a_spent_address_are_refused_unchecked_past_a_few() {
    let (node, port) = start_solo(dev_genesis(5)).await;
    node.lock().freeze_limiters();
    let client = reqwest::Client::new();
    assert!(node
        .reads
        .allow_read_cost(&loopback(), crate::serve::core::READ_BUCKET_CAPACITY));
    let allowance = CLAIM_ALLOWANCE_CAPACITY as u64;
    let forged = 5 * allowance;
    for n in 0..forged {
        let status = signed_read(&client, port, 0, 1, "/params").await;
        assert_eq!(status, reqwest::StatusCode::TOO_MANY_REQUESTS, "forgery {n} from a spent address");
    }
    assert_eq!(
        node.lock().reads.claims_verified(),
        allowance,
        "{forged} forged credentials were checked only as many times as the allowance holds"
    );
    assert_eq!(
        signed_read(&client, port, 0, 0, "/params").await,
        reqwest::StatusCode::TOO_MANY_REQUESTS,
        "the flood holds the member behind that address off while it lasts"
    );
    node.lock().limiters_an_hour_on();
    assert_eq!(
        signed_read(&client, port, 0, 0, "/params").await,
        reqwest::StatusCode::OK,
        "an hour on, the member reads"
    );
}

/// **One member cannot spend another's budget.** A member that empties its own
/// bucket is refused and its neighbour is not, and a credential naming the
/// neighbour that the member signs with its own key is a forgery, charged to
/// the address: the neighbour's bucket holds every token it had.
///
/// Mutation that bites: key the member bucket on the credential's claim rather
/// than on the member it admits (or on nothing); the neighbour reads fewer.
#[tokio::test]
async fn one_member_cannot_spend_another_members_budget() {
    let (node, port) = start_solo(dev_genesis(5)).await;
    node.lock().freeze_limiters();
    let client = reqwest::Client::new();
    let capacity = crate::serve::core::READ_BUCKET_CAPACITY as usize;
    for n in 0..capacity {
        assert_eq!(signed_read(&client, port, 0, 0, "/params").await, reqwest::StatusCode::OK, "read {n}");
    }
    assert_eq!(signed_read(&client, port, 0, 0, "/params").await, reqwest::StatusCode::TOO_MANY_REQUESTS);
    // Member 1 claimed, member 0's key signing: not member 1's, not member 0's.
    assert_eq!(signed_read(&client, port, 1, 0, "/params").await, reqwest::StatusCode::UNAUTHORIZED);
    assert_eq!(node.lock().member_read_tokens(1), None, "member 1 was charged nothing");
    for n in 0..capacity {
        assert_eq!(
            signed_read(&client, port, 1, 1, "/params").await,
            reqwest::StatusCode::OK,
            "member 1's read {n}, though member 0 is spent"
        );
    }
}

/// **An IPv6 reader spends its prefix's budget, whichever address it reads
/// from.** Behind a proxy that forwards the client's address, one source
/// spends its read bucket far below zero — two bodies at the transport cap on
/// `/tx`, each priced by its bytes — and another address of the same /64 is
/// then refused, as is the IPv4-mapped form of a spent IPv4 source; the next
/// /64 and the next IPv4 address are served. Keyed on the whole address, a /64
/// was 2^64 fresh buckets and the only bound on anonymous full-page reads was
/// off.
///
/// Mutation that bites: key an IPv6 address on all sixteen octets in
/// `core::source_key`; the second address of the /64 is answered 200.
#[tokio::test]
async fn an_ipv6_reader_spends_its_prefixs_budget_whichever_address_it_reads_from() {
    let (listener, port) = free_listener();
    let mut config = solo_cfg(port);
    config.trust_forwarded_for = true;
    let node = start_on(listener, config, dev_genesis(5)).await;
    node.lock().freeze_limiters();
    let client = reqwest::Client::new();
    // About eighty tokens a post, so two take a fresh bucket of 120 near −40,
    // below the one token a read needs on a clock that does not move.
    let junk = vec![b'x'; 60 * 1024];
    let spend = |source: &'static str| {
        let (client, junk) = (client.clone(), junk.clone());
        async move {
            for _ in 0..2 {
                let res = client
                    .post(format!("http://127.0.0.1:{port}/tx"))
                    .header("x-forwarded-for", source)
                    .header("content-type", "application/json")
                    .body(junk.clone())
                    .send()
                    .await
                    .expect("post");
                assert_ne!(res.status(), reqwest::StatusCode::TOO_MANY_REQUESTS, "{source} is still in budget");
            }
        }
    };
    let read = |source: &'static str| {
        let client = client.clone();
        async move {
            client
                .get(format!("http://127.0.0.1:{port}/params"))
                .header("x-forwarded-for", source)
                .send()
                .await
                .expect("get")
                .status()
        }
    };

    spend("2001:db8:a:b::1").await;
    assert_eq!(
        read("2001:db8:a:b:dead:beef:0:1").await,
        reqwest::StatusCode::TOO_MANY_REQUESTS,
        "another address of the same /64 spends the same bucket"
    );
    assert_eq!(read("2001:db8:a:c::1").await, reqwest::StatusCode::OK, "the next /64 is another source");

    spend("10.9.8.7").await;
    assert_eq!(
        read("::ffff:10.9.8.7").await,
        reqwest::StatusCode::TOO_MANY_REQUESTS,
        "the mapped form of an IPv4 address is that address"
    );
    assert_eq!(read("10.9.8.8").await, reqwest::StatusCode::OK, "and IPv4 stays one source an address");
}

/// **The /64s of one /48 share its budget, whichever of them reads, at the
/// factor the operator configured.** Behind a proxy that forwards the client's
/// address, each post comes from a /64 that has posted nothing, a body priced
/// at 81 tokens against a fresh budget of its own, and the /48 holding them
/// all, at a coarse factor of 8 (`Config::ipv6_coarse_factor`, eight /64s'
/// worth, 960), admits the twelfth and refuses the thirteenth and every one
/// after; a /64 of the next /48 is served.
///
/// Mutation that bites: pass `None` for the coarse key in
/// `ReadSide::allow_read_cost`, or build the node without
/// `with_ipv6_coarse_factor` (the default 32 admits 48); the twentieth /64 is
/// still served.
#[tokio::test]
async fn the_64s_of_one_48_share_its_budget_whichever_of_them_reads() {
    let (listener, port) = free_listener();
    let mut config = solo_cfg(port);
    config.trust_forwarded_for = true;
    config.ipv6_coarse_factor = 8;
    let node = start_on(listener, config, dev_genesis(5)).await;
    node.lock().freeze_limiters();
    let client = reqwest::Client::new();
    // 1 + 61,440 / 768 = 81 tokens (`http::read_cost`).
    let junk = vec![b'x'; 60 * 1024];
    let post = |source: String| {
        let (client, junk) = (client.clone(), junk.clone());
        async move {
            client
                .post(format!("http://127.0.0.1:{port}/tx"))
                .header("x-forwarded-for", source)
                .header("content-type", "application/json")
                .body(junk)
                .send()
                .await
                .expect("post")
                .status()
        }
    };
    let mut statuses = Vec::new();
    for n in 1..=20u32 {
        statuses.push(post(format!("2001:db8:9:{n:x}::1")).await.as_u16());
    }
    let refused = statuses.iter().position(|&s| s == 429).expect("a /64 of a dry /48 is refused");
    assert_eq!(refused, 12, "960 tokens at 81 a post admit twelve: {statuses:?}");
    assert!(statuses[refused..].iter().all(|&s| s == 429), "and refuse every /64 after: {statuses:?}");
    assert_ne!(
        post("2001:db8:a:1::1".into()).await,
        reqwest::StatusCode::TOO_MANY_REQUESTS,
        "the next /48 is another party"
    );
}

#[tokio::test]
async fn health_is_never_rate_limited() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();

    // Well past READ_BUCKET_CAPACITY: every single call must still be OK.
    for _ in 0..150 {
        let r = client.get(format!("http://127.0.0.1:{port}/health")).send().await.expect("get");
        assert_eq!(r.status(), reqwest::StatusCode::OK, "/health must never be rate-limited, even under a flood");
    }
}

#[tokio::test]
async fn members_view_truncates_at_max_view_items_with_total_and_flag() {
    let n = (crate::serve::views::MAX_VIEW_ITEMS + 50) as u32;
    let (_node, port) = start_solo(many_members_genesis(n)).await;
    let client = reqwest::Client::new();

    let r: serde_json::Value = client
        .get(format!("http://127.0.0.1:{port}/members"))
        .send()
        .await
        .expect("get")
        .json()
        .await
        .expect("json");
    assert!(r.is_object(), "a truncated response becomes an object carrying the array, not a bare array");
    let arr = r["members"].as_array().expect("members array present under the object");
    assert_eq!(arr.len(), crate::serve::views::MAX_VIEW_ITEMS, "must cap at exactly MAX_VIEW_ITEMS entries");
    assert_eq!(r["truncated"], true);
    assert_eq!(r["total"].as_u64(), Some(n as u64), "total must report the FULL member count, not the capped one");
}

#[tokio::test]
async fn members_view_stays_a_bare_untruncated_array_under_the_cap() {
    // Today's shape (a bare JSON array, no sibling fields) must be
    // byte-for-byte unchanged for any community under MAX_VIEW_ITEMS.
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();

    let r: serde_json::Value = client
        .get(format!("http://127.0.0.1:{port}/members"))
        .send()
        .await
        .expect("get")
        .json()
        .await
        .expect("json");
    assert!(r.is_array(), "under the cap, /members must stay a bare array exactly as before");
    assert_eq!(r.as_array().unwrap().len(), 5);
}

/// **A listing is walkable, and the walk is exact.** 1,200 members over three
/// pages: every id exactly once, in order, and the last page says there is no
/// next.
///
/// Mutation that bites: make `Page::range` start at `Included(after)` instead
/// of `Excluded(after)`. Every page then repeats its predecessor's last row and
/// the union has duplicates — the defect an offset walk has structurally, and
/// the reason the cursor is an id rather than a count.
#[tokio::test]
async fn members_view_pages_past_the_cap_with_a_cursor() {
    let cap = crate::serve::views::MAX_VIEW_ITEMS;
    let n = (cap * 2 + 200) as u32;
    let (_node, port) = start_solo(many_members_genesis(n)).await;
    let client = reqwest::Client::new();

    let mut seen: Vec<u64> = Vec::new();
    let mut after: Option<u64> = None;
    let mut pages = 0;
    loop {
        let url = match after {
            None => format!("http://127.0.0.1:{port}/members?limit={cap}"),
            Some(a) => format!("http://127.0.0.1:{port}/members?after={a}&limit={cap}"),
        };
        let r: serde_json::Value = client.get(url).send().await.expect("get").json().await.expect("json");
        let rows = r["members"].as_array().expect("a paged listing carries the envelope").clone();
        assert_eq!(r["total"].as_u64(), Some(n as u64), "total is the whole set, never the page");
        seen.extend(rows.iter().map(|m| m["id"].as_u64().expect("id")));
        pages += 1;
        match r.get("next").and_then(|v| v.as_u64()) {
            Some(next) => {
                assert_eq!(rows.len(), cap, "only the last page may be short");
                assert_eq!(Some(next), rows.last().and_then(|m| m["id"].as_u64()), "next is the last id SERVED");
                after = Some(next);
            }
            None => {
                assert_eq!(rows.len(), 200, "the last page holds the remainder");
                break;
            }
        }
        assert!(pages < 10, "the walk must terminate");
    }
    assert_eq!(pages, 3);
    let mut expected: Vec<u64> = (0..n as u64).collect();
    expected.sort_unstable();
    assert_eq!(seen, expected, "the union of the pages is every id exactly once, in order");
}

/// A cursor past the last row is not an error: it is an empty page, which is
/// what a client polling for new rows sends.
#[tokio::test]
async fn a_cursor_past_the_end_serves_an_empty_page() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();
    let r: serde_json::Value = client
        .get(format!("http://127.0.0.1:{port}/members?after=9999"))
        .send()
        .await
        .expect("get")
        .json()
        .await
        .expect("json");
    assert_eq!(r["members"].as_array().map(Vec::len), Some(0));
    assert!(r.get("next").is_none(), "an empty page has no next");
    assert_eq!(r["total"].as_u64(), Some(5), "total still reports the whole set");
}

/// The cap is the node's, not the caller's: `?limit=10000` serves
/// `MAX_VIEW_ITEMS`, because the price of this endpoint is set against that
/// number.
#[tokio::test]
async fn a_limit_above_the_cap_is_clamped() {
    let cap = crate::serve::views::MAX_VIEW_ITEMS;
    let (_node, port) = start_solo(many_members_genesis((cap + 50) as u32)).await;
    let client = reqwest::Client::new();
    let r: serde_json::Value = client
        .get(format!("http://127.0.0.1:{port}/members?limit=10000"))
        .send()
        .await
        .expect("get")
        .json()
        .await
        .expect("json");
    assert_eq!(r["members"].as_array().map(Vec::len), Some(cap));
    assert_eq!(r["next"].as_u64(), Some(cap as u64 - 1));
}

/// The same envelope on the other listing, so a client walks both the same
/// way.
#[tokio::test]
async fn contracts_view_pages_with_a_cursor() {
    let (_node, port) = start_solo(contracts_genesis(7)).await;
    let client = reqwest::Client::new();

    let first: serde_json::Value = client
        .get(format!("http://127.0.0.1:{port}/contracts?limit=3"))
        .send()
        .await
        .expect("get")
        .json()
        .await
        .expect("json");
    let ids: Vec<u64> = first["contracts"]
        .as_array()
        .expect("envelope")
        .iter()
        .map(|c| c["id"].as_u64().unwrap())
        .collect();
    assert_eq!(ids, vec![0, 1, 2]);
    assert_eq!(first["next"].as_u64(), Some(2));
    assert_eq!(first["total"].as_u64(), Some(7));

    let last: serde_json::Value = client
        .get(format!("http://127.0.0.1:{port}/contracts?after=5&limit=3"))
        .send()
        .await
        .expect("get")
        .json()
        .await
        .expect("json");
    let ids: Vec<u64> = last["contracts"]
        .as_array()
        .expect("envelope")
        .iter()
        .map(|c| c["id"].as_u64().unwrap())
        .collect();
    assert_eq!(ids, vec![6]);
    assert!(last.get("next").is_none(), "the last page says so");
}

/// A community of `n` obligations between two founders, for the listing
/// probes. Booked straight onto the state: what these measure is the VIEW.
fn contracts_genesis(n: u64) -> edet_state::State {
    let mut st = edet_state::State::default();
    let a = st.add_seed_member(vec![[1u8; 32]], 25_000.0).expect("seed_member");
    let b = st.add_seed_member(vec![[2u8; 32]], 25_000.0).expect("seed_member");
    for i in 0..n {
        st.contracts.insert(
            i,
            edet_state::types::Contract {
                id: i,
                debtor: b,
                creditor: a,
                outstanding: 1_000,
                original: 1_000,
                maturity_epoch: 100,
                status: edet_state::types::ContractStatus::Active,
                created_epoch: 0,
                accepted_epoch: 0,
                covered: false,
                uncovered: 1_000,
                held: Default::default(),
                pooled: 0,
                sources: Vec::new(),
                arb: None,
                arb_attestations: Default::default(),
                arb_awarded: false,
                arb_award: 0,
                guarantor: None,
                owed: edet_state::types::Owed::Creditor,
                lent: 0,
                send: None,
            },
        );
    }
    st.next_contract = n;
    st
}
