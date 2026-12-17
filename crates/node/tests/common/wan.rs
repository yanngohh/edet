//! **A wide-area wire between real validator processes, in this process.**
//!
//! Every validator reaches each peer through a relay that carries the bytes of
//! one TCP connection in both directions and impairs them as a long, shared,
//! lossy path would. It generalises the constant-delay relay of
//! `malachite_latency.rs`:
//!
//!   - **delay and jitter**: every chunk read is held for `base` plus a draw
//!     from `0..=jitter`, the draw a SEEDED xorshift (`common::XorShift`),
//!     never the clock or the OS, so a link replays the same draws;
//!   - **order is kept within a connection**: a chunk is due at
//!     `max(previous due, now + delay)`, and the writer that delivers them is a
//!     queue, so no chunk overtakes another. TCP cannot reorder the bytes of one
//!     stream, and a relay that did would not model a lossy path, it would
//!     corrupt the noise channel the validators speak over and every probe
//!     would fail on the relay. Reordering arises between CONNECTIONS: each
//!     direction of each link draws its jitter independently, so a vote sent
//!     on one link after a block on another can arrive before it, which is
//!     what a mesh of real paths does. (`held_for_order` counts the chunks the
//!     rule held back, the proof that the jitter drawn would have reordered
//!     the stream had the relay let it);
//!   - **a bandwidth cap**, optional: a chunk is serialised behind the one
//!     before it at `bytes_per_sec`, so a burst queues (`throttled`);
//!   - **loss as stall bursts**: a lossy path does not drop bytes inside a TCP
//!     stream, it retransmits, and the receiver sees a pause. Each direction
//!     has windows in time, random in length and spacing, and a chunk whose
//!     delivery falls inside one is held to its end (`stalls`, counted only
//!     for a window that held something back);
//!   - **connection resets**: a link's connections are cut at both ends (an
//!     RST, the socket's linger set to zero) and the validators must dial
//!     again. A reset is fired by `Mesh::start_resets` at seeded intervals;
//!     `Mesh::cut` is the same for a node taken off the network.
//!
//! **Every impairment is counted** in atomics a test reads (`Totals`), because
//! a harness that claims a lossy wire must show the wire was lossy: a counter
//! at zero is a claim the run did not observe.
//!
//! One relay per ORDERED pair of nodes, so a link is a switch of its own, at
//! `relay_base + from * nodes + to`. Only the lower peer id of a pair dials
//! (`engine_node::split_by_dialer`), so of the two relays of a pair one carries
//! the connection and the other is never used; the counters say which.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};

use super::XorShift;

/// The impairment of one direction of one link.
#[derive(Debug, Clone, Copy)]
pub struct Impairment {
    /// Delay every chunk gets.
    pub base: Duration,
    /// The most a chunk's draw adds to `base`.
    pub jitter: Duration,
    /// A cap on a direction's throughput, bytes a second.
    pub bytes_per_sec: Option<u64>,
    /// Stall windows.
    pub stalls: Option<Stalls>,
    /// The seed every link's draws derive from.
    pub seed: u64,
}

/// Stall windows: spaced `mean_gap / 2 ..= 3 * mean_gap / 2` apart and
/// `min ..= max` long.
#[derive(Debug, Clone, Copy)]
pub struct Stalls {
    pub mean_gap: Duration,
    pub min: Duration,
    pub max: Duration,
}

/// What one link has done to the bytes it carried.
#[derive(Default)]
struct Counters {
    connections: AtomicU64,
    chunks: AtomicU64,
    bytes: AtomicU64,
    held_for_order: AtomicU64,
    throttled: AtomicU64,
    stalls: AtomicU64,
    stalled_chunks: AtomicU64,
    stalled_ns: AtomicU64,
    resets: AtomicU64,
    cuts: AtomicU64,
    refused: AtomicU64,
    unreachable: AtomicU64,
    max_drawn_ns: AtomicU64,
    max_held_ns: AtomicU64,
}

/// A snapshot of the counters, summed over links.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    /// Connections the relays accepted and connected through.
    pub connections: u64,
    pub chunks: u64,
    pub bytes: u64,
    /// Chunks the order rule held behind an earlier chunk's due time.
    pub held_for_order: u64,
    /// Chunks that waited behind the bandwidth cap.
    pub throttled: u64,
    /// Stall windows that held at least one chunk back.
    pub stalls: u64,
    /// Chunks a stall window held back, and for how long in all.
    pub stalled_chunks: u64,
    pub stalled: Duration,
    /// Connections cut by a reset, and by a link going down.
    pub resets: u64,
    pub cuts: u64,
    /// Connections turned away at the door of a link that was down.
    pub refused: u64,
    /// Connections whose target did not answer (a node that was not running).
    pub unreachable: u64,
    /// The longest delay drawn for any chunk (`base` plus its jitter), before
    /// order, bandwidth or a stall added to it.
    pub max_drawn: Duration,
    /// The longest a chunk was held in all, from read to due.
    pub max_held: Duration,
}

impl Totals {
    /// Connections beyond the first of each link that carried one: a validator
    /// that dialed again after its connection was cut.
    pub fn redials(&self, links_used: u64) -> u64 {
        self.connections.saturating_sub(links_used)
    }
}

/// One ordered link: a switch, a reset line and its counters.
struct Link {
    up: AtomicBool,
    /// Bumped to cut every connection through the link, at both ends.
    kill: watch::Sender<u64>,
    counters: Counters,
}

impl Link {
    fn new() -> Arc<Link> {
        Arc::new(Link { up: AtomicBool::new(true), kill: watch::channel(0).0, counters: Counters::default() })
    }

    fn cut_connections(&self) {
        self.kill.send_modify(|generation| *generation += 1);
    }
}

fn nanos(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

/// The schedule of one direction of one connection.
struct Shaper {
    wan: Impairment,
    rng: XorShift,
    prev_due: Instant,
    /// When the cap's serialiser is next free.
    free_at: Instant,
    /// The stall window now ahead or under the chunks, `[start, end)`.
    window: Option<(Instant, Instant)>,
    window_counted: bool,
}

impl Shaper {
    fn new(wan: Impairment, seed: u64, now: Instant) -> Shaper {
        let mut rng = XorShift::new(seed);
        let window = wan.stalls.map(|s| Shaper::draw_window(&mut rng, s, now));
        Shaper { wan, rng, prev_due: now, free_at: now, window, window_counted: false }
    }

    fn draw_window(rng: &mut XorShift, s: Stalls, after: Instant) -> (Instant, Instant) {
        let start = after + rng.between(s.mean_gap / 2, s.mean_gap + s.mean_gap / 2);
        (start, start + rng.between(s.min, s.max))
    }

    /// When a chunk of `n` bytes read at `now` is delivered.
    fn schedule(&mut self, now: Instant, n: usize, c: &Counters) -> Instant {
        let draw = self.wan.base + self.rng.between(Duration::ZERO, self.wan.jitter);
        c.max_drawn_ns.fetch_max(nanos(draw), Ordering::Relaxed);

        let mut ready = now;
        if let Some(rate) = self.wan.bytes_per_sec {
            let start = self.free_at.max(now);
            if start > now {
                c.throttled.fetch_add(1, Ordering::Relaxed);
            }
            self.free_at = start + Duration::from_nanos((n as u64).saturating_mul(1_000_000_000) / rate.max(1));
            ready = self.free_at;
        }
        let mut due = ready + draw;

        if due < self.prev_due {
            c.held_for_order.fetch_add(1, Ordering::Relaxed);
            due = self.prev_due;
        }

        if let (Some(s), Some((mut start, mut end))) = (self.wan.stalls, self.window) {
            // Windows are generated in order and `due` never goes back, so a
            // window that ended before this chunk is due is behind every later
            // one as well.
            while end <= due {
                (start, end) = Shaper::draw_window(&mut self.rng, s, end);
                self.window_counted = false;
            }
            self.window = Some((start, end));
            if start <= due {
                if !self.window_counted {
                    self.window_counted = true;
                    c.stalls.fetch_add(1, Ordering::Relaxed);
                }
                c.stalled_chunks.fetch_add(1, Ordering::Relaxed);
                c.stalled_ns
                    .fetch_add(nanos(end.saturating_duration_since(due)), Ordering::Relaxed);
                due = end;
            }
        }
        self.prev_due = due;
        c.max_held_ns
            .fetch_max(nanos(due.saturating_duration_since(now)), Ordering::Relaxed);
        due
    }
}

/// Carry one direction of one connection: a reader that schedules each chunk
/// and a writer that delivers it when it is due. Both tasks are returned so
/// the connection can abort them together.
fn pump(
    mut from: OwnedReadHalf,
    mut to: OwnedWriteHalf,
    link: Arc<Link>,
    wan: Impairment,
    seed: u64,
) -> [tokio::task::JoinHandle<()>; 2] {
    let (tx, mut rx) = mpsc::unbounded_channel::<(Instant, Vec<u8>)>();
    let writer = tokio::spawn(async move {
        while let Some((due, bytes)) = rx.recv().await {
            tokio::time::sleep_until(tokio::time::Instant::from_std(due)).await;
            if to.write_all(&bytes).await.is_err() {
                break;
            }
        }
    });
    let reader = tokio::spawn(async move {
        let mut shaper = Shaper::new(wan, seed, Instant::now());
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match from.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let c = &link.counters;
                    c.chunks.fetch_add(1, Ordering::Relaxed);
                    c.bytes.fetch_add(n as u64, Ordering::Relaxed);
                    let due = shaper.schedule(Instant::now(), n, c);
                    if tx.send((due, buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
            }
        }
    });
    [reader, writer]
}

/// Set the socket's linger to zero through a duplicate of its descriptor, so
/// that its close is an RST, and keep the duplicate for the moment of the cut.
fn reset_handle(stream: &TcpStream) -> Option<TcpStream> {
    use std::os::fd::AsFd;
    let owned = stream.as_fd().try_clone_to_owned().ok()?;
    let std_stream = std::net::TcpStream::from(owned);
    std_stream.set_nonblocking(true).ok()?;
    TcpStream::from_std(std_stream).ok()
}

/// One accepted connection, until either end closes it or the link is cut.
async fn connection(
    inbound: TcpStream,
    outbound: TcpStream,
    mut kill: watch::Receiver<u64>,
    link: Arc<Link>,
    wan: Impairment,
    seed: u64,
) {
    let handles = (reset_handle(&inbound), reset_handle(&outbound));
    let (ri, wi) = inbound.into_split();
    let (ro, wo) = outbound.into_split();
    let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    tasks.extend(pump(ri, wo, link.clone(), wan, seed));
    tasks.extend(pump(ro, wi, link.clone(), wan, seed ^ 0x5851_F42D_4C95_7F2D));
    let aborts: Vec<_> = tasks.iter().map(|t| t.abort_handle()).collect();
    let done = async {
        for task in tasks {
            let _ = task.await;
        }
    };
    tokio::select! {
        _ = done => {}
        _ = kill.changed() => {
            if link.up.load(Ordering::SeqCst) {
                link.counters.resets.fetch_add(1, Ordering::Relaxed);
            } else {
                link.counters.cuts.fetch_add(1, Ordering::Relaxed);
            }
            for handle in [&handles.0, &handles.1].into_iter().flatten() {
                let _ = handle.set_zero_linger();
            }
            for abort in aborts {
                abort.abort();
            }
        }
    }
}

/// Accept on `listener` and carry every connection to `target`.
async fn serve_link(listener: TcpListener, target: u16, link: Arc<Link>, wan: Impairment, link_seed: u64) {
    let mut serial = 0u64;
    loop {
        let Ok((inbound, _)) = listener.accept().await else { continue };
        // Subscribed BEFORE the link is asked whether it is up: a cut sets the
        // flag and then bumps the line, so a connection that found the link up
        // is told of the cut that follows.
        let kill = link.kill.subscribe();
        if !link.up.load(Ordering::SeqCst) {
            link.counters.refused.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let Ok(outbound) = TcpStream::connect(("127.0.0.1", target)).await else {
            link.counters.unreachable.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        serial += 1;
        link.counters.connections.fetch_add(1, Ordering::Relaxed);
        let seed = link_seed.wrapping_add(serial.wrapping_mul(0x9E37_79B9));
        tokio::spawn(connection(inbound, outbound, kill, link.clone(), wan, seed));
    }
}

/// A mesh of relays, one per ordered pair of `nodes` validators, and the
/// threads of its own that impair them.
pub struct Mesh {
    rt: Option<tokio::runtime::Runtime>,
    nodes: usize,
    links: Vec<Arc<Link>>,
}

impl Mesh {
    /// Rewrite every node's `persistent_peers` to its peers' relays, bind the
    /// relays and start carrying. `home` holds a testnet made for `nodes`
    /// validators on `consensus_base`; a relay that cannot bind its port is a
    /// panic here, naming the port, not a lost task.
    pub fn new(home: &Path, nodes: usize, consensus_base: u16, relay_base: u16, wan: Impairment) -> Mesh {
        route_through_pair_relays(home, nodes, relay_base);
        Mesh::between(nodes, consensus_base, relay_base, wan)
    }

    /// The relays alone, for a probe of the relay itself: nothing is rewritten
    /// and whatever listens on `consensus_base + to` is the far end of the
    /// link `from -> to`.
    pub fn between(nodes: usize, consensus_base: u16, relay_base: u16, wan: Impairment) -> Mesh {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("a runtime for the relays");
        let mut links = Vec::new();
        for from in 0..nodes {
            for to in 0..nodes {
                let link = Link::new();
                if from != to {
                    let port = pair_port(relay_base, nodes, from, to);
                    let listener = rt
                        .block_on(TcpListener::bind(("127.0.0.1", port)))
                        .unwrap_or_else(|e| panic!("the relay for link {from} -> {to} cannot bind {port}: {e}"));
                    let seed = wan.seed ^ ((from * nodes + to + 1) as u64).wrapping_mul(0xD6E8_FEB8_6659_FD93);
                    rt.spawn(serve_link(listener, consensus_base + to as u16, link.clone(), wan, seed));
                }
                links.push(link);
            }
        }
        Mesh { rt: Some(rt), nodes, links }
    }

    fn link(&self, from: usize, to: usize) -> &Arc<Link> {
        &self.links[from * self.nodes + to]
    }

    /// Take every link into and out of `node` down: its connections are cut at
    /// once (`Totals::cuts`) and a new one is turned away at the door
    /// (`Totals::refused`).
    pub fn cut(&self, node: usize) {
        for other in (0..self.nodes).filter(|&o| o != node) {
            for link in [self.link(node, other), self.link(other, node)] {
                link.up.store(false, Ordering::SeqCst);
                link.cut_connections();
            }
        }
    }

    /// Bring `node`'s links back; the validators dial on their own.
    pub fn restore(&self, node: usize) {
        for other in (0..self.nodes).filter(|&o| o != node) {
            for link in [self.link(node, other), self.link(other, node)] {
                link.up.store(true, Ordering::SeqCst);
            }
        }
    }

    /// Reset the connection between two nodes now, whichever of its two
    /// relays carries it.
    pub fn reset(&self, a: usize, b: usize) {
        self.link(a, b).cut_connections();
        self.link(b, a).cut_connections();
    }

    /// Reset a random pair from `pairs` about every `mean_gap` (`mean_gap / 2
    /// ..= 3 * mean_gap / 2`), until the mesh is dropped.
    pub fn start_resets(&self, pairs: Vec<(usize, usize)>, mean_gap: Duration, seed: u64) {
        let links: Vec<(Arc<Link>, Arc<Link>)> = pairs
            .iter()
            .map(|&(a, b)| (self.link(a, b).clone(), self.link(b, a).clone()))
            .collect();
        self.rt.as_ref().expect("a running mesh").spawn(async move {
            let mut rng = XorShift::new(seed);
            loop {
                tokio::time::sleep(rng.between(mean_gap / 2, mean_gap + mean_gap / 2)).await;
                let (ab, ba) = &links[rng.below(links.len() as u64) as usize];
                ab.cut_connections();
                ba.cut_connections();
            }
        });
    }

    /// How many links have carried at least one connection.
    pub fn links_used(&self) -> u64 {
        self.links
            .iter()
            .filter(|l| l.counters.connections.load(Ordering::Relaxed) > 0)
            .count() as u64
    }

    /// The counters, summed over every link.
    pub fn totals(&self) -> Totals {
        let mut t = Totals::default();
        for link in &self.links {
            let c = &link.counters;
            let get = |a: &AtomicU64| a.load(Ordering::Relaxed);
            t.connections += get(&c.connections);
            t.chunks += get(&c.chunks);
            t.bytes += get(&c.bytes);
            t.held_for_order += get(&c.held_for_order);
            t.throttled += get(&c.throttled);
            t.stalls += get(&c.stalls);
            t.stalled_chunks += get(&c.stalled_chunks);
            t.stalled += Duration::from_nanos(get(&c.stalled_ns));
            t.resets += get(&c.resets);
            t.cuts += get(&c.cuts);
            t.refused += get(&c.refused);
            t.unreachable += get(&c.unreachable);
            t.max_drawn = t.max_drawn.max(Duration::from_nanos(get(&c.max_drawn_ns)));
            t.max_held = t.max_held.max(Duration::from_nanos(get(&c.max_held_ns)));
        }
        t
    }
}

impl Drop for Mesh {
    fn drop(&mut self) {
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

/// The relay for the link `from -> to`.
pub fn pair_port(relay_base: u16, nodes: usize, from: usize, to: usize) -> u16 {
    relay_base + (from * nodes + to) as u16
}

/// The peer id testnet node `j` dials with, which every peer entry names so
/// that `load_config` can say which side of the pair dials.
pub fn dev_peer_id(j: usize) -> multiaddr::PeerId {
    edet_node::engine_node::peer_id_of_secret(&edet_node::block::dev_consensus_secret(j as u8))
}

/// Point every node's `persistent_peers` at its own relay toward each peer.
pub fn route_through_pair_relays(home: &Path, nodes: usize, relay_base: u16) {
    for i in 0..nodes {
        let path = home.join(i.to_string()).join("config").join("config.toml");
        let raw = std::fs::read_to_string(&path).expect("the node's config.toml");
        let start = raw.find("persistent_peers = [").expect("a persistent_peers list");
        let end = start + raw[start..].find(']').expect("the list closes") + 1;
        let peers: Vec<String> = (0..nodes)
            .filter(|&j| j != i)
            .map(|j| format!("\"/ip4/127.0.0.1/tcp/{}/p2p/{}\"", pair_port(relay_base, nodes, i, j), dev_peer_id(j)))
            .collect();
        let out = format!("{}persistent_peers = [{}]{}", &raw[..start], peers.join(", "), &raw[end..]);
        std::fs::write(&path, out).expect("rewrite config.toml");
    }
}
