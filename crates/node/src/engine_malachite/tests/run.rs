//! Tests of the application loop's ends: a closed channel, and a certified block this node
//! refused.

use std::time::Duration;

use ed25519_dalek::SigningKey;
use malachitebft_app_channel::Channels;

use crate::block::dev_secret;
use crate::engine_context::{EdetAddress, EdetSigningProvider};
use crate::engine_malachite::run::run;

use super::{founded_state, TEST_NOW};

/// **The engine's channel closing ends this node by why it closed**
/// (`engine_halt`). Asked to stop, `run` returns `Ok`. On upstream's
/// safety hang it halts the replica and does not return, since a return
/// is an exit a supervisor restarts. For anything else it returns an
/// error: an exit 0 would tell the orchestrator upstream stopped the node
/// for that all was well.
#[test]
fn a_closed_engine_channel_ends_the_node_by_why_it_closed() {
    use malachitebft_app_channel::app::engine::util::value_admission::ValueAdmissionPublisher;
    use malachitebft_app_channel::app::events::TxEvent;
    use tokio::sync::mpsc;

    let closed = || {
        let (tx, consensus) = mpsc::channel(1);
        drop(tx);
        Channels {
            consensus,
            network: mpsc::channel(1).0,
            events: TxEvent::new(),
            requests: mpsc::channel(1).0,
            net_requests: mpsc::channel(1).0,
            sync_requests: None,
            value_admission: ValueAdmissionPublisher::new().reader(),
        }
    };
    let cfg = crate::serve::Config {
        index: 0,
        listen_port: 0,
        peers: vec![],
        allow_unsigned: false,
        data_dir: None,
        snapshot_interval: 0,
        prune_margin_blocks: crate::replica::DEFAULT_PRUNE_MARGIN_BLOCKS,
        bind_all: false,
        cors_ports: vec![],
        trust_forwarded_for: false,
        ipv6_source_prefix: crate::serve::DEFAULT_IPV6_SOURCE_PREFIX,
        ipv6_coarse_factor: crate::serve::COARSE_SOURCE_FACTOR,
        dry_run_permits: crate::serve::default_dry_run_permits(),
        recovered_from: None,
    };
    let node = crate::serve::build(cfg, founded_state(4)).expect("a node");
    let signing =
        || EdetSigningProvider::new(SigningKey::from_bytes(&dev_secret(0)), crate::block::DEV_CHAIN_ID.to_string());
    let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    let run_once = |channels| {
        rt.block_on(async {
            tokio::time::timeout(
                Duration::from_millis(300),
                run(
                    node.clone(),
                    channels,
                    || TEST_NOW,
                    EdetAddress(0),
                    signing(),
                    None,
                    Vec::new(),
                    None,
                    false,
                    false,
                    false,
                ),
            )
            .await
        })
    };

    crate::engine_halt::reset_for_test(None);
    let failed = run_once(closed()).expect("returns");
    assert!(failed.is_err(), "an actor that failed is not a clean exit");
    assert!(node.lock().replica.halted().is_none(), "and halts nothing: a restart is the remedy");

    crate::engine_halt::stop_on_purpose();
    assert!(run_once(closed()).expect("returns").is_ok(), "a stop this node asked for is");

    crate::engine_halt::reset_for_test(Some("wal_append at height 3 failed: WAL write error"));
    assert!(run_once(closed()).is_err(), "a safety hang does not return");
    let halt = node.lock().replica.halted().cloned().expect("it halts the replica");
    assert_eq!(halt.cause, crate::replica::HaltCause::ConsensusLog);
    crate::engine_halt::reset_for_test(None);
}

/// **A block the validators certified and this node refused ends the
/// node, though the engine's channel stays open.** Upstream logs the
/// refusal and goes on running with consensus blocked; `run` hears it from
/// the watch, halts the replica (`HaltCause::Diverged`, at the height the
/// line named) and returns an error, which is the process's non-zero exit.
///
/// Mutation that bites: drop the `diverged()` branch of the loop's
/// `select!` — the loop then waits on a channel nothing writes to, the
/// timeout fires, and the replica serves its stopped ledger as healthy.
#[test]
fn a_certified_block_this_node_refused_ends_the_node_with_the_channel_open() {
    use malachitebft_app_channel::app::engine::util::value_admission::ValueAdmissionPublisher;
    use malachitebft_app_channel::app::events::TxEvent;
    use tokio::sync::mpsc;

    let (keep_open, consensus) = mpsc::channel(1);
    let channels = Channels {
        consensus,
        network: mpsc::channel(1).0,
        events: TxEvent::new(),
        requests: mpsc::channel(1).0,
        net_requests: mpsc::channel(1).0,
        sync_requests: None,
        value_admission: ValueAdmissionPublisher::new().reader(),
    };
    let cfg = crate::serve::Config {
        index: 0,
        listen_port: 0,
        peers: vec![],
        allow_unsigned: false,
        data_dir: None,
        snapshot_interval: 0,
        prune_margin_blocks: crate::replica::DEFAULT_PRUNE_MARGIN_BLOCKS,
        bind_all: false,
        cors_ports: vec![],
        trust_forwarded_for: false,
        ipv6_source_prefix: crate::serve::DEFAULT_IPV6_SOURCE_PREFIX,
        ipv6_coarse_factor: crate::serve::COARSE_SOURCE_FACTOR,
        dry_run_permits: crate::serve::default_dry_run_permits(),
        recovered_from: None,
    };
    let node = crate::serve::build(cfg, founded_state(4)).expect("a node");
    let signing = EdetSigningProvider::new(SigningKey::from_bytes(&dev_secret(0)), crate::block::DEV_CHAIN_ID.into());
    crate::engine_halt::reset_for_test(None);
    let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    let ended = rt.block_on(async {
        let loop_ = run(
            node.clone(),
            channels,
            || TEST_NOW,
            EdetAddress(0),
            signing,
            None,
            Vec::new(),
            None,
            false,
            false,
            false,
        );
        let refuse = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            crate::engine_halt::diverge_for_test(6);
            std::future::pending::<()>().await
        };
        tokio::select! {
            ended = tokio::time::timeout(Duration::from_secs(2), loop_) => ended,
            _ = refuse => unreachable!(),
        }
    });
    let ended = ended.expect("the loop returns while the engine's channel is still open");
    let why = ended.expect_err("a refused certified block is no clean exit").to_string();
    assert!(why.contains("height 6") && why.contains("refused"), "{why}");
    let halt = node.lock().replica.halted().cloned().expect("it halts the replica");
    assert_eq!((halt.cause, halt.height), (crate::replica::HaltCause::Diverged, 6));
    drop(keep_open);
    crate::engine_halt::reset_for_test(None);
}
