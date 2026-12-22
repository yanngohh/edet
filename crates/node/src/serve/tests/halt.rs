//! Tests of a halted node: it answers nothing but its halt.

use crate::serve::dev_genesis;

use super::{free_listener, solo_cfg, start_on, start_solo};

// --- a halted node answers nothing but its halt ------------------------------

/// **A node whose audit refused a block serves that refusal, not the ledger.**
///
/// A block applies in place, so a refused one leaves the ledger the invariants
/// said cannot exist in memory, and the engine's answer — returning out of
/// `run` — takes a moment during which this surface is still bound. Every
/// route answers 503 with the height it stopped at, including the
/// health check: a node that has stopped is not healthy, and a client's right
/// move is to read one of the other nodes its network names.
///
/// Mutation that bites: drop the `halt_guard` layer. `/head` answers 200 with
/// the state the audit refused.
#[tokio::test]
async fn a_halted_node_answers_every_route_with_its_halt() {
    // Distinct from every other port in this file: two tests binding one port
    // fail with `AddrInUse` on whichever loses the schedule, which reads as a
    // flake in whatever was changed rather than as the collision it is.
    let (node, port) = start_solo(dev_genesis(5)).await;
    let client = reqwest::Client::new();

    // Healthy first, so the refusal below is about the halt and not about the
    // node never having worked.
    assert!(client
        .get(format!("http://127.0.0.1:{port}/head"))
        .send()
        .await
        .expect("get")
        .status()
        .is_success());

    {
        let mut core = node.lock();
        // The conservation clause, broken by hand: the cached debt no longer
        // agrees with the contract book.
        core.replica.state.members.get_mut(&0).expect("member 0").debt_out = 99_900;
        let block =
            crate::block::Block { height: 1, time_secs: 86_400, app_hash: core.replica.app_hash(), txs: Vec::new() };
        core.replica
            .commit_block_unchecked(&block)
            .expect_err("the audit must refuse it");
        assert!(core.replica.halted().is_some(), "fixture: the replica must have stopped");
    }

    for path in ["/head", "/health", "/members", "/member/0", "/params", "/proof/member/0"] {
        let res = client.get(format!("http://127.0.0.1:{port}{path}")).send().await.expect("get");
        assert_eq!(res.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE, "{path} must answer 503");
        let body: serde_json::Value = res.json().await.expect("json");
        assert_eq!(body["halted_at_height"], 1, "{path} must name the height");
        let reason = body["reason"].as_str().unwrap_or_default();
        assert!(!reason.is_empty(), "{path} must say why it answers nothing");
        // The clause compared 99,900 against the book: a figure the views
        // seal, and not the reader's to have.
        assert!(!reason.contains("999"), "{path} must not serve the clause's figures: {reason}");
    }
}

/// **A node whose snapshot the store refused serves that refusal**, as it
/// serves one of its logs: the block is on the log, but the disk no longer
/// takes writes, so the replica stops where the appends' refusals stop it and
/// every route answers 503 naming the snapshot's height, rather than the
/// engine's exit being the only sign of it. The node writes the snapshot
/// beside the commit (`Replica::snapshot_beside`), so the commit that comes
/// after the refused write settles it: it is refused, unapplied, and the
/// replica halts at the snapshot's height (`Replica::settle_snapshot`).
///
/// The write is refused by a directory where `snapshot.tmp` is created.
///
/// Mutation that bites: return the settled refusal from `settle_snapshot`
/// without `halt_for_store`. The commit reports its error and every route goes
/// on answering 200.
#[tokio::test]
async fn a_node_whose_snapshot_was_refused_answers_every_route_with_its_halt() {
    let dir = std::env::temp_dir().join(format!("edet-serve-snapshot-halt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (listener, port) = free_listener();
    let mut config = solo_cfg(port);
    config.data_dir = Some(dir.to_string_lossy().into_owned());
    config.snapshot_interval = 1;
    let node = start_on(listener, config, dev_genesis(5)).await;
    let client = reqwest::Client::new();
    assert!(
        client
            .get(format!("http://127.0.0.1:{port}/head"))
            .send()
            .await
            .expect("get")
            .status()
            .is_success(),
        "fixture: a healthy node answers"
    );

    std::fs::create_dir(dir.join("snapshot.tmp")).expect("block the snapshot write");
    {
        let mut core = node.lock();
        let block =
            crate::block::Block { height: 1, time_secs: 86_400, app_hash: core.replica.app_hash(), txs: Vec::new() };
        core.commit_decided(&block, b"certificate")
            .expect("the snapshot is written beside the commit");
        core.replica.wait_for_snapshot();
        let next =
            crate::block::Block { height: 2, time_secs: 86_401, app_hash: core.replica.app_hash(), txs: Vec::new() };
        let refused = core
            .commit_decided(&next, b"certificate")
            .expect_err("the snapshot was not written");
        assert!(
            matches!(refused, crate::replica::ReplicaError::Halted { height: 1, .. }),
            "unexpected error: {refused:?}"
        );
        assert_eq!(core.replica.height, 1, "the block after the refused snapshot is not applied");
    }

    for path in ["/head", "/health", "/members", "/member/0", "/params"] {
        let res = client.get(format!("http://127.0.0.1:{port}{path}")).send().await.expect("get");
        assert_eq!(res.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE, "{path} must answer 503");
        let body: serde_json::Value = res.json().await.expect("json");
        assert_eq!(body["halted_at_height"], 1, "{path} must name the height");
        let reason = body["reason"].as_str().unwrap_or_default();
        assert!(reason.contains("snapshot"), "{path} must say which write was refused: {reason}");
    }
    std::fs::remove_dir_all(&dir).ok();
}
