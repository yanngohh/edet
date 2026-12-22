//! Tests of the attacks the read surface has to refuse.

use ed25519_dalek::SigningKey;

use edet_state::tx::Tx;
use edet_state::types::Party;

use crate::block::{dev_secret, pubkey_of, sign_tx, SignedTx, DEV_CHAIN_ID};
use crate::serve::core::{DRY_RUN_BUCKET_CAPACITY, MAX_COLD_CAPACITY_PER_READ, READ_BUCKET_CAPACITY};
use crate::serve::driver::submit;
use crate::serve::http::MAX_SIGNERS;
use crate::serve::refusal::ET_ING_TOO_LARGE;
use crate::serve::sealed::open_with;
use crate::serve::views::MAX_VIEW_ITEMS;
use crate::serve::{build, dev_genesis, DEV_SEED};

use super::{
    free_listener, get_json, health_from_outside, next_nonce, now_secs, opened, post_json, post_raw, signed_check,
    solo_cfg, start_on, start_solo, submit_tx, viewer_headers, viewer_headers_over, within, TEST_NOT_AFTER_EPOCH,
};

// --- attacks the read surface has to refuse ---------------------------------
//
// Each test below is an attack the read surface once answered, and must
// refuse.

/// `/tx/check` dry-runs `apply` against real state, and a refusal code is a
/// function of the named parties' private positions — the bond gate bills the
/// first signer who can pay — so to an anonymous caller the reply code is a
/// probe of whoever the draft names, repeatable at will. The bond quote is
/// genuinely public and still returned; the outcome needs a party, and it is
/// computed only as the signers who signed (`views::counted_signers`).
#[tokio::test]
async fn tx_check_does_not_disclose_an_outcome_to_an_anonymous_caller() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();

    let tx = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 1_000_000.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let stx = SignedTx {
        tx,
        nonce: next_nonce(),
        not_after_epoch: TEST_NOT_AFTER_EPOCH,
        signers: vec![pubkey_of(&dev_secret(0)), pubkey_of(&dev_secret(1))],
        signatures: vec![],
    };
    let anon = post_json(&client, port, "/tx/check", &serde_json::to_value(&stx).expect("encode")).await;
    assert!(anon.get("ok").is_none(), "no verdict for an anonymous caller: {anon}");
    assert!(anon.get("code").is_none(), "and no rejection code — that IS the oracle: {anon}");
    assert!(anon["bond"]["amount"].as_f64().is_some(), "the bond quote stays public");

    // A party pre-flighting its own draft is unaffected — the whole purpose.
    let party = opened(signed_check(&client, port, &stx).await, &dev_secret(0)).await;
    assert!(party.get("ok").is_some(), "a party still gets its verdict: {party}");
}

/// **A crank's refusal reads nothing the caller may not see.** Member 4,
/// seated, no validator and nobody's guardian, asks about member 3, whose
/// guardians are 1 and 2, and member 2, who has none. A dry run of the
/// finalize crank under its own credential, its key listed in the envelope,
/// is answered the public bond quote alone for both: a crank requires nobody's
/// signature, so its outcome is a validator's to read (a validator is still
/// told it). Posted to `/tx` with no signer and committed, both are refused
/// with the one code `ET-ROT-004`, which `/tx/outcome` answers anybody.
///
/// Mutations that bite: count a key listed in the envelope as a party again
/// (`check_tx_begin`), and member 4 is told the dry run's code; answer a
/// member with no guardians first in `apply::rotate_finalize`, and the two
/// committed refusals differ.
#[tokio::test]
async fn a_cranks_refusal_reads_nothing_the_caller_may_not_see() {
    let mut st = dev_genesis(2);
    for i in 2..5u8 {
        st.add_seed_member(vec![pubkey_of(&dev_secret(i))], DEV_SEED)
            .expect("a member who validates nothing");
    }
    let guardians = Tx::RegisterGuardians { member: 3, guardians: vec![1, 2], threshold: 2, veto_window_epochs: 30 };
    edet_state::apply(&mut st, guardians, [3; 32], TEST_NOT_AFTER_EPOCH, &[pubkey_of(&dev_secret(3))], 0)
        .expect("member 3 names its guardians");
    assert!(!st.validators.contains_key(&4) && st.members[&2].guardian.is_none(), "the fixture");
    let (node, port) = start_solo(st).await;
    let client = reqwest::Client::new();

    let check_as = |viewer: u8, member: u64| {
        let client = client.clone();
        async move {
            let stx = SignedTx {
                tx: Tx::RotateFinalize { member },
                nonce: next_nonce(),
                not_after_epoch: TEST_NOT_AFTER_EPOCH,
                signers: vec![pubkey_of(&dev_secret(viewer))],
                signatures: vec![],
            };
            let body = serde_json::to_vec(&stx).expect("json");
            let headers = viewer_headers_over(u64::from(viewer), viewer, "POST", "/tx/check", &body, now_secs());
            opened(post_raw(&client, port, "/tx/check", &body, false, headers).await, &dev_secret(viewer)).await
        }
    };
    for member in [3, 2] {
        let answer = check_as(4, member).await;
        assert!(answer.get("ok").is_none() && answer.get("code").is_none(), "member {member}: {answer}");
        assert!(answer["bond"]["amount"].as_f64().is_some(), "the bond quote stays public: {answer}");
    }
    let validator = check_as(0, 2).await;
    assert!(validator.get("code").is_some(), "a validator is told the outcome: {validator}");

    let mut hashes = Vec::new();
    for member in [3, 2] {
        let stx = SignedTx {
            tx: Tx::RotateFinalize { member },
            nonce: next_nonce(),
            not_after_epoch: TEST_NOT_AFTER_EPOCH,
            signers: vec![],
            signatures: vec![],
        };
        let queued = submit_tx(&client, port, &stx).await;
        assert_eq!(queued["queued"], true, "a crank is anybody's: {queued}");
        hashes.push(queued["hash"].as_str().expect("its hash").to_string());
    }
    {
        let mut core = node.lock();
        let txs: Vec<SignedTx> = core.mempool.iter().map(|(tx, _)| tx.clone()).collect();
        assert_eq!(txs.len(), 2, "both cranks queued");
        let block =
            crate::block::Block { height: core.head() + 1, time_secs: 1, app_hash: core.replica.app_hash(), txs };
        core.commit_decided(&block, b"certificate").expect("commit the block");
    }
    for hash in hashes {
        let outcome = get_json(&client, port, &format!("/tx/outcome/{hash}")).await;
        assert_eq!(
            (outcome["status"].as_str(), outcome["code"].as_str()),
            (Some("rejected"), Some(edet_state::errors::ET_ROT_NOT_DUE)),
            "{outcome}"
        );
    }
}

/// **What became of a transaction is told to the ones who signed it, to a
/// validator, and to nobody else.** The hash is in the request line, which a
/// hop on plain HTTP reads whatever the credential seals, and the answer is the
/// ledger's own code (a capacity refusal of a purchase says what its buyer
/// could not cover), so an anonymous poll of a hash it read off the wire told
/// the hop what the member's sealed poll hid. Members 0 and 1 sign a purchase
/// that commits and one the ledger refuses at commit; member 2 validates and
/// signed nothing; member 3 is a member and nothing else. Before the commit and
/// after it, by the hash `/tx` handed back and by the digest the signers
/// signed, the signers and the validator are told and the anonymous caller and
/// member 3 are told what an unknown hash is told. A crank, which nobody
/// signs, is told to anybody (`a_cranks_refusal_reads_nothing_the_caller_may_not_see`).
///
/// Mutation that bites: answer every caller in `views::tx_outcome` (the
/// anonymous and member 3's answers below are the signers').
#[tokio::test]
async fn an_outcome_is_told_to_the_ones_who_signed_it_and_to_nobody_else() {
    let mut st = dev_genesis(3);
    for i in 3..5u8 {
        st.add_seed_member(vec![pubkey_of(&dev_secret(i))], DEV_SEED)
            .expect("a member who validates nothing");
    }
    assert!(st.validators.contains_key(&2) && !st.validators.contains_key(&3), "the fixture");
    let (node, port) = start_solo(st).await;
    node.lock().freeze_limiters();
    let client = reqwest::Client::new();
    let sale = |maturity_epochs: u64| {
        sign_tx(
            DEV_CHAIN_ID,
            Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Member(0),
                amount: 30.0,
                maturity_epochs,
                arb: None,
                offline: None,
            },
            next_nonce(),
            TEST_NOT_AFTER_EPOCH,
            &[dev_secret(0), dev_secret(1)],
        )
        .expect("sign")
    };
    // One the ledger takes, and one it refuses at commit (a term under the minimum).
    let (good, refused) = (sale(30), sale(1));
    for stx in [&good, &refused] {
        let queued = submit_tx(&client, port, stx).await;
        assert_eq!(queued["queued"], true, "{queued}");
    }

    // Who asks: nobody, or a member under its own credential.
    let asks = |who: Option<u8>, key: String| {
        let client = client.clone();
        async move {
            let path = format!("/tx/outcome/{key}");
            let mut req = client.get(format!("http://127.0.0.1:{port}{path}"));
            let Some(member) = who else {
                return get_json(&client, port, &path).await;
            };
            for (k, v) in viewer_headers(u64::from(member), member, "GET", &path, now_secs()) {
                req = req.header(k, v);
            }
            opened(req.send().await.expect("get"), &dev_secret(member)).await
        }
    };
    let hex = crate::block::hex32;
    let chain = DEV_CHAIN_ID;
    let keys = |stx: &SignedTx| [hex(&stx.hash().expect("hash")), hex(&stx.id(chain).expect("id"))];
    let told = |said: &serde_json::Value| said["status"].as_str().unwrap_or("?").to_string();

    // Queued: the hash `/tx` handed back is the only key the mempool holds.
    let hash = hex(&good.hash().expect("hash"));
    for (who, status) in
        [(None, "unknown"), (Some(3), "unknown"), (Some(0), "pending"), (Some(1), "pending"), (Some(2), "pending")]
    {
        assert_eq!(told(&asks(who, hash.clone()).await), status, "queued, asked by {who:?}");
    }

    {
        let mut core = node.lock();
        let txs: Vec<SignedTx> = core.mempool.iter().map(|(tx, _)| tx.clone()).collect();
        assert_eq!(txs.len(), 2, "both queued");
        let block =
            crate::block::Block { height: core.head() + 1, time_secs: 1, app_hash: core.replica.app_hash(), txs };
        core.commit_decided(&block, b"certificate").expect("commit the block");
    }

    for key in keys(&good) {
        for (who, status) in [
            (None, "unknown"),
            (Some(3), "unknown"),
            (Some(4), "unknown"),
            (Some(0), "ok"),
            (Some(1), "ok"),
            (Some(2), "ok"),
        ] {
            assert_eq!(told(&asks(who, key.clone()).await), status, "committed, {key}, asked by {who:?}");
        }
    }
    for key in keys(&refused) {
        let signer = asks(Some(0), key.clone()).await;
        assert_eq!(told(&signer), "rejected", "{signer}");
        assert!(signer["code"].is_string(), "the signer is told the code: {signer}");
        let validator = asks(Some(2), key.clone()).await;
        assert_eq!(validator, signer, "and so is a validator");
        for who in [None, Some(3)] {
            let stranger = asks(who, key.clone()).await;
            assert_eq!(stranger, serde_json::json!({ "status": "unknown" }), "a stranger is told nothing: {stranger}");
        }
    }
    let never = asks(Some(3), "00".repeat(32)).await;
    assert_eq!(
        never,
        asks(Some(3), hex(&good.hash().expect("hash"))).await,
        "a hash it holds reads as one it does not"
    );
}

/// **A party's dry runs are bounded per member, not per address.** Each one
/// copies the whole ledger under the node lock, so a party takes them from its
/// own bucket (`core::DRY_RUN_BUCKET_CAPACITY`): a burst past it answers 429,
/// and an anonymous caller, who never reaches the copy, is never counted
/// against it. Keyed on the viewer, so a key behind many addresses holds one
/// bucket and a wallet behind a shared address is not throttled by its
/// neighbours.
///
/// The node's limiters read a frozen clock (`NodeCore::freeze_limiters`): at
/// eight tokens a second, a burst a loaded box takes most of a second over
/// is handed back the four dry runs past capacity this asserts are refused.
///
/// Mutation that bites: key the bucket on the source address, or price the
/// copy on the read bucket instead; the burst below is answered in full, or
/// the anonymous caller is the one told to wait. Drop the freeze and sleep a
/// second before the last four; they are answered.
#[tokio::test]
async fn a_partys_dry_runs_are_bounded_per_member() {
    let (node, port) = start_solo(dev_genesis(5)).await;
    node.lock().freeze_limiters();
    let client = reqwest::Client::new();
    let stx = SignedTx {
        tx: Tx::MarkExpired { contract: 0 },
        nonce: next_nonce(),
        not_after_epoch: TEST_NOT_AFTER_EPOCH,
        signers: vec![pubkey_of(&dev_secret(0))],
        signatures: vec![],
    };
    let body = serde_json::to_value(&stx).expect("encode");
    let burst = DRY_RUN_BUCKET_CAPACITY as usize;
    let mut statuses = Vec::new();
    for _ in 0..burst + 4 {
        statuses.push(signed_check(&client, port, &stx).await.status().as_u16());
    }
    assert!(statuses[..burst].iter().all(|&s| s == 200), "the bucket's capacity is answered in full: {statuses:?}");
    assert!(statuses[burst..].iter().all(|&s| s == 429), "and past it a party is told to wait: {statuses:?}");
    for _ in 0..burst + 4 {
        let anon = client
            .post(format!("http://127.0.0.1:{port}/tx/check"))
            .json(&body)
            .send()
            .await
            .expect("post");
        assert_eq!(anon.status().as_u16(), 200, "an anonymous caller takes no copy and is never throttled for one");
    }
}

/// **Dry runs are bounded in AGGREGATE, beside each party's own bucket.** Each
/// copies the whole ledger, and the per-viewer bucket bounds how often ONE
/// party asks, not how many parties ask in the same second. With one permit
/// (`Config::dry_run_permits`), of eight parties' dry runs at once one executes
/// (the test-only gauge, `NodeCore::dry_run_gauge`, holds it where a ledger's
/// copy would), the seven that can take no permit inside the wait are answered
/// 429 with `Retry-After: 1` and a body naming the cause while it is still
/// held, and the liveness probe answers meanwhile: the runs execute off the
/// workers that serve it.
///
/// Eight founders sign eight drafts, so no one bucket is what holds them.
/// Nothing here is measured: the run is held until the test lets it go, and
/// each assertion is on what was answered while it was.
///
/// Mutation that bites: run the dry run with no permit (take none, or take it
/// after the run); the gauge reads more than one and nobody is told to wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dry_runs_are_bounded_in_aggregate() {
    let (listener, port) = free_listener();
    let mut config = solo_cfg(port);
    config.dry_run_permits = 1;
    let node = start_on(listener, config, dev_genesis(8)).await;
    let gauge = node.lock().reads.dry_run_gauge.clone();
    let held = gauge.hold();
    let client = reqwest::Client::new();

    let mut asked = tokio::task::JoinSet::new();
    for founder in 0..8u8 {
        let client = client.clone();
        asked.spawn(async move {
            let stx = SignedTx {
                tx: Tx::MarkExpired { contract: 0 },
                nonce: next_nonce(),
                not_after_epoch: TEST_NOT_AFTER_EPOCH,
                signers: vec![pubkey_of(&dev_secret(founder))],
                signatures: vec![],
            };
            let body = serde_json::to_vec(&stx).expect("json");
            let headers = viewer_headers_over(founder as u64, founder, "POST", "/tx/check", &body, now_secs());
            let res = post_raw(&client, port, "/tx/check", &body, false, headers).await;
            let status = res.status().as_u16();
            let retry = res.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(String::from);
            // A signed read is answered sealed to its signer, a refusal too.
            let raw = res.bytes().await.expect("body");
            let plain = open_with(DEV_CHAIN_ID, &raw, &SigningKey::from_bytes(&dev_secret(founder))).expect("it opens");
            (status, retry, String::from_utf8_lossy(&plain).into_owned())
        });
    }

    // The liveness probe, asked while a run is held.
    within("a dry run takes the permit", gauge.reached(1)).await;
    let health =
        within("/health answers while a dry run is held", client.get(format!("http://127.0.0.1:{port}/health")).send())
            .await
            .expect("health");
    assert_eq!(health.status().as_u16(), 200);

    // The seven with no permit are answered while the one run is still held.
    for _ in 0..7 {
        let (status, retry, text) = within("a dry run past the permit is told to wait", asked.join_next())
            .await
            .expect("seven of the eight")
            .expect("a request task");
        assert_eq!(status, 429, "no permit came free, so it is told to wait: {text}");
        assert_eq!(retry.as_deref(), Some("1"), "a refused dry run says when to come back");
        assert!(text.contains("dry runs"), "and the body names what is full: {text}");
    }
    assert_eq!(gauge.running(), 1, "the one run is still held, and /health and the seven were answered beside it");

    drop(held);
    let (status, _, text) = within("the held dry run answers once let go", asked.join_next())
        .await
        .expect("the eighth")
        .expect("a request task");
    assert_eq!(status, 200, "the permit was taken by somebody, and its dry run is answered: {text}");
    let peak = gauge.peak();
    assert_eq!(peak, 1, "one permit, so one dry run at a time, not {peak}");
}

/// **Building a node gives back what the replay searched with**: a thread
/// that has searched a ledger keeps its networks and scratch between queries
/// (`flow::POOL_KEEP_ARCS`), and the thread that builds a node, the boot
/// thread, searches no more, so `build` leaves it nothing.
///
/// Mutation that bites: drop the release from `serve::build`.
#[test]
fn building_a_node_gives_back_what_the_thread_searched_with() {
    let mut st = dev_genesis(5);
    st.place_stake(0, 1, 500.0);
    st.place_stake(1, 2, 500.0);
    let _ = st.capacity_of(2);
    assert!(edet_kernel::flow::pooled_arcs() > 0, "a search leaves the thread its network");
    let _node = build(solo_cfg(0), st).expect("a node");
    assert_eq!(edet_kernel::flow::pooled_arcs(), 0, "the thread that built the node keeps nothing");
}

/// **A dry run the node had no permit for gives the party its token back.**
/// With the one permit held and a party's dry-run bucket at its last token,
/// the party is told twice to come back in a second (`Retry-After`, the node
/// busy), never that it has run too many, and once the permit is free its
/// dry run is answered: the token went back each time. On a frozen clock.
///
/// Mutation that bites: drop the refund from `check_tx`; the second answer is
/// the party's own throttle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dry_run_refused_for_want_of_a_permit_keeps_its_token() {
    let (listener, port) = free_listener();
    let mut config = solo_cfg(port);
    config.dry_run_permits = 1;
    let node = start_on(listener, config, dev_genesis(5)).await;
    {
        let mut core = node.lock();
        core.freeze_limiters();
        core.spend_dry_runs(0, DRY_RUN_BUCKET_CAPACITY - 1.0);
    }
    let client = reqwest::Client::new();
    let ask = || {
        let stx = SignedTx {
            tx: Tx::MarkExpired { contract: 0 },
            nonce: next_nonce(),
            not_after_epoch: TEST_NOT_AFTER_EPOCH,
            signers: vec![pubkey_of(&dev_secret(0))],
            signatures: vec![],
        };
        let client = client.clone();
        async move {
            let res = signed_check(&client, port, &stx).await;
            (res.status().as_u16(), res.headers().get("retry-after").is_some())
        }
    };
    let permit = node.heavy_permit().await.expect("the one permit");
    assert_eq!(ask().await, (429, true), "busy: come back in a second");
    assert_eq!(ask().await, (429, true), "busy again, and not out of dry runs: the token came back");
    drop(permit);
    assert_eq!(ask().await.0, 200, "the last token runs the dry run once a permit is free");
    assert_eq!(ask().await, (429, false), "and then the party's own bucket is empty");
}

/// **A dry run executes off the workers that serve requests** (and the
/// engine): on a runtime of ONE worker, a dry run held where a ledger's copy
/// would hold it leaves that worker free to answer `/health` meanwhile. The
/// run is held until the test lets it go, so the probe is answered beside it
/// or never, whatever the machine's pace.
///
/// Mutation that bites: run the dry run on the request's own worker (no
/// `spawn_blocking`); the one worker is held with the run and `/health` is
/// never answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_dry_run_executes_off_the_serving_worker() {
    let (listener, port) = free_listener();
    let node = start_on(listener, solo_cfg(port), dev_genesis(5)).await;
    let gauge = node.lock().reads.dry_run_gauge.clone();
    let held = gauge.hold();
    let client = reqwest::Client::new();
    let stx = SignedTx {
        tx: Tx::MarkExpired { contract: 0 },
        nonce: next_nonce(),
        not_after_epoch: TEST_NOT_AFTER_EPOCH,
        signers: vec![pubkey_of(&dev_secret(0))],
        signatures: vec![],
    };
    let asked = {
        let client = client.clone();
        tokio::spawn(async move { signed_check(&client, port, &stx).await.status().as_u16() })
    };
    within("the dry run begins", gauge.reached(1)).await;
    // Asked from outside the node's runtime: were the run on the serving worker,
    // that worker is held and keeps no bound of this test's.
    assert_eq!(health_from_outside(port).await, Some(200), "the serving worker answers /health under a held dry run");
    assert_eq!(gauge.running(), 1, "and the dry run was still in flight when it did");

    drop(held);
    assert_eq!(
        within("the held dry run answers once let go", asked)
            .await
            .expect("the dry run"),
        200
    );
}

/// **A cold capacity page takes a permit too** (`Node::heavy_permit`), the same
/// pool the dry runs draw on: a page that owes max-flows, and a member's detail
/// that owes its cut, are answered 429 with `Retry-After: 1` while every permit
/// is held, and answered once one is free. A read that owes no cut (an
/// anonymous caller is served none) takes no permit, and `/health` is never
/// asked for one.
///
/// Mutation that bites: build the page's cuts with no permit; the held pool is
/// no obstacle and the signed reads are answered.
#[tokio::test]
async fn cold_capacity_pages_take_a_permit() {
    let (listener, port) = free_listener();
    let mut config = solo_cfg(port);
    config.dry_run_permits = 1;
    let node = start_on(listener, config, dev_genesis(5)).await;
    let client = reqwest::Client::new();
    let signed = |path: &'static str| {
        let mut req = client.get(format!("http://127.0.0.1:{port}{path}"));
        for (k, v) in viewer_headers(0, 0, "GET", path, now_secs()) {
            req = req.header(k, v);
        }
        req.send()
    };

    let held = node.heavy_permit().await.expect("the one permit");
    for path in ["/members", "/member/1"] {
        let res = signed(path).await.expect("read");
        assert_eq!(res.status().as_u16(), 429, "{path}: a cold cut with every permit held waits and is refused");
        assert_eq!(res.headers().get("retry-after").and_then(|v| v.to_str().ok()), Some("1"), "{path}");
    }
    assert_eq!(
        get_json(&client, port, "/members").await.as_array().map(|a| a.len()),
        Some(5),
        "no cut owed, no permit"
    );
    let health = client
        .get(format!("http://127.0.0.1:{port}/health"))
        .send()
        .await
        .expect("health");
    assert_eq!(health.status().as_u16(), 200, "and the liveness probe is never asked for one");

    drop(held);
    for path in ["/members", "/member/1"] {
        let res = signed(path).await.expect("read");
        assert_eq!(res.status().as_u16(), 200, "{path}: with a permit free the cut is computed");
        let page = opened(res, &dev_secret(0)).await;
        assert!(page.to_string().contains("capacity"), "{path}: and served: {page}");
    }
}

/// `contract_view` correctly drops `debtor`/`creditor` for a non-party,
/// and was then placed inside arrays named `owes`/`owed` — so the position of
/// an entry disclosed the edge the redaction had removed. Enumerating
/// `/member/:id` anonymously reconstructed the whole debt graph.
#[tokio::test]
async fn an_anonymous_member_read_does_not_disclose_the_debt_graph() {
    let (listener, port) = free_listener();
    let mut genesis = dev_genesis(5);
    // One edge, booked directly: this file is the consensus-FREE half of the
    // surface, and what is under test is who may read an edge, not how one
    // comes to exist (`tests/malachite_http.rs` covers that against a real
    // engine). Written through `apply` so the caches and the contract book
    // agree — the commit path audits the invariants now.
    // Member 2 has carried and paid a debt to member 0, so member 0 has real
    // standing behind them — the only way capacity ever comes to exist.
    genesis.place_stake(2, 0, 5_000.0);
    edet_state::apply(
        &mut genesis,
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 40.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        [7u8; 32],
        TEST_NOT_AFTER_EPOCH,
        &[pubkey_of(&dev_secret(0)), pubkey_of(&dev_secret(1))],
        0,
    )
    .expect("book one obligation");
    let _node = start_on(listener, solo_cfg(port), genesis).await;
    let client = reqwest::Client::new();

    let anon = get_json(&client, port, "/member/0").await;
    assert_eq!(anon["owes"].as_array().map(|a| a.len()), Some(0), "an anonymous caller sees no edges at all: {anon}");

    // The debtor sees their own row.
    let ts = now_secs();
    let mut req = client.get(format!("http://127.0.0.1:{port}/member/0"));
    for (k, v) in viewer_headers(0, 0, "GET", "/member/0", ts) {
        req = req.header(k, v);
    }
    let mine = opened(req.send().await.expect("get"), &dev_secret(0)).await;
    assert_eq!(mine["owes"].as_array().map(|a| a.len()), Some(1), "a party still sees its own: {mine}");
}

/// The rulebook's endpoint table makes id, address and status the public row. A key is what a caller names a
/// counterparty by, as a claimed signer or a pending party, so keys go to an
/// authenticated viewer and not to anyone who asks.
#[tokio::test]
async fn public_keys_are_not_published_to_an_anonymous_caller() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();

    let anon = get_json(&client, port, "/members").await;
    let first = anon.as_array().and_then(|a| a.first()).cloned().expect("a member row");
    assert!(first.get("keys").is_none(), "keys are not public: {first}");
    assert!(first.get("id").is_some() && first.get("status").is_some(), "the public row still is");

    let ts = now_secs();
    let mut req = client.get(format!("http://127.0.0.1:{port}/members"));
    for (k, v) in viewer_headers(0, 0, "GET", "/members", ts) {
        req = req.header(k, v);
    }
    let seen = opened(req.send().await.expect("get"), &dev_secret(0)).await;
    let first = seen.as_array().and_then(|a| a.first()).cloned().expect("a member row");
    assert!(first.get("keys").is_some(), "an authenticated member still resolves counterparty keys");
}

/// M-16: `/tx` verified one signature per CLAIMED signer before any rate
/// limit, with `signers` caller-supplied and unbounded.
#[tokio::test]
async fn an_envelope_claiming_absurdly_many_signers_is_refused_before_verifying_them() {
    let (node, _port) = start_solo(dev_genesis(5)).await;
    let tx = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 30.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let stx = SignedTx {
        tx,
        nonce: next_nonce(),
        not_after_epoch: TEST_NOT_AFTER_EPOCH,
        signers: vec![pubkey_of(&dev_secret(0)); MAX_SIGNERS + 1],
        signatures: vec![vec![0u8; 64]; MAX_SIGNERS + 1],
    };
    assert_eq!(submit(&node, stx).await, Err(ET_ING_TOO_LARGE), "refused on the claimed count alone");
}

/// P-4: a member can obtain evidence, and it verifies against the root the
/// same reply carries. Without this the member-held-commitment mitigation for a
/// `>2/3` federation rewriting history — member-held commitments — has no
/// mechanism behind it.
#[tokio::test]
async fn a_member_can_obtain_a_proof_of_its_own_record_and_verify_it() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();

    let ts = now_secs();
    let mut req = client.get(format!("http://127.0.0.1:{port}/proof/member/0"));
    for (k, v) in viewer_headers(0, 0, "GET", "/proof/member/0", ts) {
        req = req.header(k, v);
    }
    let body = opened(req.send().await.expect("get"), &dev_secret(0)).await;
    assert!(body.get("error").is_none(), "a member may prove its own record: {body}");

    // The root travels WITH the proof, so a client never pairs a proof with a
    // root it raced against.
    let root_hex = body["app_hash"].as_str().expect("the reply carries its root").to_string();
    let root = crate::block::unhex32(&root_hex).expect("32-byte root");

    let proof: edet_state::root::InclusionProof =
        serde_json::from_value(rehydrate_proof(&body["proof"])).expect("decode the wire proof");
    assert!(edet_state::root::verify(&root, &proof), "the proof must verify against the root it was served with");

    // And it is evidence about a specific ledger: tamper with the value and
    // the same root refuses it.
    let mut tampered = proof.clone();
    tampered.value[0] ^= 0xFF;
    assert!(!edet_state::root::verify(&root, &tampered), "a tampered leaf must not verify");
}

/// The leaf IS the record — amounts unbucketed, counterparties named — so an
/// ungated proof would hand back through a side door exactly what
/// `/member/:id` and `contract_view` withhold.
#[tokio::test]
async fn a_proof_is_refused_to_anyone_who_may_not_read_the_record() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();

    let anon = get_json(&client, port, "/proof/member/0").await;
    assert!(anon.get("error").is_some(), "anonymous callers get no proof: {anon}");
    assert!(anon.get("proof").is_none(), "and nothing that could be verified into one");

    // A member is not entitled to a proof of SOMEONE ELSE's record, even
    // though they are a member in good standing. `dev_genesis` makes every
    // founder a validator, so member 4 is dropped to a plain member first —
    // otherwise the blanket validator visibility would make this vacuous.
    let mut genesis = dev_genesis(5);
    genesis.validators.remove(&4);
    let (_node2, port) = start_solo(genesis).await;
    let ts = now_secs();
    let mut req = client.get(format!("http://127.0.0.1:{port}/proof/member/0"));
    for (k, v) in viewer_headers(4, 4, "GET", "/proof/member/0", ts) {
        req = req.header(k, v);
    }
    let other = opened(req.send().await.expect("get"), &dev_secret(4)).await;
    assert!(other.get("error").is_some(), "a non-validator member may not prove another's record: {other}");
}

/// The wire encoding is hex; `InclusionProof`'s serde shape is byte arrays.
/// The client verifies from the hex directly (`ui/wallet/src/lib/proof.ts`); this
/// test only needs to get back to the Rust type to reuse `root::verify`.
fn rehydrate_proof(wire: &serde_json::Value) -> serde_json::Value {
    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len() / 2)
            .filter_map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok())
            .collect()
    }
    let bytes = |h: &serde_json::Value| {
        serde_json::Value::Array(
            unhex(h.as_str().unwrap_or_default())
                .into_iter()
                .map(|b| serde_json::json!(b))
                .collect(),
        )
    };
    let hashes = |a: &serde_json::Value| {
        serde_json::Value::Array(a.as_array().cloned().unwrap_or_default().iter().map(bytes).collect())
    };
    let section = match wire["section"].as_str().unwrap_or_default() {
        "members" => "Members",
        "contracts" => "Contracts",
        "proposals" => "Proposals",
        "validators" => "Validators",
        _ => "Ledger",
    };
    serde_json::json!({
        "section": section,
        "index": wire["index"],
        "leaf_count": wire["leaf_count"],
        "key": bytes(&wire["key"]),
        "value": bytes(&wire["value"]),
        "leaf_salt": bytes(&wire["leaf_salt"]),
        "path": hashes(&wire["path"]),
        "section_path": hashes(&wire["section_path"]),
    })
}

/// Every origin a client can actually have must be allowed through CORS.
///
/// **The probe that was missing when the desktop and mobile app stopped
/// embedding a node.** While the app read its own node over IPC, this layer
/// only had to serve dev UIs and nothing checked it. The app is an ordinary
/// cross-origin browser client now, and its origin is not `localhost:5173`:
/// wry serves it from `tauri://localhost` on Linux and macOS, and from
/// `http://tauri.localhost` on Android with `useHttpsScheme` at its default.
/// The allowlist carried only the `https://` form, which is the one Android
/// does NOT use — read off a device, where `location.href` is
/// `http://tauri.localhost/`.
///
/// This fails closed in the worst way: the browser refuses to send the
/// request at all, so the app reports an unreachable node against one that is
/// answering every other client perfectly well, and no log on either side
/// names the origin. Hence a test rather than a comment.
#[tokio::test]
async fn every_client_origin_is_allowed_through_cors() {
    let (_node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();

    for origin in [
        // Browser dev server (`just dev`).
        "http://localhost:5173",
        "http://127.0.0.1:5173",
        // The app, on every platform wry serves it from.
        "tauri://localhost",
        "http://tauri.localhost",
        "https://tauri.localhost",
    ] {
        let res = client
            .request(reqwest::Method::OPTIONS, format!("http://127.0.0.1:{port}/network"))
            .header("Origin", origin)
            .header("Access-Control-Request-Method", "GET")
            .header("Access-Control-Request-Headers", "authorization")
            .send()
            .await
            .expect("preflight");
        let allowed = res
            .headers()
            .get("access-control-allow-origin")
            .map(|v| v.to_str().unwrap_or_default().to_string());
        assert_eq!(
            allowed.as_deref(),
            Some(origin),
            "preflight from {origin} was not allowed — that client cannot read anything at all"
        );
    }

    // Non-vacuity: the allowlist is an ALLOWLIST. If this ever passes, the
    // layer has gone permissive and the assertions above prove nothing.
    let res = client
        .request(reqwest::Method::OPTIONS, format!("http://127.0.0.1:{port}/network"))
        .header("Origin", "https://not-a-client.example")
        .header("Access-Control-Request-Method", "GET")
        .send()
        .await
        .expect("preflight");
    assert!(
        res.headers().get("access-control-allow-origin").is_none(),
        "an unlisted origin was allowed — the allowlist is not one"
    );
}

/// **One read must not hold the node lock for long.**
///
/// The node lock is the lock a commit needs — so whatever one read costs
/// under it is what a commit can be made to wait for. A members listing
/// answers a max-flow per member it serves, up to `MAX_VIEW_ITEMS` of them:
/// measured at 0.3 s, 2.3 s and 5.0 s per read at 1,000, 5,000 and 10,000
/// accounts. At those figures a single source at the allowed read rate keeps
/// the lock permanently and the validator misses its rounds; behind a NAT or
/// a reverse proxy every member shares one bucket, so it happens without an
/// attacker too. And a page is hundreds of rows whatever it computes: built
/// under the lock, every anonymous `/contracts` read at one token held the
/// next block behind five hundred rows.
///
/// Five bounds are under test together, because each alone leaves the hole
/// open: an anonymous caller gets no capacity and so costs no queries; what a
/// read at this generation computed is answered from the generation's copy; a
/// read that does compute is bounded and charged for it; no row of a
/// `/members` or `/contracts` page is built under the lock, every page is
/// built on the generation's copy; and the lock pays for that copy once per
/// generation, never once a read.
///
/// **The assertion is on the WORK a read does, not on how long it took.** A
/// millisecond figure measures the machine: this asserted `< 250 ms` per read
/// and per commit, which is four times the margin on a runner already slow
/// enough to have gone red elsewhere, and a measurement on this box is a
/// ratio and never a figure. What makes the read
/// short is that the work under the lock is BOUNDED — an anonymous caller
/// costs no query, a cached cut costs none, a cold read pays at most
/// `MAX_COLD_CAPACITY_PER_READ` of them off the lock, no row is built under
/// it, and the ledger is copied under it once a generation — and every one of
/// those is a count this test reads out of the responses or off the lock
/// probe (`driver::lock_probe`), at any speed, on any box. The seconds belong
/// to `just cost`, where measurements live.
///
/// Mutation that bites: build a page under the guard again
/// (`Json(views::contracts_on(node.lock().read_base().state(), viewer,
/// page))`, whose guard lives to the end of the statement); every row of
/// every `/contracts` page counts under the lock. Or copy the ledger on every
/// read (`generation_copy` ignoring the generation); the copies count the
/// reads.
#[tokio::test]
async fn one_read_does_not_hold_the_node_lock_for_long() {
    use crate::serve::driver::lock_probe;
    // Big enough that an unbounded pass over `MAX_VIEW_ITEMS` members is
    // measurably slow, and small enough to build in a unit test.
    let members = 1_500usize;
    let mut genesis = edet_state::State::default();
    for i in 0..members {
        let mut key = [0u8; 32];
        key[0..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
        // Member 0 carries a dev key, so the reads below can authenticate as
        // it. Capacity is served to an authenticated viewer and to nobody
        // else, which is the first of the three bounds — without a viewer
        // this probe would only ever exercise that one.
        let key = if i == 0 { pubkey_of(&dev_secret(0)) } else { key };
        if i < 8 {
            genesis.add_seed_member(vec![key], 25_000.0).expect("founder");
        } else {
            genesis.new_account(vec![key]);
        }
    }
    // A graph with something to solve: every ordinary member is staked on by a
    // founder, so a capacity query is a real max-flow rather than an immediate
    // zero.
    for i in 8..members {
        genesis.edges.insert((i % 8, i), 500_000);
    }
    // More rows than a page holds, booked by the ledger itself (the audit at
    // the first commit below reads them): founder 0 buying from founder 1,
    // an IOU each, since a founding seed member's capacity is zero.
    let (k0, k1) = (genesis.members[&0].keys[0], genesis.members[&1].keys[0]);
    let rows = MAX_VIEW_ITEMS as u64 + 100;
    for n in 0..rows {
        let mut id = [0xC0u8; 32];
        id[..8].copy_from_slice(&n.to_le_bytes());
        let sale = Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 1.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        };
        edet_state::apply(&mut genesis, sale, id, 30, &[k0, k1], 0).expect("a row to list");
    }
    assert_eq!(genesis.contracts.len() as u64, rows, "every sale booked a row");
    // A port of this file's own, like every other test here: these bind fixed
    // loopback ports so a collision fails loudly rather than flaking.
    //
    // `trust_forwarded_for`, so each read below can carry a source of its own.
    // `/members` costs `MAX_COLD_CAPACITY_PER_READ` tokens of the per-IP read
    // budget, and three reads a block over twelve blocks is more than that
    // budget holds — the probe would be answered 429 by a limiter it is not
    // about, at a moment decided by how fast the loop ran. A source per read
    // takes that limiter out of the picture entirely; nothing else reads the
    // header, `reader_ip` is the rate limiter's alone. A signed read spends its
    // member's bucket whatever its source (`auth::bill_signed_read`), so member
    // 0's is refilled at each block for the same reason.
    let (listener, port) = free_listener();
    let mut config = solo_cfg(port);
    config.trust_forwarded_for = true;
    let node = start_on(listener, config, genesis).await;

    let client = reqwest::Client::new();
    let base = format!("http://127.0.0.1:{port}");

    // Rows of one page carrying a capacity at all: none for an anonymous
    // caller, and for a viewer the cached ones plus what this read paid for.
    // 1,500 members is more than one page, so the view answers the truncated
    // envelope rather than a bare list — the same two shapes `members_on`
    // patches capacities into.
    let served = |v: &serde_json::Value| -> usize {
        let rows = match v {
            serde_json::Value::Array(rows) => rows,
            serde_json::Value::Object(map) => map["members"].as_array().expect("a page of members"),
            other => panic!("neither a list of members nor a page of them: {other}"),
        };
        rows.iter().filter(|row| row.get("capacity").is_some()).count()
    };

    // A page of contracts, as many rows as a page holds.
    let page_of_contracts = |v: &serde_json::Value| -> usize {
        v["contracts"]
            .as_array()
            .expect("a page of contracts, the listing being longer than one")
            .len()
    };

    // What each read in turn served, in order, starting from nothing served.
    let mut sequence = vec![0usize];
    let (rows_before, under_before) = lock_probe::rows();
    let copies_before = lock_probe::copies();
    let mut reads = 0usize;
    for h in 1..=12u64 {
        // A block between the reads: the shape of the attack the bounds are
        // for, which is a member trading once a block and reading from a few
        // addresses. (An EMPTY block moves none of the cut's inputs, so the
        // cache legitimately still answers across it — that is bound two doing
        // its job, and the sequence below shows it: what one read computed,
        // the next one is served for free.)
        {
            let mut core = node.lock();
            core.reads.refund_member_read(0, READ_BUCKET_CAPACITY);
            let block =
                crate::block::Block { height: h, time_secs: h * 2, app_hash: core.replica.app_hash(), txs: Vec::new() };
            core.replica.commit_block_unchecked(&block).expect("commit");
        }

        // ONE. An anonymous flood costs no queries whatever, because it is
        // served no capacity to compute.
        let anon = client
            .get(format!("{base}/members"))
            .header("x-forwarded-for", format!("10.1.{h}.0"))
            .send()
            .await
            .expect("read");
        assert!(anon.status().is_success(), "the read has to succeed to have cost anything: {}", anon.status());
        let anon: serde_json::Value = anon.json().await.expect("json");
        assert_eq!(served(&anon), 0, "an anonymous read must serve no capacity at all, and so cost no max-flow");

        // A fresh credential per request: the same one twice is a replay, and
        // `viewer_headers` mints a new nonce on every call.
        let read_as_member_0 = |source: String| {
            let mut req = client.get(format!("{base}/members")).header("x-forwarded-for", source);
            for (k, v) in viewer_headers(0, 0, "GET", "/members", now_secs()) {
                req = req.header(k, v);
            }
            req.send()
        };
        for source in [format!("10.1.{h}.1"), format!("10.1.{h}.2")] {
            let res = read_as_member_0(source).await.expect("read");
            assert!(res.status().is_success(), "the read has to succeed to have cost anything: {}", res.status());
            sequence.push(served(&opened(res, &dev_secret(0)).await));
        }

        // FOUR. A page of contracts, anonymous and signed: a full page each,
        // built where the members' pages are.
        let anon = client
            .get(format!("{base}/contracts"))
            .header("x-forwarded-for", format!("10.2.{h}.0"))
            .send()
            .await
            .expect("read");
        assert!(anon.status().is_success(), "{}", anon.status());
        let anon: serde_json::Value = anon.json().await.expect("json");
        assert_eq!(page_of_contracts(&anon), MAX_VIEW_ITEMS, "a full page");
        let mut req = client
            .get(format!("{base}/contracts"))
            .header("x-forwarded-for", format!("10.2.{h}.1"));
        for (k, v) in viewer_headers(0, 0, "GET", "/contracts", now_secs()) {
            req = req.header(k, v);
        }
        let res = req.send().await.expect("read");
        assert!(res.status().is_success(), "{}", res.status());
        let page = opened(res, &dev_secret(0)).await;
        assert_eq!(page_of_contracts(&page), MAX_VIEW_ITEMS, "a full page to a party too");
        assert!(page["contracts"][0].get("debtor").is_some(), "and the party's page names the debtor: {page}");
        reads += 5;
    }

    // FOUR, over every read: five full pages a block, and not one row of any
    // of them built under the lock a commit needs.
    let (rows_after, under_after) = lock_probe::rows();
    assert!(
        rows_after - rows_before >= reads * MAX_VIEW_ITEMS,
        "the reads built their pages: {} rows for {reads} reads",
        rows_after - rows_before
    );
    assert_eq!(
        under_after - under_before,
        0,
        "page rows were built under the node lock, where every commit waits behind them"
    );
    // FIVE. The lock paid for one copy of the ledger over all those reads: no
    // block moved the generation (an empty block moves nothing a read serves),
    // so every read shared the first one's copy.
    assert_eq!(
        lock_probe::copies() - copies_before,
        1,
        "the ledger is copied under the lock once a generation, not once a read"
    );

    // TWO and THREE, over the whole sequence. A read may only serve MORE than
    // the one before it — what one computed, the cache answers for the next —
    // and it may serve at most `MAX_COLD_CAPACITY_PER_READ` more, out of the
    // ~490 rows of this page still waiting for a max-flow. That ceiling is
    // what bounds the lock, and it is a count: true at any speed, on any box.
    for (i, pair) in sequence.windows(2).enumerate() {
        let (before, after) = (pair[0], pair[1]);
        // Strictly more, not merely no fewer: ~490 rows of this page are still
        // waiting for a max-flow after all 24 reads, so every read has a full
        // budget's worth left to spend. A cache that answered nothing would
        // recompute the same first rows for ever and hold this flat.
        assert!(
            after > before,
            "read {i} served no more than the read before it ({before}, then {after}): the cache is not \
             answering what an earlier read computed, so every read pays for the same rows again"
        );
        assert!(
            after - before <= MAX_COLD_CAPACITY_PER_READ,
            "read {i} served {} capacities more than the read before it, over its budget of {} — one read is \
             computing max-flows without a bound, and a commit waits behind every one of them",
            after - before,
            MAX_COLD_CAPACITY_PER_READ
        );
    }

    // The strict growth above is also what keeps the ceiling from being
    // vacuous: a `/members` serving no capacity to anybody would hold the
    // sequence at zero and fail on its first window.
}

/// **A read takes no node lock**, the lock every commit needs: it is answered
/// on the copy the last commit that wrote published (`Node::read_base`), and
/// charged, admitted and looked up in the read side's own tables
/// (`core::ReadSide`), so no read waits for a commit and no commit for a read.
/// Counted, not timed: the probe counts every time the node lock is taken on
/// the thread that serves this test's node (`lock_probe::taken`), anonymous
/// reads, signed ones, a dry run and an outcome among them.
///
/// Mutation that bites: build a handler's base under the guard again
/// (`node.lock().read_base()`), or charge the read budget through the core
/// (`node.lock().reads.allow_read_cost(..)`); the count moves.
#[tokio::test]
async fn no_read_takes_the_node_lock() {
    use crate::serve::driver::lock_probe;
    let (listener, port) = free_listener();
    let node = start_on(listener, solo_cfg(port), dev_genesis(5)).await;
    // A block that moves the day, and with it the generation, committed as the
    // engine commits one: its commit publishes the copy the reads are served.
    {
        let mut core = node.lock();
        let epoch = core.replica.state.epoch;
        let block = crate::block::Block {
            height: 1,
            time_secs: 3 * 86_400,
            app_hash: core.replica.app_hash(),
            txs: Vec::new(),
        };
        core.commit_decided(&block, b"certificate").expect("commit");
        assert_ne!(core.replica.state.epoch, epoch, "fixture: the block moves the day");
    }
    let client = reqwest::Client::new();
    let member_1 = crate::block::hex32(&pubkey_of(&dev_secret(1)));
    let whois = format!("/whois/{member_1}");
    let stx = sign_tx(
        DEV_CHAIN_ID,
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 10.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        next_nonce(),
        TEST_NOT_AFTER_EPOCH,
        &[dev_secret(0)],
    )
    .expect("sign");
    let outcome = format!("/tx/outcome/{}", crate::block::hex32(&stx.hash().expect("hash")));

    let taken = lock_probe::taken();
    let anonymous = [
        "/head",
        "/network",
        "/network/validators",
        "/members",
        "/member/0",
        "/contracts",
        "/params",
        "/proposals",
        "/corridors",
        "/corridor/route?to=elsewhere",
        whois.as_str(),
    ];
    for path in anonymous {
        let res = client.get(format!("http://127.0.0.1:{port}{path}")).send().await.expect("read");
        assert!(res.status().is_success(), "{path}: {}", res.status());
    }
    for path in ["/members", "/member/0", "/contracts", "/pending/0", whois.as_str(), outcome.as_str()] {
        let mut req = client.get(format!("http://127.0.0.1:{port}{path}"));
        for (k, v) in viewer_headers(0, 0, "GET", path, now_secs()) {
            req = req.header(k, v);
        }
        let res = req.send().await.expect("read");
        assert!(res.status().is_success(), "signed {path}: {}", res.status());
        let _ = opened(res, &dev_secret(0)).await;
    }
    let res = signed_check(&client, port, &stx).await;
    assert!(res.status().is_success(), "a party's dry run: {}", res.status());
    assert_eq!(lock_probe::taken() - taken, 0, "a read took the node lock a commit needs");
}
