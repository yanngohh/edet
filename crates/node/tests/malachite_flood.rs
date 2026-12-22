//! **The consensus port holds against connections that never identify.**
//!
//! Every validator but the highest-id one DIALS it (`split_by_dialer`), so the
//! highest-id validator's port is the one every other validator must reach,
//! and the one a stranger who opens connections and says nothing starves. The
//! gate that names peers by id acts when a peer identifies itself
//! (`persistent_peers_only`), so a connection that never does is never
//! refused; what bounds it is the transport's own limits, which upstream sizes
//! from the peer counts and the per-address cap (`load_config`).
//!
//! Four validators found a chain. A flooder with four source addresses opens
//! sixty raw TCP connections from each to the highest-id validator and holds
//! them silent, reconnecting whenever one is closed, while the chain commits
//! and one validator is killed and started again:
//!
//!   - the port admits at most `max_connections_per_ip` (5) silent
//!     connections from one address;
//!   - the chain keeps committing, and the restarted validator rejoins within
//!     60 s AND is identified again by the flooded validator within 30 s: the
//!     transport's pending-connection limit was the flood's to fill, and a
//!     reconnect throttle on the restarted validator's address would have
//!     refused it for 30 s;
//!   - a flood from eight addresses holds five from each, forty, more than the
//!     thirty-two places a transport sized to the set would have: the
//!     transport keeps upstream's two hundred, which take forty addresses to
//!     fill, and the chain keeps committing;
//!   - a silent connection is closed by the port ten seconds after it opened
//!     (libp2p's `TransportTimeout` under the swarm, `DEFAULT_CONNECTION_TIMEOUT`):
//!     the pinned upstream offers the application no close for a connection
//!     that has not identified (`engine_halt::tests::the_pin_offers_no_close_for_a_connection_that_has_not_identified`),
//!     so this timeout is what ends the ones that never complete the handshake.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_flood
//!
//! Consensus ports 28500–28503, metrics 29930–29933: clear of every other
//! engine harness. The flooder's source addresses are 127.0.0.2–127.0.0.5,
//! which Linux routes to the loopback interface without configuration.
#![cfg(feature = "malachite")]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use edet_node::block::{hex32, pubkey_of, unhex32};
use edet_node::engine_halt::DEFAULT_LOG_FILTER;
use edet_node::engine_node::peer_id_of_public;
use tokio::io::AsyncReadExt;
use tokio::net::TcpSocket;

mod common;
use common::{
    await_height, heights, node_log, run_cli, run_cli_out, scratch, spawn_env, spawn_with, Budget, Cluster, HANG,
};

const CHAIN_ID: &str = "edet-flood-test";
/// The validator with the highest peer id, which every other dials.
const FLOODED: usize = 3;
/// The validator killed and started again: the lowest id, which dials all.
const RESTARTED: usize = 0;
const BASE: u16 = 28500;
const METRICS: u16 = 29930;
/// Upstream's cap on inbound connections from one address, which `load_config`
/// leaves alone.
const PER_ADDRESS_CAP: usize = 5;
/// What the flooder opens from each of its addresses: more than the cap and
/// more than upstream's own default of fifty an address.
const PER_SOURCE: usize = 60;
const SOURCES: [Ipv4Addr; 8] = [
    Ipv4Addr::new(127, 0, 0, 2),
    Ipv4Addr::new(127, 0, 0, 3),
    Ipv4Addr::new(127, 0, 0, 4),
    Ipv4Addr::new(127, 0, 0, 5),
    Ipv4Addr::new(127, 0, 0, 6),
    Ipv4Addr::new(127, 0, 0, 7),
    Ipv4Addr::new(127, 0, 0, 8),
    Ipv4Addr::new(127, 0, 0, 9),
];
/// What a transport sized to a set of four and four beside it would admit
/// before a peer has identified itself (four times the eight), and what
/// `load_config` does not do: upstream's fifty makes it two hundred.
const SIZED_TO_THE_SET: usize = 4 * (4 + 4);
/// A connection is "held" once it has lived this long: the port refuses a
/// connection over the cap at once, so one that outlived it was admitted.
const HELD_AFTER: Duration = Duration::from_millis(1500);

fn member_secret(i: usize) -> [u8; 32] {
    let mut s = [0xD0u8; 32];
    s[0] = i as u8;
    s
}

fn keygen(file: &Path) -> String {
    run_cli_out(&["malachite", "keygen", "--out", file.to_str().unwrap()])
        .lines()
        .map(str::trim)
        .find(|l| l.len() == 64 && l.chars().all(|c| c.is_ascii_hexdigit()))
        .expect("keygen prints the public half as a 64-hex line")
        .to_string()
}

fn peer_entry(i: usize, consensus_hex: &str) -> String {
    let id = peer_id_of_public(&unhex32(consensus_hex).expect("64 hex")).expect("a key");
    format!("/ip4/127.0.0.1/tcp/{}/p2p/{id}", BASE as usize + i)
}

fn init(home: &Path, genesis: &Path, i: usize, peers: &[String]) {
    let home_i = home.join(i.to_string());
    let key = home.join(format!("key{i}.json"));
    let listen = format!("/ip4/127.0.0.1/tcp/{}", BASE as usize + i);
    let metrics = (METRICS as usize + i).to_string();
    let joined = peers.join(",");
    run_cli(&[
        "malachite",
        "init",
        "--home",
        home_i.to_str().unwrap(),
        "--genesis",
        genesis.to_str().unwrap(),
        "--key",
        key.to_str().unwrap(),
        "--listen",
        &listen,
        "--peers",
        &joined,
        "--metrics-port",
        &metrics,
    ]);
}

/// `genesis init` for the four validators and their seed, with `extra` flags.
fn genesis_args(out: &Path, consensus_hex: &[String], extra: &[&str]) -> Vec<String> {
    let mut args: Vec<String> = ["genesis", "init", "--chain-id", CHAIN_ID, "--out", out.to_str().unwrap()]
        .map(String::from)
        .to_vec();
    let keys = out.parent().expect("the genesis's directory");
    for (i, ck) in consensus_hex.iter().enumerate() {
        let member = pubkey_of(&member_secret(i));
        let proof = common::prove_founder(&keys.join(format!("key{i}.json")), CHAIN_ID, &member);
        args.extend(["--validator".into(), format!("{i}:{}:{ck}:1:{proof}", hex32(&member))]);
    }
    for spec in ["0:5000", "1:5000", "2:100", "3:100"] {
        args.extend(["--seed-member".into(), spec.into()]);
    }
    args.extend(extra.iter().map(|a| a.to_string()));
    args
}

/// What one source address of the flooder saw.
#[derive(Default)]
struct Source {
    /// Connections open now that outlived `HELD_AFTER`.
    held: AtomicUsize,
    /// The most there ever were at once.
    peak: AtomicUsize,
    /// How long each held connection lived before the port closed it.
    lived: Mutex<Vec<Duration>>,
}

/// The flooder: `PER_SOURCE` raw TCP connections from each source address to
/// one port, each held silent (nothing is ever written) and opened again as
/// soon as the port closes it. A connection the port closes at once is opened
/// again after a pause, so a refused flood is a trickle and not a spin.
struct Flood {
    stop: Arc<AtomicBool>,
    sources: Vec<Arc<Source>>,
}

impl Flood {
    fn start(target: SocketAddr, from: &[Ipv4Addr], per_source: usize) -> Flood {
        let stop = Arc::new(AtomicBool::new(false));
        let mut sources = Vec::new();
        for &ip in from {
            let source = Arc::new(Source::default());
            sources.push(source.clone());
            for _ in 0..per_source {
                tokio::spawn(hold(ip, target, source.clone(), stop.clone()));
            }
        }
        Flood { stop, sources }
    }

    fn peaks(&self) -> Vec<usize> {
        self.sources.iter().map(|s| s.peak.load(Ordering::SeqCst)).collect()
    }

    fn held(&self) -> usize {
        self.sources.iter().map(|s| s.held.load(Ordering::SeqCst)).sum()
    }

    fn lifetimes(&self) -> Vec<Duration> {
        self.sources
            .iter()
            .flat_map(|s| s.lived.lock().unwrap_or_else(|e| e.into_inner()).clone())
            .collect()
    }
}

impl Drop for Flood {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

async fn hold(from: Ipv4Addr, to: SocketAddr, source: Arc<Source>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::SeqCst) {
        let socket = TcpSocket::new_v4().expect("a socket");
        socket
            .bind(SocketAddr::new(IpAddr::V4(from), 0))
            .unwrap_or_else(|e| panic!("bind {from}: {e} (Linux routes all of 127.0.0.0/8 to loopback)"));
        let Ok(Ok(mut stream)) = tokio::time::timeout(Duration::from_secs(5), socket.connect(to)).await else {
            tokio::time::sleep(Duration::from_millis(250)).await;
            continue;
        };
        let opened = Instant::now();
        let mut held = false;
        let mut buf = [0u8; 512];
        let mut watch = tokio::time::interval(Duration::from_millis(200));
        loop {
            tokio::select! {
                // Whatever the port says is read and dropped; a close ends it.
                read = stream.read(&mut buf) => {
                    if matches!(read, Ok(0) | Err(_)) {
                        break;
                    }
                }
                _ = watch.tick() => {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    if !held && opened.elapsed() >= HELD_AFTER {
                        held = true;
                        let now = source.held.fetch_add(1, Ordering::SeqCst) + 1;
                        source.peak.fetch_max(now, Ordering::SeqCst);
                    }
                }
            }
        }
        if held {
            source.held.fetch_sub(1, Ordering::SeqCst);
            if !stop.load(Ordering::SeqCst) {
                source.lived.lock().unwrap_or_else(|e| e.into_inner()).push(opened.elapsed());
            }
        } else if !stop.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

/// **A flood of silent connections to the highest-id validator does not stop
/// the chain, does not keep a restarted validator out, and is admitted five
/// to an address.**
///
/// Mutations that bite, each against the harness alone:
///   - `load_config` sets `max_connections_per_ip` to `num_inbound_peers`:
///     the port admits fifty from one address and the first assertion names
///     it;
///   - `load_config` sizes `num_inbound_peers` to the set: eight addresses
///     hold no more than thirty-two silent connections, the places of a set
///     of four;
///   - `load_config` stops zeroing `ip_throttle_duration`: the flooded
///     validator logs `reconnect too soon` for the restarted one's address
///     and does not identify it for thirty seconds.
///
/// Were the cap `num_inbound_peers`, the first assertion would fail with fifty
/// held from each address, and with it set aside the flooded validator would
/// never identify the restarted one: two hundred silent connections fill its
/// transport.
#[tokio::test]
async fn a_flood_of_silent_connections_does_not_keep_a_validator_out() {
    let home = scratch("malachite-flood");
    std::fs::create_dir_all(&home).expect("scratch home");

    // Four keys in peer-id order: validator 3 has the highest id, so each of
    // the others dials it (`split_by_dialer`), and validator 0 dials all.
    let mut drawn: Vec<(PathBuf, String)> = (0..4)
        .map(|n| {
            let file = home.join(format!("draw{n}.json"));
            let hex = keygen(&file);
            (file, hex)
        })
        .collect();
    drawn.sort_by_key(|(_, hex)| peer_id_of_public(&unhex32(hex).unwrap()).unwrap());
    let consensus_hex: Vec<String> = drawn
        .into_iter()
        .enumerate()
        .map(|(i, (file, hex))| {
            std::fs::rename(file, home.join(format!("key{i}.json"))).expect("a validator's key");
            hex
        })
        .collect();
    let ids: Vec<String> = consensus_hex
        .iter()
        .map(|hex| peer_id_of_public(&unhex32(hex).unwrap()).unwrap().to_string())
        .collect();

    let genesis = home.join("genesis.json");
    run_cli(
        &genesis_args(&genesis, &consensus_hex, &[])
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
    );
    for i in 0..4 {
        let peers: Vec<String> = (0..4).filter(|&j| j != i).map(|j| peer_entry(j, &consensus_hex[j])).collect();
        init(&home, &genesis, i, &peers);
    }

    // The flooded validator logs the transport's refusals (upstream's
    // `ip_limits`, at DEBUG): the cap's, which the flood earns, and the
    // reconnect throttle's, which a validator restarting must never meet.
    let flooded_log = [("RUST_LOG", format!("{DEFAULT_LOG_FILTER},arc_malachitebft_network::ip_limits=debug"))];
    let mut nodes: Vec<Option<Cluster>> = (0..4)
        .map(|i| {
            let env: &[(&str, String)] = if i == FLOODED { &flooded_log } else { &[] };
            Some(spawn_env(&home, &[i], |_| Vec::new(), env))
        })
        .collect();
    await_height(&home, &[0, 1, 2, 3], 3, Budget::within(120))
        .unwrap_or_else(|why| panic!("the chain never started: {why}"));

    // The flood opens, and runs for longer than the port's ten-second
    // handshake timeout, so every held connection is closed and opened again
    // at least once.
    let target = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), BASE + FLOODED as u16);
    let flood = Flood::start(target, &SOURCES[..4], PER_SOURCE);
    tokio::time::sleep(Duration::from_secs(25)).await;
    let peaks = flood.peaks();
    assert!(
        peaks.iter().all(|&p| p >= 1),
        "the flood never reached the port from every address (peaks {peaks:?}, held {})",
        flood.held()
    );
    assert!(
        peaks.iter().all(|&p| p <= PER_ADDRESS_CAP),
        "the port admitted more than {PER_ADDRESS_CAP} silent connections from one address (most held at once, \
         per address: {peaks:?}): the per-address cap is upstream's and `load_config` leaves it alone"
    );

    // The chain commits beside the flood.
    let top = heights(&home, &[0, 1, 2, 3]).into_iter().max().unwrap_or(0);
    await_height(&home, &[0, 1, 2, 3], top + 10, Budget::within(120))
        .unwrap_or_else(|why| panic!("the chain stopped committing beside the flood: {why}"));

    // A validator is killed and started again while the flood holds the
    // flooded validator's port. It dials the flooded one like every other.
    let (restarted, flooded) = (RESTARTED, FLOODED);
    drop(nodes[restarted].take());
    let top = heights(&home, &[1, 2, 3]).into_iter().max().unwrap_or(0);
    let mark = node_log(&home, flooded).len();
    nodes[restarted] = Some(spawn_with(&home, &[restarted], |_| Vec::new()));

    // The flooded validator identifies it again: the transport had a place for
    // it. That no reconnect throttle held its address is read off the log
    // below.
    let identified = format!("Received identity from {}", ids[restarted]);
    let started = Instant::now();
    loop {
        let log = node_log(&home, flooded);
        if log.get(mark..).is_some_and(|new| new.contains(&identified)) {
            break;
        }
        assert!(
            started.elapsed() < HANG,
            "the flooded validator never identified the restarted one (most silent \
             connections held at once, per address: {:?}):\n{}",
            flood.peaks(),
            log.get(mark..)
                .unwrap_or_default()
                .lines()
                .rev()
                .take(25)
                .collect::<Vec<_>>()
                .join("\n")
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    // No reconnect throttle held it off, whatever the box's speed: the
    // refusal upstream logs for one is the line below.
    let log = node_log(&home, flooded);
    let refusals: Vec<&str> = log
        .get(mark..)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains("Rejecting inbound connection: reconnect too soon"))
        .collect();
    assert!(
        refusals.is_empty(),
        "the flooded validator refused the restarted one's address for a reconnect throttle:\n{}",
        refusals.join("\n")
    );

    // And it rejoins the chain.
    await_height(&home, &[0, 1, 2, 3], top + 5, Budget::within(60))
        .unwrap_or_else(|why| panic!("the restarted validator did not rejoin: {why}"));

    // What the port did with a connection that never completed its handshake:
    // closed it ten seconds after it opened (libp2p's transport timeout). The
    // soonest closed reads the port's own bound; a later one reads the box too.
    let lifetimes = flood.lifetimes();
    assert!(!lifetimes.is_empty(), "no held connection was ever closed in {:?}", started.elapsed());
    for lived in &lifetimes {
        assert!(
            *lived >= Duration::from_secs(8),
            "a silent connection lived {lived:?}: the port closes one that has not completed its handshake after \
             ten seconds (lifetimes seen: {lifetimes:?})"
        );
    }
    let soonest = lifetimes.iter().min().expect("one was closed");
    assert!(
        *soonest <= Duration::from_secs(20),
        "the soonest a silent connection was closed is {soonest:?}, far past the ten seconds it is given: {lifetimes:?}"
    );

    // **A flood from more addresses holds what the cap per address gives each,
    // past what a transport sized to the set would have**, and the chain
    // commits beside it: eight addresses at five each are forty, above the
    // thirty-two places seven addresses would fill were the transport sized
    // to a set of four, and far inside upstream's two hundred.
    drop(flood);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let many = Flood::start(target, &SOURCES, 12);
    let mut most = 0;
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        most = most.max(many.held());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        most <= SOURCES.len() * PER_ADDRESS_CAP,
        "eight addresses held {most} silent connections at once, above {PER_ADDRESS_CAP} an address"
    );
    assert!(
        most > SIZED_TO_THE_SET,
        "eight addresses held only {most}: the transport stopped them at the {SIZED_TO_THE_SET} places of a set of \
         four, and upstream's limits are what `load_config` keeps"
    );
    let top = heights(&home, &[0, 1, 2, 3]).into_iter().max().unwrap_or(0);
    await_height(&home, &[0, 1, 2, 3], top + 5, Budget::within(60))
        .unwrap_or_else(|why| panic!("the chain stopped committing beside the wider flood: {why}"));

    drop(many);
    drop(nodes);
    let _ = std::fs::remove_dir_all(&home);
}

/// **Every ceremony command ends on the firewall step, sealed chain or open.**
/// `genesis init` (sealed, and `--open-amounts`) and `malachite init` print
/// the one text (`engine_node::CONSENSUS_PORT_STEP`); on an open chain the
/// port still hands every block to whoever connects and a peer that never
/// identifies itself still holds a place the validators need.
///
/// Mutation that bites: put the step back inside the sealed branch of
/// `genesis init`; the open run prints none.
#[test]
fn the_ceremony_prints_the_firewall_step_sealed_or_open() {
    let home = scratch("malachite-flood-ceremony");
    std::fs::create_dir_all(&home).expect("scratch home");
    let keys: Vec<String> = (0..4).map(|i| keygen(&home.join(format!("key{i}.json")))).collect();
    let step = edet_node::engine_node::CONSENSUS_PORT_STEP;
    for (name, extra) in [("sealed", &[][..]), ("open", &["--open-amounts"][..])] {
        let out = home.join(format!("{name}.json"));
        let printed = run_cli_out(&genesis_args(&out, &keys, extra).iter().map(String::as_str).collect::<Vec<_>>());
        assert!(
            printed.contains(step),
            "`genesis init` on a {name} chain does not print the firewall step:\n{printed}"
        );
    }
    let genesis = home.join("sealed.json");
    let peers: Vec<String> = (1..4).map(|j| peer_entry(j, &keys[j])).collect();
    let listen = format!("/ip4/127.0.0.1/tcp/{BASE}");
    let printed = run_cli_out(&[
        "malachite",
        "init",
        "--home",
        home.join("0").to_str().unwrap(),
        "--genesis",
        genesis.to_str().unwrap(),
        "--key",
        home.join("key0.json").to_str().unwrap(),
        "--listen",
        &listen,
        "--peers",
        &peers.join(","),
    ]);
    assert!(printed.contains(step), "`malachite init` does not print the firewall step:\n{printed}");
    let _ = std::fs::remove_dir_all(&home);
}
