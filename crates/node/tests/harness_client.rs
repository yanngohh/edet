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
