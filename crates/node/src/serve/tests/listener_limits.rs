//! Tests of the bounds `serve::ListenerLimits` puts on what a client connection may hold: a
//! silent socket is cut at the header timeout, a stalled body at the body timeout with 408,
//! a request held past its time answers 408, a connection past the cap waits for a place,
//! and an idle one is closed at the idle bound. Every socket costs a descriptor, and a
//! process out of them fails its next append.

use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::serve::core::{source_key, READ_BUCKET_CAPACITY};
use crate::serve::ListenerLimits;

use super::start_limited;

/// Read from `sock` until the node closes it, for at most `within`.
/// `Some(bytes read)` once closed, `None` while it is still open.
async fn read_until_closed(sock: &mut TcpStream, within: Duration) -> Option<Vec<u8>> {
    let mut all = Vec::new();
    let deadline = Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let mut buf = [0u8; 512];
        match tokio::time::timeout(left, sock.read(&mut buf)).await {
            Err(_) => return None,
            Ok(Ok(0)) | Ok(Err(_)) => return Some(all),
            Ok(Ok(n)) => all.extend_from_slice(&buf[..n]),
        }
    }
}

fn status_of(answer: &[u8]) -> Option<u16> {
    String::from_utf8_lossy(answer)
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
}

async fn health_within(port: u16, within: Duration) -> bool {
    let client = reqwest::Client::new();
    matches!(
        tokio::time::timeout(within, client.get(format!("http://127.0.0.1:{port}/health")).send()).await,
        Ok(Ok(r)) if r.status().is_success()
    )
}

/// Twice the cap of sockets that never speak are all cut at the header
/// timeout, and the listener then answers a fresh request at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_sockets_are_cut_at_the_header_timeout() {
    let limits = ListenerLimits::for_test();
    let (_node, port) = start_limited(limits).await;
    let mut socks = Vec::new();
    for _ in 0..2 * limits.max_connections {
        socks.push(TcpStream::connect(("127.0.0.1", port)).await.expect("connect"));
    }
    for (i, sock) in socks.iter_mut().enumerate() {
        assert!(
            read_until_closed(sock, Duration::from_secs(8)).await.is_some(),
            "socket {i} that never spoke is still open after the header timeout"
        );
    }
    assert!(health_within(port, Duration::from_secs(1)).await, "a fresh /health answers within a second");
}

/// A body fed a byte every two seconds is cut with 408 at the body timeout,
/// before any charge: the source's bucket, its clock stopped, holds every
/// token it held, so the whole capacity is still there to spend.
///
/// Mutation that bites: charge the source in `read_rate_limit` ahead of
/// the body read; the cut body has spent a token and the last of the
/// capacity is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_body_is_cut_with_408_at_the_body_timeout() {
    let limits = ListenerLimits::for_test();
    let (node, port) = start_limited(limits).await;
    node.lock().freeze_limiters();
    let mut sock = TcpStream::connect(("127.0.0.1", port)).await.expect("connect");
    let head = format!(
        "POST /tx HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Content-Length: 4096\r\n\r\n"
    );
    sock.write_all(head.as_bytes()).await.expect("head");
    let started = Instant::now();
    let mut answer = Vec::new();
    let mut buf = [0u8; 512];
    loop {
        tokio::select! {
            n = sock.read(&mut buf) => {
                match n {
                    Ok(0) | Err(_) => break,
                    Ok(n) => answer.extend_from_slice(&buf[..n]),
                }
            }
            _ = tokio::time::sleep(Duration::from_secs(2)) => {
                let _ = sock.write_all(b"x").await;
            }
        }
        if !answer.is_empty() || started.elapsed() > Duration::from_secs(7) {
            break;
        }
    }
    assert_eq!(status_of(&answer), Some(408), "the stalled body answers 408: {:?}", String::from_utf8_lossy(&answer));
    assert!(started.elapsed() < Duration::from_secs(3), "cut at the body timeout, not later: {:?}", started.elapsed());
    let source = source_key(std::net::IpAddr::from([127, 0, 0, 1]), 64);
    let capacity = READ_BUCKET_CAPACITY;
    assert!(node.lock().allow_read_cost(&source, capacity - 1.0), "the bucket admits all but one token");
    assert!(node.lock().allow_read_cost(&source, 1.0), "and the last token is there: the cut body spent none");
    assert!(!node.lock().allow_read_cost(&source, 1.0), "and nothing more");
}

/// A request whose body keeps arriving, each piece inside the body timeout,
/// is held past the request bound and answers 408 at it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_held_past_its_time_answers_408() {
    let limits = ListenerLimits::for_test();
    let (_node, port) = start_limited(limits).await;
    let mut sock = TcpStream::connect(("127.0.0.1", port)).await.expect("connect");
    let head = format!(
        "POST /tx HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Content-Length: 4096\r\n\r\n"
    );
    sock.write_all(head.as_bytes()).await.expect("head");
    let started = Instant::now();
    let mut answer = Vec::new();
    let mut buf = [0u8; 512];
    while answer.is_empty() && started.elapsed() < Duration::from_secs(8) {
        tokio::select! {
            n = sock.read(&mut buf) => {
                match n {
                    Ok(0) | Err(_) => break,
                    Ok(n) => answer.extend_from_slice(&buf[..n]),
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(400)) => {
                let _ = sock.write_all(b"x").await;
            }
        }
    }
    assert_eq!(status_of(&answer), Some(408), "the held request answers 408: {:?}", String::from_utf8_lossy(&answer));
    assert!(
        started.elapsed() >= Duration::from_millis(2500) && started.elapsed() < Duration::from_secs(5),
        "answered at the request bound: {:?}",
        started.elapsed()
    );
}

/// A connection past the cap waits for a place and is served when one frees.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_past_the_cap_waits_for_a_place() {
    let limits =
        ListenerLimits { max_connections: 2, header_read: Duration::from_secs(30), ..ListenerLimits::for_test() };
    let (_node, port) = start_limited(limits).await;
    let held = [
        TcpStream::connect(("127.0.0.1", port)).await.expect("connect"),
        TcpStream::connect(("127.0.0.1", port)).await.expect("connect"),
    ];
    // Let the accept loop take both.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!health_within(port, Duration::from_millis(800)).await, "the third connection waits at the cap");
    drop(held);
    assert!(health_within(port, Duration::from_secs(3)).await, "and is served once places free");
}

/// A connection that carried a request and then goes quiet is closed at the
/// idle bound, which here is tighter than the header timeout.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quiet_connection_is_closed_at_the_idle_bound() {
    let limits = ListenerLimits {
        header_read: Duration::from_secs(30),
        idle: Duration::from_secs(1),
        ..ListenerLimits::for_test()
    };
    let (_node, port) = start_limited(limits).await;
    let mut sock = TcpStream::connect(("127.0.0.1", port)).await.expect("connect");
    sock.write_all(format!("GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes())
        .await
        .expect("request");
    let started = Instant::now();
    let answer = read_until_closed(&mut sock, Duration::from_secs(5)).await;
    let answer = answer.expect("the quiet connection is closed");
    assert_eq!(status_of(&answer), Some(200));
    assert!(started.elapsed() < Duration::from_secs(4), "closed at the idle bound: {:?}", started.elapsed());
}
