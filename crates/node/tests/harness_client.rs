//! **The harnesses' HTTP client reads after a wait that blocked its thread.**
//!
//! A node closes a connection that has begun no request within its header
//! timeout, and a harness's waits block the one thread its runtime has. A
//! client that pooled the connection writes the next request into a socket
//! the server already closed. Here a server stands in for the node, closing
//! each connection 100 ms after answering, and the wait blocks for 300 ms.

#![cfg(feature = "serve")]

mod common;

use std::io::{Read, Write};
use std::time::Duration;

/// A server on a free loopback port that answers one request a connection
/// and closes it `close_after` later.
fn closing_server(close_after: Duration) -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let port = listener.local_addr().expect("its address").port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            std::thread::spawn(move || {
                let (mut head, mut buf) = (Vec::new(), [0u8; 1024]);
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let _ = stream
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\ncontent-type: application/json\r\n\r\n{}");
                std::thread::sleep(close_after);
            });
        }
    });
    port
}

/// Mutation that bites: `common::client` returning `reqwest::Client::new()`
/// (every read after the wait fails).
#[tokio::test]
async fn a_harness_client_reads_after_a_blocked_wait_outlived_the_connection() {
    let port = closing_server(Duration::from_millis(100));
    let client = common::client();
    let mut failed = Vec::new();
    for round in 0..10 {
        client
            .get(format!("http://127.0.0.1:{port}/health"))
            .send()
            .await
            .expect("the first read");
        // What `await_height` does between two reads.
        std::thread::sleep(Duration::from_millis(300));
        if let Err(e) = client.get(format!("http://127.0.0.1:{port}/network")).send().await {
            failed.push(format!("round {round}: {e}"));
        }
    }
    assert!(failed.is_empty(), "reads after the wait failed: {failed:?}");
}

/// **A wait on a port ends when the process that should serve it does**, with
/// what its log ends on, and not when a clock runs out: a node that refused to
/// start is told from one that is slow to.
///
/// Mutation that bites: make `common::ended` answer `None`. The wait goes on
/// past the minute this probe gives it.
#[tokio::test]
async fn a_wait_on_a_port_ends_with_the_process_that_should_serve_it() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("a free port")
        .port();
    let log = common::scratch("harness-wait").with_extension("log");
    std::fs::write(&log, "refusing to start: the reason\n").expect("a log");
    let mut child = std::process::Command::new(common::bin())
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn edet-node");
    common::serving(&["--client-port".into(), port.to_string()], &child, Some(log.clone()));
    let wait = tokio::spawn(async move { common::await_health(&common::client(), &[port]).await });
    let ended = tokio::time::timeout(Duration::from_secs(60), wait)
        .await
        .expect("the wait went on over a process that had ended");
    let _ = child.wait();
    let _ = std::fs::remove_file(&log);
    let said = *ended
        .expect_err("nothing served the port")
        .into_panic()
        .downcast::<String>()
        .expect("a message");
    assert!(said.contains("exited before") && said.contains("the reason"), "{said}");
}

/// **A budget is spent in blocks and seconds both, a stall in neither**: a
/// chain that commits slower than a block a second is not `slow` for the
/// seconds it took, one that commits faster is not `slow` for its blocks, and
/// one that stops is `stalled`.
///
/// Mutation that bites: drop either half of the ceiling's condition in
/// `Patience::spent`.
#[test]
fn a_budget_is_spent_in_blocks_and_seconds_both() {
    use common::{Budget, Patience, Wait};
    let second = Duration::from_secs(1);
    let budget = Budget { stall: 60 * second, ceiling: second };

    let mut slow_box = Patience::new(budget);
    assert_eq!(slow_box.spent(&[7]), None);
    std::thread::sleep(second + Duration::from_millis(100));
    assert_eq!(slow_box.spent(&[7]), None, "the seconds went and no block came: the box is slow, not the chain");
    let spent = slow_box.spent(&[8]);
    assert!(matches!(spent, Some(Wait::Slow { blocks: 1, .. })), "both are spent: {spent:?}");

    let mut fast_chain = Patience::new(Budget { stall: 60 * second, ceiling: 30 * second });
    assert_eq!(fast_chain.spent(&[0]), None);
    assert_eq!(fast_chain.spent(&[500]), None, "the blocks came at once: the seconds have not gone");

    let mut stopped = Patience::new(Budget { stall: second, ceiling: 60 * second });
    assert_eq!(stopped.spent(&[3, 3]), None);
    std::thread::sleep(second + Duration::from_millis(100));
    let why = stopped.spent(&[3, 3]);
    assert!(matches!(why, Some(Wait::Stalled { .. })), "nothing moved: {why:?}");

    let mut unborn = Patience::new(Budget { stall: second, ceiling: 60 * second });
    std::thread::sleep(second + Duration::from_millis(100));
    let why = unborn.spent(&[0, 0]);
    assert!(matches!(why, Some(Wait::NeverStarted { .. })), "nothing was ever committed: {why:?}");
}
