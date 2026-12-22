//! Tests of the bounds `serve::ListenerLimits` puts on what a client connection may hold: a
//! silent socket is cut at the header timeout, a stalled body at the body timeout with 408,
//! a request held past its time answers 408, a connection past the cap waits for a place,
//! and an idle one is closed at the idle bound. Every socket costs a descriptor, and a
//! process out of them fails its next append.
//!
//! No test here reads how long a thing took against a ceiling. Each sets the one bound it is
//! about to a second and every other to `FAR`, so the cut it sees can only be that bound's,
//! and waits for it as long as `NEVER` allows; the one duration asserted is a floor, which a
//! slow machine only clears by more.

use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::serve::core::{source_key, READ_BUCKET_CAPACITY};
use crate::serve::ListenerLimits;

use super::{start_limited, NEVER};

/// A bound no test here waits for: the limit a test is not about, set where it
/// cannot be what cut the connection.
const FAR: Duration = Duration::from_secs(3600);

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
/// timeout, the only bound within reach, and the listener then answers a
/// fresh request: the places are free again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_sockets_are_cut_at_the_header_timeout() {
    let limits = ListenerLimits { request: FAR, body: FAR, idle: FAR, ..ListenerLimits::for_test() };
    let (_node, port) = start_limited(limits).await;
    let mut socks = Vec::new();
    for _ in 0..2 * limits.max_connections {
        socks.push(TcpStream::connect(("127.0.0.1", port)).await.expect("connect"));
    }
    for (i, sock) in socks.iter_mut().enumerate() {
        assert!(
            read_until_closed(sock, NEVER).await.is_some(),
            "socket {i} that never spoke is still open after the header timeout"
        );
    }
    assert!(health_within(port, NEVER).await, "a fresh /health is answered once they are cut");
}

/// A body fed a byte every two seconds is cut with 408 at the body timeout,
/// the only bound within reach, before any charge: the source's bucket, its clock stopped, holds every
/// token it held, so the whole capacity is still there to spend.
///
/// Mutation that bites: charge the source in `read_rate_limit` ahead of
/// the body read; the cut body has spent a token and the last of the
/// capacity is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_body_is_cut_with_408_at_the_body_timeout() {
    let limits = ListenerLimits { header_read: FAR, request: FAR, idle: FAR, ..ListenerLimits::for_test() };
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
        if !answer.is_empty() || started.elapsed() > NEVER {
            break;
        }
    }
    assert_eq!(status_of(&answer), Some(408), "the stalled body answers 408: {:?}", String::from_utf8_lossy(&answer));
    let source = source_key(std::net::IpAddr::from([127, 0, 0, 1]), 64);
    let capacity = READ_BUCKET_CAPACITY;
    assert!(node.lock().reads.allow_read_cost(&source, capacity - 1.0), "the bucket admits all but one token");
    assert!(node.lock().reads.allow_read_cost(&source, 1.0), "and the last token is there: the cut body spent none");
    assert!(!node.lock().reads.allow_read_cost(&source, 1.0), "and nothing more");
}

/// A request whose body keeps arriving is held past the request bound, the
/// only bound within reach, and answers 408 at it and not before: the clock
/// here starts before the head is sent, so the node's own started no earlier.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_held_past_its_time_answers_408() {
    let limits = ListenerLimits { header_read: FAR, body: FAR, idle: FAR, ..ListenerLimits::for_test() };
    let (_node, port) = start_limited(limits).await;
    let mut sock = TcpStream::connect(("127.0.0.1", port)).await.expect("connect");
    let head = format!(
        "POST /tx HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Content-Length: 4096\r\n\r\n"
    );
    let started = Instant::now();
    sock.write_all(head.as_bytes()).await.expect("head");
    let mut answer = Vec::new();
    let mut buf = [0u8; 512];
    while answer.is_empty() && started.elapsed() < NEVER {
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
    assert!(started.elapsed() >= limits.request, "answered before the request bound: {:?}", started.elapsed());
}

/// A connection past the cap waits for a place and is served when one frees.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_past_the_cap_waits_for_a_place() {
    let limits = ListenerLimits { max_connections: 2, header_read: FAR, ..ListenerLimits::for_test() };
    let (_node, port) = start_limited(limits).await;
    let held = [
        TcpStream::connect(("127.0.0.1", port)).await.expect("connect"),
        TcpStream::connect(("127.0.0.1", port)).await.expect("connect"),
    ];
    // Let the accept loop take both.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!health_within(port, Duration::from_millis(800)).await, "the third connection waits at the cap");
    drop(held);
    assert!(health_within(port, NEVER).await, "and is served once places free");
}

/// A connection that carried a request and then goes quiet is closed at the
/// idle bound, the only bound within reach.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quiet_connection_is_closed_at_the_idle_bound() {
    let limits = ListenerLimits {
        header_read: FAR,
        request: FAR,
        body: FAR,
        idle: Duration::from_secs(1),
        ..ListenerLimits::for_test()
    };
    let (_node, port) = start_limited(limits).await;
    let mut sock = TcpStream::connect(("127.0.0.1", port)).await.expect("connect");
    sock.write_all(format!("GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes())
        .await
        .expect("request");
    let answer = read_until_closed(&mut sock, NEVER).await;
    let answer = answer.expect("the quiet connection is closed");
    assert_eq!(status_of(&answer), Some(200));
}
