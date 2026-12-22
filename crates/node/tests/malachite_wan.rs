//! **A federation on a wide-area wire that jitters, stalls and drops
//! connections.** `malachite_latency.rs` puts a constant delay between
//! validators; a real path between data centres delays by a draw, pauses while
//! it retransmits, and sometimes loses the connection outright. Here every
//! ordered pair of four validators runs through `common::wan`'s relay with a
//! base delay, seeded jitter, stall bursts and, on some links, resets, and the
//! relay COUNTS what it did (`wan::Totals`) so a run that claims an impaired
//! wire shows one.
//!
//! The probes of the relay itself (no node) hold what the cluster probes lean
//! on: a stream arrives whole and in order through jitter and stalls, a reset
//! cuts a connection and the next is carried, a link that is down turns a new
//! connection away, and a cap on throughput bounds the time a burst takes.
//!
//! The cluster probes:
//!   - `a_federation_on_a_jittering_lossy_wan_commits_and_agrees`: four
//!     validators for three minutes under delay, jitter, stalls and resets.
//!     They agree at every height the polls caught AND at every height their
//!     stores hold (`common::compare_stores`), commit throughout under the
//!     stall rule of `common::Budget`, none halts, and the counters show the
//!     wire did what the test says it did (stalls, resets, redials after
//!     them, a delay drawn of at least base plus half the jitter, chunks the
//!     order rule held back);
//!   - `a_node_cut_off_for_a_minute_catches_up_through_the_lossy_links`: every
//!     link of one validator goes down for a minute while the other three keep
//!     committing; it is brought back and reaches the tip and agrees, over the
//!     same lossy links.
//!
//! What this does not show: a loss that drops bytes inside a stream (TCP does
//! not), a path whose delay changes with load, a partition that heals in
//! different places at different times.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_wan --test-threads=1
//!
//! Consensus ports 29100 and 29110, relays 29200 and 29220 (sixteen each),
//! the relay probes' relays and far ends in 29240–29339, metrics base 29400:
//! clear of every other engine harness.
#![cfg(feature = "malachite")]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

mod common;
use common::wan::{Impairment, Mesh, Stalls};
use common::{
    await_height, compare_stores, fail_stop_lines, heights, observe_for, read_status, run_cli_env, scratch, spawn_env,
    Budget, Watch, XorShift,
};

const NODES: usize = 4;

fn testnet(name: &str, consensus_base: u16) -> std::path::PathBuf {
    let home = scratch(name);
    run_cli_env(
        &["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", &NODES.to_string()],
        &[("EDET_CONSENSUS_BASE_PORT", consensus_base.to_string()), ("EDET_METRICS_BASE_PORT", "29400".to_string())],
    );
    home
}

fn height_of(home: &Path, index: usize) -> u64 {
    read_status(home, index).map(|s| s.height).unwrap_or(0)
}

/// The wire of the cluster probes: 40 ms and up to 80 more, a pause every
/// dozen seconds or so a direction, a fifth to a second and a fifth long.
fn lossy_wan(seed: u64) -> Impairment {
    Impairment {
        base: Duration::from_millis(40),
        jitter: Duration::from_millis(80),
        bytes_per_sec: None,
        stalls: Some(Stalls {
            mean_gap: Duration::from_secs(12),
            min: Duration::from_millis(200),
            max: Duration::from_millis(1200),
        }),
        seed,
    }
}

/// A far end that echoes whatever it is sent, on `port`.
fn echo(port: u16) {
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("the far end binds");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if stream.write_all(&buf[..n]).is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    });
}

/// A client of the link `0 -> 1` of a two-node mesh whose relays start at
/// `relay_base`.
fn dial(relay_base: u16) -> TcpStream {
    let stream = TcpStream::connect(("127.0.0.1", relay_base + 1)).expect("the relay accepts");
    stream.set_read_timeout(Some(Duration::from_secs(20))).expect("a read timeout");
    stream
}

/// Read until `want` bytes arrived or the stream ended.
fn read_all(stream: &mut TcpStream, want: usize) -> Vec<u8> {
    let mut got = Vec::with_capacity(want);
    let mut buf = [0u8; 4096];
    while got.len() < want {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => got.extend_from_slice(&buf[..n]),
            Err(e) => panic!("the stream stopped after {} of {want} bytes: {e}", got.len()),
        }
    }
    got
}

/// **A stream arrives whole and in order through the jitter and the stalls,
/// and the relay counts both.** Two hundred writes of 512 bytes a millisecond
/// apart go through a link that delays each chunk by 10 ms and up to 30 more
/// and pauses about every 100 ms for 20 to 60: the echo comes back the bytes
/// that went in, in the order they went in, and the counters say that chunks
/// were held behind an earlier one (the draws would have reordered them), that
/// stall windows held chunks, and that the longest delay drawn reached
/// the jitter's half.
///
/// Mutation that bites: deliver each chunk from a task of its own at its own
/// draw, instead of in the order the writer queue holds them, and the echo is
/// out of order; draw no jitter, and `max_drawn` stays at the base. (The
/// `max(previous due)` rule alone is not what keeps the order: the writer is a
/// queue, and dropping the rule changes only the schedule the counters read.)
#[test]
fn the_relay_keeps_a_stream_in_order_through_jitter_and_stalls_and_counts_them() {
    const RELAYS: u16 = 29240;
    const FAR: u16 = 29300;
    echo(FAR + 1);
    let wan = Impairment {
        base: Duration::from_millis(10),
        jitter: Duration::from_millis(30),
        bytes_per_sec: None,
        stalls: Some(Stalls {
            mean_gap: Duration::from_millis(100),
            min: Duration::from_millis(20),
            max: Duration::from_millis(60),
        }),
        seed: 7,
    };
    let mesh = Mesh::between(2, FAR, RELAYS, wan);
    let mut rng = XorShift::new(11);
    let sent: Vec<u8> = (0..200 * 512).map(|_| rng.next() as u8).collect();
    let mut stream = dial(RELAYS);
    let mut reader = stream.try_clone().expect("a second handle");
    let writer = std::thread::spawn(move || {
        for piece in sent.chunks(512) {
            reader.write_all(piece).expect("write through the relay");
            std::thread::sleep(Duration::from_millis(1));
        }
        sent
    });
    let got = read_all(&mut stream, 200 * 512);
    let sent = writer.join().expect("the writer");
    assert_eq!(got.len(), sent.len(), "every byte came back");
    assert!(got == sent, "the stream came back whole and in the order it went in");

    let t = mesh.totals();
    eprintln!("relay probe: {t:?}");
    assert!(t.held_for_order > 0, "jitter drawn out of order was held back to keep the stream's order: {t:?}");
    assert!(t.stalls > 0 && t.stalled_chunks > 0, "stall windows held chunks back: {t:?}");
    assert!(
        t.max_drawn >= wan.base + wan.jitter / 2,
        "the longest delay drawn reached base plus half the jitter: {:?}",
        t.max_drawn
    );
    assert!(t.max_held >= t.max_drawn, "a chunk is held at least as long as its draw: {t:?}");
}

/// **A reset cuts the connection through a link at both ends, and the next
/// connection is carried; a link that is down turns a new one away.**
///
/// Mutation that bites: make `reset` a no-op, and the client's read times out
/// instead of seeing the connection end; let a down link accept, and
/// `refused` stays at zero and the echo comes back through a link that was cut.
#[test]
fn a_reset_cuts_a_connection_and_a_down_link_turns_the_next_away() {
    const RELAYS: u16 = 29250;
    const FAR: u16 = 29310;
    echo(FAR + 1);
    let wan = Impairment {
        base: Duration::from_millis(5),
        jitter: Duration::ZERO,
        bytes_per_sec: None,
        stalls: None,
        seed: 3,
    };
    let mesh = Mesh::between(2, FAR, RELAYS, wan);

    let mut first = dial(RELAYS);
    first.write_all(b"before").expect("write");
    assert_eq!(read_all(&mut first, 6), b"before", "the first connection is carried");
    mesh.reset(0, 1);
    let mut byte = [0u8; 1];
    match first.read(&mut byte) {
        Ok(0) => {}
        Ok(_) => panic!("a byte came through a connection that was reset"),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
            panic!("the connection was not cut: {e}")
        }
        Err(_) => {}
    }
    assert_eq!(mesh.totals().resets, 1, "the cut was a reset: {:?}", mesh.totals());
    let mut second = dial(RELAYS);
    second.write_all(b"after").expect("write");
    assert_eq!(read_all(&mut second, 5), b"after", "the connection after the reset is carried");

    mesh.cut(1);
    assert!(matches!(second.read(&mut byte), Ok(0) | Err(_)), "a connection through a link that went down is cut");
    // The door: accepted by the kernel, closed by the relay.
    let mut third = dial(RELAYS);
    let _ = third.write_all(b"never");
    assert!(matches!(third.read(&mut byte), Ok(0) | Err(_)), "a link that is down carries nothing");
    let t = mesh.totals();
    assert_eq!((t.resets, t.cuts), (1, 1), "one reset and one cut: {t:?}");
    assert!(t.refused >= 1, "the connection to a down link was turned away: {t:?}");

    mesh.restore(1);
    let mut fourth = dial(RELAYS);
    fourth.write_all(b"back").expect("write");
    assert_eq!(read_all(&mut fourth, 4), b"back", "a link that is up again carries");
    assert_eq!(mesh.totals().connections, 3, "three connections were carried in all");
}

/// **A cap on throughput bounds how soon a burst can arrive**, whatever the
/// box: 64 KiB through a link capped at 32 KiB a second takes at least about
/// two seconds. The bound is a floor, so a slow box can only meet it later.
///
/// Mutation that bites: ignore `bytes_per_sec`, and the burst arrives in
/// milliseconds.
#[test]
fn a_cap_on_throughput_bounds_the_time_a_burst_takes() {
    const RELAYS: u16 = 29260;
    const FAR: u16 = 29320;
    echo(FAR + 1);
    let wan = Impairment {
        base: Duration::ZERO,
        jitter: Duration::ZERO,
        bytes_per_sec: Some(32 * 1024),
        stalls: None,
        seed: 5,
    };
    let mesh = Mesh::between(2, FAR, RELAYS, wan);
    let mut stream = dial(RELAYS);
    let burst = vec![0xA5u8; 64 * 1024];
    let started = Instant::now();
    let mut writer = stream.try_clone().expect("a second handle");
    let sending = burst.clone();
    let writing = std::thread::spawn(move || {
        for piece in sending.chunks(4096) {
            writer.write_all(piece).expect("write through the relay");
            std::thread::sleep(Duration::from_millis(2));
        }
    });
    let got = read_all(&mut stream, burst.len());
    writing.join().expect("the writer");
    let took = started.elapsed();
    assert!(got == burst, "the burst arrived whole");
    // The echo's answer rides the same connection back through a shaper of
    // its own, capped the same way and pipelined behind the first, so the floor
    // is one direction's two seconds.
    assert!(took >= Duration::from_millis(1800), "64 KiB at 32 KiB/s took only {took:?}");
    let t = mesh.totals();
    assert!(t.throttled > 0, "chunks queued behind the cap: {t:?}");
}

/// A cluster of four validators on `consensus_base` behind a `Mesh`.
struct Federation {
    home: std::path::PathBuf,
    mesh: Mesh,
    cluster: common::Cluster,
    live: Vec<usize>,
}

fn federate(name: &str, consensus_base: u16, relay_base: u16, wan: Impairment) -> Federation {
    let home = testnet(name, consensus_base);
    let mesh = Mesh::new(&home, NODES, consensus_base, relay_base, wan);
    let live: Vec<usize> = (0..NODES).collect();
    // No pacing: what the blocks wait for is the wire.
    let cluster = spawn_env(&home, &live, |_| Vec::new(), &[("EDET_EMPTY_BLOCK_MS", "0".to_string())]);
    Federation { home, mesh, cluster, live }
}

/// **Four validators on a wire that delays, jitters, stalls and resets agree
/// at every height and go on committing.**
///
/// Every ordered pair runs through a relay of its own: 40 ms and up to 80
/// more, seeded; each direction pauses every dozen seconds for a fifth of a
/// second to a second and a fifth; the connections of two pairs are reset
/// about every half minute, the first at twenty seconds, and the validators
/// dial again. Three minutes. Asserted:
///
///   - progress under the stall rule of `common::Budget`;
///   - agreement at every height a poll caught on two nodes, and at every
///     height two stores hold, byte for byte (`compare_stores`), after the
///     nodes are killed; at least thirty heights were compared, so the
///     agreement compared something;
///   - no node exited and none logged a halt, a safety failure or a panic;
///   - the wire did what this says it did: stalls and resets happened and a
///     link took a second connection (a validator dialed again), the longest
///     delay drawn was at least base plus half the jitter, and the order rule
///     held chunks back (the jitter would have reordered them).
///
/// Mutation that bites: set the consensus timeouts (`height_params`) to five
/// milliseconds, under the wire's forty: every round times out before the
/// proposal arrives and prevotes nil, and the cluster never commits a block
/// (`never started`). Loopback is under five milliseconds, which is why no
/// other harness here sees it.
#[test]
fn a_federation_on_a_jittering_lossy_wan_commits_and_agrees() {
    const WINDOW: Duration = Duration::from_secs(180);
    const MIN_COMPARED: usize = 30;
    let wan = lossy_wan(0x5EED_0001);
    let mut fed = federate("malachite-wan", 29100, 29200, wan);
    let (home, live) = (fed.home.clone(), fed.live.clone());
    let (home, live) = (&home, &live);
    await_height(home, live, 5, Budget::within(240))
        .unwrap_or_else(|why| panic!("the cluster never reached height 5 over the wire: {why}"));
    fed.mesh
        .start_resets(vec![(0, 1), (2, 3)], Duration::from_secs(30), 0x5EED_0002);

    // The first reset is not left to the draw: it falls at twenty seconds.
    let started = Instant::now();
    let early = observe_for(home, live, Duration::from_secs(20), Budget::STALL).unwrap_or_else(|why| panic!("{why}"));
    fed.mesh.reset(0, 1);
    // The rest of the window, and then for as long as it takes to have caught
    // the heights the comparison wants.
    let mut watch = Watch::new(home, live, Budget::STALL);
    watch
        .run_for(WINDOW.saturating_sub(started.elapsed()))
        .and_then(|()| watch.run_until_seen(600, |_, _, seen| seen.common_heights().len() >= MIN_COMPARED))
        .unwrap_or_else(|why| panic!("the federation stopped committing on the lossy wire: {why}"));
    let seen = watch.seen;
    let totals = fed.mesh.totals();
    let links = fed.mesh.links_used();
    let tops = heights(home, live);
    let exited = fed.cluster.exited();
    eprintln!(
        "wan: tops {tops:?}, {} heights seen in common, {links} links carried, {totals:?}",
        seen.common_heights().len()
    );

    assert!(early.disagreement().is_none() && seen.disagreement().is_none(), "{:?}", seen.disagreement());
    assert!(
        seen.common_heights().len() >= MIN_COMPARED,
        "only {} heights were caught on all four nodes: nothing much was compared",
        seen.common_heights().len()
    );
    assert!(exited.is_empty(), "a node exited: {exited:?}");
    for &i in live {
        assert!(fail_stop_lines(home, i).is_empty(), "node {i} stopped: {:?}", fail_stop_lines(home, i));
    }
    assert!(totals.stalls > 0 && totals.stalled_chunks > 0, "the wire never stalled: {totals:?}");
    assert!(totals.resets > 0, "no connection was ever reset: {totals:?}");
    assert!(
        totals.redials(links) > 0,
        "{} connections over {links} links: no validator dialed again after a reset: {totals:?}",
        totals.connections
    );
    assert!(
        totals.max_drawn >= wan.base + wan.jitter / 2,
        "the longest delay drawn, {:?}, never reached base plus half the jitter",
        totals.max_drawn
    );
    assert!(totals.held_for_order > 0, "the jitter never asked to reorder a stream: {totals:?}");

    drop(fed.cluster);
    match compare_stores(&fed.home, &fed.live) {
        Ok(compared) => {
            assert!(compared >= MIN_COMPARED, "only {compared} heights are held by two stores");
            eprintln!("wan: {compared} heights held by two or more stores, all byte for byte equal");
        }
        Err(split) => panic!("the stores disagree: {split}"),
    }
    let _ = std::fs::remove_dir_all(&fed.home);
}

/// **A validator cut off from the network for a minute catches up through the
/// lossy links when it returns.**
///
/// The same wire (without the resets: the cut is the reset). Every link into
/// and out of validator 3 goes down; the other three are exactly quorum and
/// keep committing under the stall rule for a minute, and the cut one commits
/// next to nothing. Then its links return, nobody is restarted, and it
/// reaches the tip the others stood at when they returned and agrees with them
/// at every height, in the polls and in the stores. Asserted from the relays:
/// connections were cut, and the validators went on dialing the closed door
/// (`refused`), so the minute was spent on a wire that was down and not on one
/// that was merely quiet.
///
/// Mutation that bites: answer every `GetDecidedValues` with nothing, and the
/// returning validator stays at the height it was cut at (`stalled`).
#[test]
fn a_node_cut_off_for_a_minute_catches_up_through_the_lossy_links() {
    const CUT: usize = 3;
    const DARK: Duration = Duration::from_secs(60);
    let wan = lossy_wan(0x5EED_0003);
    let mut fed = federate("malachite-wan-cut", 29110, 29220, wan);
    let (home, live) = (fed.home.clone(), fed.live.clone());
    let (home, live) = (&home, &live);
    await_height(home, live, 5, Budget::within(240))
        .unwrap_or_else(|why| panic!("the cluster never reached height 5 over the wire: {why}"));

    fed.mesh.cut(CUT);
    let cut_at = height_of(home, CUT);
    let others: Vec<usize> = live.iter().copied().filter(|&i| i != CUT).collect();
    let before = heights(home, &others).into_iter().max().unwrap_or(0);
    // The minute, and then for as long as the three need to have moved on.
    let mut watch = Watch::new(home, &others, Budget::STALL);
    watch
        .run_for(DARK)
        .and_then(|()| watch.run_until(120, |home, others| heights(home, others).into_iter().max() > Some(before + 5)))
        .unwrap_or_else(|why| panic!("three of four must keep committing with the fourth cut off: {why}"));
    let during = watch.seen;
    let after = heights(home, &others).into_iter().max().unwrap_or(0);
    let alone = height_of(home, CUT);
    let dark = fed.mesh.totals();
    eprintln!("cut: the others went {before} -> {after}, node {CUT} {cut_at} -> {alone}, {dark:?}");
    assert!(during.disagreement().is_none(), "{:?}", during.disagreement());
    assert!(after > before + 5, "the three kept committing through the minute: {before} -> {after}");
    assert!(alone <= cut_at + 1, "a validator cut off from every peer commits nothing: {cut_at} -> {alone}");
    assert!(dark.cuts > 0, "no connection was cut: {dark:?}");
    assert!(dark.refused > 0, "the validators never dialed the closed door: {dark:?}");

    fed.mesh.restore(CUT);
    let tip = heights(home, &others).into_iter().max().unwrap_or(0);
    await_height(home, &[CUT], tip, Budget::within(240))
        .unwrap_or_else(|why| panic!("the returned validator must catch up to {tip} on its own: {why}"));
    let mut watch = Watch::new(home, live, Budget::STALL);
    watch
        .run_for(Duration::from_secs(20))
        .and_then(|()| watch.run_until_seen(120, |_, _, seen| seen.common_heights().iter().any(|&h| h > tip)))
        .unwrap_or_else(|why| panic!("the federation stopped after the return: {why}"));
    let seen = watch.seen;
    assert!(seen.disagreement().is_none(), "{:?}", seen.disagreement());
    assert!(
        seen.common_heights().iter().any(|&h| h > tip),
        "after the return the four were never seen together past the tip {tip} the others stood at: {:?}",
        seen.common_heights()
    );
    let totals = fed.mesh.totals();
    eprintln!("cut: after the return {totals:?}");
    assert!(totals.stalls > 0, "the links the node returned through never stalled: {totals:?}");
    assert!(fed.cluster.exited().is_empty(), "a node exited");
    for &i in &fed.live {
        assert!(fail_stop_lines(&fed.home, i).is_empty(), "node {i} stopped: {:?}", fail_stop_lines(&fed.home, i));
    }

    let (home, live) = (fed.home.clone(), fed.live.clone());
    drop(fed.cluster);
    match compare_stores(&home, &live) {
        Ok(compared) => {
            assert!(
                compared as u64 >= tip.saturating_sub(5),
                "only {compared} heights are held by two stores (tip {tip})"
            );
            eprintln!("cut: {compared} heights held by two or more stores, all byte for byte equal");
        }
        Err(split) => panic!("the stores disagree: {split}"),
    }
    let _ = std::fs::remove_dir_all(&home);
}
