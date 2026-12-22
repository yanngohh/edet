//! **A validator whose consensus log fails publishes nothing further, halts,
//! and is not handed to a restart** (`engine_halt`).
//!
//! A running solo validator has `/dev/full` swapped under its consensus WAL's
//! file descriptor, so every later append fails, as on a full disk, and
//! nothing else in the process is touched: the block store keeps its
//! disk. Upstream hangs the task whose append failed and stops the node's
//! actors; this node must then answer as halted, and its app loop must not
//! return, since a returned loop is a process exit that a supervisor restarts.
//!
//! The race with messages already in flight is closed by height: `k` is the
//! committed height read after the swap, so every message of height `k + 2`
//! or later was appended after it and failed, and none may appear.
//!
//! **A validator whose block store fails halts the same way.** `/dev/full`
//! under the block log's descriptor (`edet-store/wal.bin`) fails the append of
//! the next decided block after it was applied in place: `/head` then answers
//! 503 with the height it could not write, rather than serving the block that
//! is on no disk.
//!
//! Its own binary, so the watch's subscriber is the process's.
#![cfg(all(feature = "malachite", target_os = "linux"))]

mod common;

use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use edet_node::engine_node::{write_solo_home_on, EdetApp};
use edet_node::replica::HaltCause;
use malachitebft_app_channel::app::engine::util::events::Event;

const CONSENSUS_PORT: usize = 28931;
const STORE_CONSENSUS_PORT: usize = 28930;

/// The descriptor this process holds on `path`.
fn fd_of(path: &Path) -> i32 {
    let want = path.canonicalize().expect("the WAL exists");
    std::fs::read_dir("/proc/self/fd")
        .expect("procfs")
        .filter_map(|e| e.ok())
        .find(|e| std::fs::read_link(e.path()).is_ok_and(|p| p == want))
        .and_then(|e| e.file_name().to_str()?.parse().ok())
        .unwrap_or_else(|| panic!("no descriptor open on {}", want.display()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_validator_whose_consensus_log_fails_halts_and_publishes_nothing_further() {
    edet_node::engine_halt::install().expect("the only subscriber in this binary");

    let home = std::env::temp_dir().join(format!("edet-malachite-wal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    write_solo_home_on(&home, 1, CONSENSUS_PORT).expect("write the solo home");
    let handle = EdetApp::at(home.clone(), None).start_embedded().await.expect("the node starts");

    let published: std::sync::Arc<Mutex<Vec<u64>>> = Default::default();
    let mut events = handle.tx_event.subscribe();
    let sink = published.clone();
    tokio::spawn(async move {
        while let Ok(event) = events.recv().await {
            if let Event::Published(msg) = event {
                sink.lock().unwrap().push(msg.height().as_u64());
            }
        }
    });

    let height = || handle.node.lock().replica.height;
    let deadline = Instant::now() + common::HANG;
    while height() < 3 {
        assert!(Instant::now() < deadline, "the solo validator commits (height {})", height());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!published.lock().unwrap().is_empty(), "fixture: the validator publishes what it signs");

    // The disk fills under the consensus log, and only under it.
    let full = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/full")
        .expect("/dev/full");
    let wal = fd_of(&home.join("wal/consensus.wal"));
    assert_eq!(unsafe { libc::dup2(full.as_raw_fd(), wal) }, wal, "dup2");
    let k = height();

    // The halt lands within a height. Without the watch the node halts
    // nothing and its app loop returns; without upstream's hang the node goes
    // on publishing at `k + 2`. A few seconds past the halt, or the first sign
    // of either, ends the wait.
    let halted = || handle.node.lock().replica.halted().cloned();
    let deadline = Instant::now() + common::HANG;
    let mut settled: Option<Instant> = None;
    let went_on = || handle.app.is_finished() || published.lock().unwrap().iter().any(|&h| h >= k + 2);
    while Instant::now() < deadline && !went_on() && settled.is_none_or(|t| t.elapsed() < Duration::from_secs(4)) {
        if settled.is_none() && halted().is_some() {
            settled = Some(Instant::now());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let late: Vec<u64> = published.lock().unwrap().iter().copied().filter(|&h| h >= k + 2).collect();
    let reached = height();
    let halt = halted();
    let reason = edet_node::engine_halt::safety_failure();
    let loop_ended = handle.app.is_finished();
    edet_node::engine_halt::stop_on_purpose();
    let _ = handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&home);

    assert!(
        late.is_empty(),
        "published {} message(s) at heights >= {} whose log append had failed (committed up to {reached})",
        late.len(),
        k + 2
    );
    let halt = halt.expect("the node halted");
    assert_eq!(halt.cause, HaltCause::ConsensusLog, "on its consensus log: {halt:?}");
    assert!(reason.is_some_and(|r| r.contains("wal")), "with upstream's reason: {:?}", halt.reason);
    assert!(!loop_ended, "and the app loop did not return, which would be a process exit a supervisor restarts");
    assert!(reached <= k + 1, "consensus went no further than the height in flight (k = {k}, reached {reached})");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_validator_whose_block_store_fails_halts_and_answers_503() {
    let _ = edet_node::engine_halt::install();

    let home = std::env::temp_dir().join(format!("edet-malachite-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    write_solo_home_on(&home, 1, STORE_CONSENSUS_PORT).expect("write the solo home");
    let handle = EdetApp::at(home.clone(), None).start_embedded().await.expect("the node starts");

    let height = || handle.node.lock().replica.height;
    let deadline = Instant::now() + common::HANG;
    while height() < 3 {
        assert!(Instant::now() < deadline, "the solo validator commits (height {})", height());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // The client surface of the node the engine drives, on a port of its own.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let router = edet_node::serve::client_router(handle.node.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, router.into_make_service_with_connect_info::<std::net::SocketAddr>()).await;
    });
    let client = common::client();
    let head = format!("http://127.0.0.1:{port}/head");
    assert!(
        client.get(&head).send().await.expect("get").status().is_success(),
        "fixture: a healthy node answers /head"
    );

    // The disk fills under the block store, and only under it.
    let full = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/full")
        .expect("/dev/full");
    let wal = fd_of(&home.join("edet-store/wal.bin"));
    assert_eq!(unsafe { libc::dup2(full.as_raw_fd(), wal) }, wal, "dup2");

    let halted = || handle.node.lock().replica.halted().cloned();
    let deadline = Instant::now() + common::HANG;
    while halted().is_none() {
        assert!(Instant::now() < deadline, "the node never halted (height {})", height());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let halt = halted().expect("halted");
    let res = client.get(&head).send().await.expect("get");
    let status = res.status();
    let body: serde_json::Value = res.json().await.expect("json");
    edet_node::engine_halt::stop_on_purpose();
    let _ = handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&home);

    assert_eq!(halt.cause, HaltCause::Store, "on its block store: {halt:?}");
    assert_eq!(status, reqwest::StatusCode::SERVICE_UNAVAILABLE, "/head answers 503: {body}");
    assert_eq!(body["halted_at_height"], halt.height, "and names the height it could not write: {body}");
}
