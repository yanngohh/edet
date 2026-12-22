//! What every engine test needs to drive real `edet-node` processes.
//!
//! One copy rather than one per file: these harnesses all start OS processes,
//! poll `status.json` and reap children on drop, and when each carried its own
//! `spawn` they drifted — a timeout raised in one, an env var threaded through
//! another, a `Drop` that reaped in one and leaked in the next. A leaked node
//! holds a fixed loopback consensus port, and the next test fails for a reason
//! that has nothing to do with the code.
//!
//! Nothing here asserts anything about the ledger. These are the mechanics; the
//! claims live in the test files.

#![allow(dead_code)]

#[cfg(feature = "malachite")]
pub mod load;
#[cfg(feature = "malachite")]
pub mod wan;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The binary under test — the one cargo just built, never one on `PATH`.
pub fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_edet-node"))
}

/// A node's own window onto what it has committed, written by
/// `engine_malachite::write_status` after every real commit.
///
/// Nodes started with no `--client-port` serve no HTTP at all, so for those
/// this file is the only observation available.
#[derive(Debug, Clone)]
pub struct Status {
    pub height: u64,
    pub state_hash: String,
}

pub fn read_status(home: &Path, index: usize) -> Option<Status> {
    let raw = std::fs::read_to_string(home.join(index.to_string()).join("status.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    Some(Status { height: v.get("height")?.as_u64()?, state_hash: v.get("state_hash")?.as_str()?.to_string() })
}

/// **How long a wait goes on when nothing at all moves**: the one clock that
/// may end a wait. It is no estimate of how long a box takes. A process that
/// hangs and a cluster that lost its quorum both leave nothing to count, so
/// something has to give up on them, and it is set where a box running at a
/// twentieth of a core is still far inside it.
pub const HANG: Duration = Duration::from_secs(900);

/// How long a wait may go on, counted in what the cluster does.
///
/// **A budget on wall clock alone goes red for two unrelated reasons**, and a
/// gate that does that teaches everybody to ignore it: a loaded box commits
/// slowly and still commits, a cluster that has lost quorum commits nothing.
/// So a wait fails on `stall`, no live node's height having moved for that
/// long, and separately on `ceiling`, the target unmet while blocks went on
/// arriving. The ceiling is spent only when BOTH that many seconds have gone
/// and that many blocks have been committed since the wait began: an idle
/// chain is paced to a block a second, so on a fast box the two agree, on a
/// slow one the blocks decide, and a chain with its pacing turned off does not
/// run through its budget in a moment.
#[derive(Debug, Clone, Copy)]
pub struct Budget {
    pub stall: Duration,
    pub ceiling: Duration,
}

impl Budget {
    pub const STALL: Duration = HANG;

    /// `n` seconds and `n` blocks, whichever is longer, under the default
    /// stall rule.
    pub fn within(n: u64) -> Self {
        Budget { stall: Self::STALL, ceiling: Duration::from_secs(n) }
    }
}

impl Default for Budget {
    fn default() -> Self {
        Budget::within(600)
    }
}

/// Why a wait ended before its condition held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wait {
    /// No node had committed anything in the time a stall is given.
    NeverStarted { after: Duration },
    /// Some node had committed, and then no node's height moved for `quiet`.
    Stalled { heights: Vec<u64>, quiet: Duration },
    /// Heights kept moving and the target was still unmet at the ceiling.
    Slow { heights: Vec<u64>, blocks: u64, after: Duration },
}

impl std::fmt::Display for Wait {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Wait::NeverStarted { after } => write!(f, "never started: no node committed anything in {after:?}"),
            Wait::Stalled { heights, quiet } => {
                write!(f, "stalled at heights {heights:?}: nothing advanced in {quiet:?}")
            }
            Wait::Slow { heights, blocks, after } => {
                write!(f, "slow: at heights {heights:?} after {blocks} blocks and {after:?}, still advancing")
            }
        }
    }
}

/// **The progress rule, shared by every wait**: told the heights at each poll,
/// it says whether the wait must end. A harness with a condition of its own
/// (a transaction's outcome, a corridor's row) polls it beside this.
pub struct Patience {
    budget: Budget,
    start: Instant,
    from: Option<u64>,
    best: Vec<u64>,
    last_move: Option<Instant>,
}

impl Patience {
    pub fn new(budget: Budget) -> Self {
        Patience { budget, start: Instant::now(), from: None, best: Vec::new(), last_move: None }
    }

    /// `Budget::within(n)`.
    pub fn within(n: u64) -> Self {
        Patience::new(Budget::within(n))
    }

    /// Record this poll's heights and answer whether the wait must end.
    pub fn spent(&mut self, heights: &[u64]) -> Option<Wait> {
        let now = Instant::now();
        let from = *self.from.get_or_insert(heights.iter().copied().max().unwrap_or(0));
        self.best.resize(heights.len(), 0);
        for (best, &h) in self.best.iter_mut().zip(heights) {
            if h > *best {
                *best = h;
                self.last_move = Some(now);
            }
        }
        let after = now.duration_since(self.start);
        let blocks = self.best.iter().copied().max().unwrap_or(0).saturating_sub(from);
        match self.last_move {
            None => (after > self.budget.stall).then_some(Wait::NeverStarted { after }),
            Some(moved) if now.duration_since(moved) > self.budget.stall => {
                Some(Wait::Stalled { heights: self.best.clone(), quiet: now.duration_since(moved) })
            }
            Some(_) if after > self.budget.ceiling && blocks >= self.budget.ceiling.as_secs() => {
                Some(Wait::Slow { heights: self.best.clone(), blocks, after })
            }
            Some(_) => None,
        }
    }
}

/// The last lines of a log, for a failure message.
pub fn tail_of(log: &str, lines: usize) -> String {
    let all: Vec<&str> = log.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// Poll every named node's status file until each has committed at least
/// `height` with a non-empty hash. Returns each node's status in `live`'s
/// order, or why it stopped waiting.
pub fn await_height(home: &Path, live: &[usize], height: u64, budget: Budget) -> Result<Vec<Status>, Wait> {
    let mut patience = Patience::new(budget);
    loop {
        let statuses: Vec<Option<Status>> = live.iter().map(|&i| read_status(home, i)).collect();
        if statuses
            .iter()
            .all(|s| matches!(s, Some(st) if st.height >= height && !st.state_hash.is_empty()))
        {
            return Ok(statuses.into_iter().map(|s| s.unwrap()).collect());
        }
        let heights: Vec<u64> = statuses.iter().map(|s| s.as_ref().map(|st| st.height).unwrap_or(0)).collect();
        if let Some(why) = patience.spent(&heights) {
            return Err(why);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The committed height of every named node, zero for one that has written
/// nothing yet — what a failure message prints.
pub fn heights(home: &Path, live: &[usize]) -> Vec<u64> {
    live.iter()
        .map(|&i| read_status(home, i).map(|s| s.height).unwrap_or(0))
        .collect()
}

/// Every `(height, state_hash)` pair each node was seen at, indexed the way
/// `live` was given.
///
/// **A state hash is only comparable AT A HEIGHT.** Two nodes polled a moment
/// apart are legitimately at different heights, and every block changes the
/// root — the leaf salt binds the block marker, by design, so that two proofs
/// at two heights cannot reveal that a neighbour stayed the same. Comparing
/// the hashes off two status files as they happen to be read therefore fails
/// on healthy nodes and says "diverged": measured, node 3 at height 4 against
/// node 0 at height 5 on a cluster that agreed at every height either of them
/// had reached.
pub struct Seen(pub Vec<std::collections::BTreeMap<u64, String>>);

impl Seen {
    /// The first height at which two nodes reported different hashes — a
    /// consensus fault, and the only thing these files can prove.
    pub fn disagreement(&self) -> Option<String> {
        let mut by_height: std::collections::BTreeMap<u64, (usize, &str)> = Default::default();
        for (node, seen) in self.0.iter().enumerate() {
            for (h, hash) in seen {
                match by_height.get(h) {
                    Some((other, first)) if first != hash => {
                        return Some(format!(
                            "height {h}: node {other} committed {first}, node {node} committed {hash}"
                        ));
                    }
                    Some(_) => {}
                    None => {
                        by_height.insert(*h, (node, hash));
                    }
                }
            }
        }
        None
    }

    /// Heights every node reported. An empty list means nothing was actually
    /// compared, whatever `disagreement` says.
    pub fn common_heights(&self) -> Vec<u64> {
        let Some(first) = self.0.first() else { return Vec::new() };
        first
            .keys()
            .copied()
            .filter(|h| self.0.iter().all(|s| s.contains_key(h)))
            .collect()
    }

    /// The highest height each node reached.
    pub fn tops(&self) -> Vec<u64> {
        self.0.iter().map(|s| s.keys().next_back().copied().unwrap_or(0)).collect()
    }
}

/// Watch every named node until they have been observed at `min_common`
/// heights IN COMMON, recording every pair each passes through.
///
/// The condition is common heights rather than "each reached height N",
/// because a node that starts late or falls behind is caught up by value sync
/// and the others do not wait for it: measured on four healthy loopback
/// validators, one sat at height 3 reporting `SYNC REQUIRED` while the others
/// were at 7, and the two windows did not overlap at all. A comparison with no
/// shared height compares nothing, so that is the thing to wait for.
///
/// **`min_common` is how many heights are COMPARED, not how many the cluster
/// must reach.** Asking for several turns an agreement test into a liveness
/// test over several blocks, and that is a different claim with a different
/// failure: measured under `just ci` on a loaded box, three healthy nodes
/// committed heights 1 and 2 and then spent ninety seconds at height 3 with
/// every round prevoting Nil, agreeing perfectly throughout. Liveness over
/// many blocks belongs to a probe that says so and budgets for it.
pub fn observe(home: &Path, live: &[usize], min_common: usize, budget: Budget) -> Result<Seen, Wait> {
    let mut seen = Seen(vec![Default::default(); live.len()]);
    let mut patience = Patience::new(budget);
    loop {
        for (slot, &i) in live.iter().enumerate() {
            if let Some(st) = read_status(home, i) {
                if !st.state_hash.is_empty() {
                    seen.0[slot].insert(st.height, st.state_hash);
                }
            }
        }
        if seen.common_heights().len() >= min_common || seen.disagreement().is_some() {
            return Ok(seen);
        }
        if let Some(why) = patience.spent(&seen.tops()) {
            return Err(why);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// **Watch the named nodes for a fixed window**, recording every pair each
/// passes through as `observe` does, under the stall rule alone: the window is
/// the test's to choose and no ceiling cuts it short. What a harness that runs
/// a cluster under impairment for minutes compares at the end.
pub fn observe_for(home: &Path, live: &[usize], window: Duration, stall: Duration) -> Result<Seen, Wait> {
    let mut watch = Watch::new(home, live, stall);
    watch.run_for(window)?;
    Ok(watch.seen)
}

/// **A watch kept over a whole run**, in as many sittings as the run has
/// waits: every poll records the pair each node is at and holds the stall
/// rule, so a harness that kills, restarts and waits in turn still ends with
/// one `Seen` of everything that passed and one verdict on whether the
/// cluster ever stood still for `stall`.
pub struct Watch {
    home: PathBuf,
    live: Vec<usize>,
    pub seen: Seen,
    patience: Patience,
}

impl Watch {
    pub fn new(home: &Path, live: &[usize], stall: Duration) -> Watch {
        Watch {
            home: home.to_path_buf(),
            live: live.to_vec(),
            seen: Seen(vec![Default::default(); live.len()]),
            patience: Patience::new(Budget { stall, ceiling: Duration::MAX }),
        }
    }

    /// Read every node once, record it, and judge the stall rule.
    pub fn poll(&mut self) -> Result<(), Wait> {
        for (slot, &i) in self.live.iter().enumerate() {
            if let Some(st) = read_status(&self.home, i) {
                if !st.state_hash.is_empty() {
                    self.seen.0[slot].insert(st.height, st.state_hash);
                }
            }
        }
        match self.patience.spent(&self.seen.tops()) {
            Some(why) => Err(why),
            None => Ok(()),
        }
    }

    /// Poll for `window`.
    pub fn run_for(&mut self, window: Duration) -> Result<(), Wait> {
        let start = Instant::now();
        while start.elapsed() < window {
            self.poll()?;
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    /// Poll until `done` holds of the pair each node is at now, or `n` seconds
    /// and `n` blocks have both gone (`Wait::Slow`), or the stall rule fires.
    pub fn run_until(&mut self, n: u64, done: impl Fn(&Path, &[usize]) -> bool) -> Result<(), Wait> {
        self.run_until_seen(n, |home, live, _| done(home, live))
    }

    /// The same, `done` reading everything the watch has seen as well: what a
    /// harness that must have compared enough waits for.
    pub fn run_until_seen(&mut self, n: u64, done: impl Fn(&Path, &[usize], &Seen) -> bool) -> Result<(), Wait> {
        let mut patience = Patience::within(n);
        loop {
            self.poll()?;
            if done(&self.home, &self.live, &self.seen) {
                return Ok(());
            }
            if let Some(why) = patience.spent(&self.seen.tops()) {
                return Err(why);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// **Every height two or more of the named nodes hold on disk, compared byte
/// for byte**: each store opened read-only (no lock, nothing cut or created)
/// and each block's encoding set against the first node that holds the height.
/// A block carries the commitment of the state before it, so equal blocks at
/// every height are one history; this reads every height a node committed,
/// where `Seen` reads only the ones a poll happened to catch. Returns how many
/// heights at least two nodes hold, or the first on which they differ.
///
/// The nodes may be running (the logs only append); a height one has not yet
/// written is not compared.
pub fn compare_stores(home: &Path, live: &[usize]) -> Result<usize, String> {
    let mut by_height: std::collections::BTreeMap<u64, (usize, Vec<u8>, usize)> = Default::default();
    for &i in live {
        let dir = home.join(i.to_string()).join("edet-store");
        let mut store = edet_node::store::Store::open_read_only(&dir).map_err(|e| format!("node {i}'s store: {e}"))?;
        let blocks = store.read_wal().map_err(|e| format!("node {i}'s log: {e}"))?;
        for block in blocks {
            let bytes = block.encode().map_err(|e| format!("node {i}, height {}: {e}", block.height))?;
            match by_height.get_mut(&block.height) {
                Some((first, held, holders)) => {
                    if *held != bytes {
                        return Err(format!(
                            "height {}: node {first} and node {i} hold different blocks",
                            block.height
                        ));
                    }
                    *holders += 1;
                }
                None => {
                    by_height.insert(block.height, (i, bytes, 1));
                }
            }
        }
    }
    Ok(by_height.values().filter(|(_, _, holders)| *holders >= 2).count())
}

/// The lines of a node's log that say it stopped: a halt, a safety failure of
/// the consensus log, a panic. Empty on a node that carried on.
pub fn fail_stop_lines(home: &Path, index: usize) -> Vec<String> {
    node_log(home, index)
        .lines()
        .filter(|l| l.contains("HALT:") || l.contains("Safety-critical failure") || l.contains("panicked at"))
        .map(str::to_string)
        .collect()
}

/// A seeded xorshift generator: the draws of a harness that must replay,
/// never the clock or the OS. SplitMix64 spreads the seed first, so a small or
/// zero seed is as good as any.
#[derive(Debug, Clone)]
pub struct XorShift(u64);

impl XorShift {
    pub fn new(seed: u64) -> Self {
        let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        XorShift((z ^ (z >> 31)) | 1)
    }

    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// Uniform on `0..n` (zero for `n == 0`); the modulo bias is nothing at
    /// the sizes a harness draws.
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            self.next() % n
        }
    }

    /// Uniform on `lo..=hi`.
    pub fn between(&mut self, lo: Duration, hi: Duration) -> Duration {
        let (lo, hi) = (lo.as_nanos() as u64, hi.as_nanos() as u64);
        Duration::from_nanos(lo + self.below(hi.saturating_sub(lo) + 1))
    }
}

/// Owns the child processes for the duration of a test — killed and reaped on
/// drop, so a failing assertion never leaves a node holding a fixed loopback
/// consensus port into the next test.
pub struct Cluster(pub Vec<Child>);

impl Drop for Cluster {
    fn drop(&mut self) {
        for child in &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Cluster {
    /// The OS pid of the child at `slot`, for a test that pauses one.
    pub fn pid(&self, slot: usize) -> u32 {
        self.0[slot].id()
    }

    /// Which children have exited, with the status each left: a node that
    /// halts shows here, and so does one the harness has killed.
    pub fn exited(&mut self) -> Vec<(usize, std::process::ExitStatus)> {
        self.0
            .iter_mut()
            .enumerate()
            .filter_map(|(slot, child)| child.try_wait().ok().flatten().map(|status| (slot, status)))
            .collect()
    }
}

/// Start one `edet-node malachite --home H --index i` process per entry of
/// `live`, with `extra(i)` appended to each command line.
///
/// Each child's output lands in `home/<i>/node.log` rather than `/dev/null`.
/// A node that stalls says why — it is the engine's only voice — and a harness
/// that discards it leaves "one node stopped at height 1" as the whole of the
/// evidence. `node_log` reads one back.
pub fn spawn_with(home: &Path, live: &[usize], extra: impl Fn(usize) -> Vec<String>) -> Cluster {
    spawn_env(home, live, extra, &[])
}

/// The same, with environment for the children — the harness-only overrides
/// (`EDET_SNAPSHOT_INTERVAL`, `EDET_PRUNE_MARGIN_BLOCKS`) a probe about the
/// history floor needs, passed per child rather than set process-wide, since
/// cargo runs tests in one binary in parallel.
pub fn spawn_env(home: &Path, live: &[usize], extra: impl Fn(usize) -> Vec<String>, env: &[(&str, String)]) -> Cluster {
    let children = live
        .iter()
        .map(|&i| {
            let dir = home.join(i.to_string());
            std::fs::create_dir_all(&dir).expect("node home");
            let log = std::fs::File::options()
                .create(true)
                .append(true)
                .open(dir.join("node.log"))
                .expect("node log");
            let errs = log.try_clone().expect("node log");
            let mut cmd = Command::new(bin());
            cmd.args(["malachite", "--home", home.to_str().unwrap(), "--index", &i.to_string()])
                .args(extra(i))
                .stdout(Stdio::from(log))
                .stderr(Stdio::from(errs));
            for (k, v) in env {
                cmd.env(k, v);
            }
            let child = cmd.spawn().expect("spawn `edet-node malachite` child process");
            serving(&extra(i), &child, Some(dir.join("node.log")));
            child
        })
        .collect();
    Cluster(children)
}

/// Which process serves each client port, and where it logs: what a wait on a
/// port asks when nothing answers there.
static SERVING: std::sync::Mutex<std::collections::BTreeMap<u16, (u32, Option<PathBuf>)>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Record that `child`, started with `args`, serves the `--client-port` they
/// name (nothing, where they name none).
pub fn serving(args: &[String], child: &Child, log: Option<PathBuf>) {
    let port = args
        .iter()
        .position(|a| a == "--client-port")
        .and_then(|at| args.get(at + 1))
        .and_then(|p| p.parse::<u16>().ok());
    if let Some(port) = port {
        SERVING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(port, (child.id(), log));
    }
}

/// `Some(what its log ends on)` when the process that should serve `port` has
/// ended, reaped or not: no wait on that port can end well.
fn ended(port: u16) -> Option<String> {
    let (pid, log) = SERVING.lock().unwrap_or_else(|e| e.into_inner()).get(&port).cloned()?;
    if !Path::new("/proc/self/stat").exists() {
        return None;
    }
    let state = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| stat.rsplit_once(") ").and_then(|(_, rest)| rest.chars().next()));
    matches!(state, None | Some('Z' | 'X')).then(|| {
        log.and_then(|at| std::fs::read_to_string(at).ok())
            .map(|said| tail_of(&said, 25))
            .unwrap_or_else(|| "(it kept no log)".into())
    })
}

/// Run one `edet-node` subcommand with extra environment.
pub fn run_cli_env(args: &[&str], env: &[(&str, String)]) {
    let mut cmd = Command::new(bin());
    cmd.args(args);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let status = cmd.status().expect("run edet-node CLI helper");
    assert!(status.success(), "`edet-node {}` failed", args.join(" "));
}

/// One node's log, for a probe that asserts what it SAID as well as what it
/// committed.
pub fn node_log(home: &Path, index: usize) -> String {
    std::fs::read_to_string(home.join(index.to_string()).join("node.log")).unwrap_or_default()
}

/// One anonymous `GET` over a raw socket to `127.0.0.1:port`: the status line
/// and the body. No client library: it is what a scrape of the metrics page is.
pub fn http_get(port: u16, path: &str) -> std::io::Result<(String, String)> {
    use std::io::{Read, Write};
    let addr: std::net::SocketAddr = ([127, 0, 0, 1], port).into();
    let mut stream = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    write!(stream, "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw)?;
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    Ok((head.lines().next().unwrap_or("").to_string(), body.to_string()))
}

/// `spawn_with` and no extra arguments: consensus only, observable through
/// `status.json` alone.
pub fn spawn(home: &Path, live: &[usize]) -> Cluster {
    spawn_with(home, live, |_| Vec::new())
}

/// Run one `edet-node` subcommand to completion, asserting it succeeded.
pub fn run_cli(args: &[&str]) {
    let status = Command::new(bin()).args(args).status().expect("run edet-node CLI helper");
    assert!(status.success(), "`edet-node {}` failed", args.join(" "));
}

/// The same, returning stdout — for the subcommands whose OUTPUT is the point
/// (`keygen` prints the public half the genesis author needs).
pub fn run_cli_out(args: &[&str]) -> String {
    let out = Command::new(bin()).args(args).output().expect("run edet-node CLI helper");
    assert!(out.status.success(), "`edet-node {}` failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).expect("edet-node prints UTF-8")
}

/// Run one `edet-node` subcommand that must be REFUSED, returning what it
/// printed to stderr — for a refusal whose reason is the point.
pub fn run_cli_refused(args: &[&str]) -> String {
    let out = Command::new(bin()).args(args).output().expect("run edet-node CLI helper");
    assert!(!out.status.success(), "`edet-node {}` was expected to be refused", args.join(" "));
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A fresh directory, removed if a previous run left one behind.
pub fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("edet-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// The same under the target directory, on the disk the build lives on rather
/// than in memory: a harness about what a sync costs and where a kill lands
/// wants files whose writes take the time a disk's take, and one that runs for
/// hours wants room.
pub fn scratch_on_disk(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("edet-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

// ---------------------------------------------------------- the HTTP waits --
//
// Behind `serve`, because that is the feature that carries `reqwest`: a test
// binary built without it includes this module too, and a helper naming an
// optional dependency would stop the whole crate compiling.

/// **The HTTP client a harness reads its nodes with: it keeps no idle
/// connection.** A node closes a connection that has begun no request within
/// its header timeout (`ListenerLimits::header_read`, ten seconds), and a
/// harness runs on one thread that its waits block (`await_height` sleeps).
/// A pooled connection closed during such a wait is still in the pool when
/// the thread wakes, and the next request is written into it: `error sending
/// request` on a loaded box, for nothing the node did
/// (`harness_client::a_harness_client_reads_after_a_blocked_wait_outlived_the_connection`).
#[cfg(feature = "serve")]
pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .pool_max_idle_per_host(0)
        .build()
        .expect("an HTTP client")
}

/// Block until every port answers `GET /health`. Fails at once if a process
/// that should serve one has ended, with what its log ends on.
///
/// The client API is bound before the engine's own startup completes
/// (`EdetApp::start`), so this only waits out process spawn and the TCP bind,
/// which on a slow box is minutes: nothing but a process that hangs ends it
/// (`HANG`).
#[cfg(feature = "serve")]
pub async fn await_health(client: &reqwest::Client, ports: &[u16]) {
    let start = Instant::now();
    loop {
        let mut silent = Vec::new();
        for &p in ports {
            let url = format!("http://127.0.0.1:{p}/health");
            if !matches!(client.get(url).send().await, Ok(r) if r.status().is_success()) {
                silent.push(p);
            }
        }
        if silent.is_empty() {
            return;
        }
        for &p in &silent {
            if let Some(said) = ended(p) {
                panic!("the node serving :{p} exited before its client API answered:\n{said}");
            }
        }
        assert!(
            start.elapsed() <= HANG,
            "the client API on {silent:?} never answered in {HANG:?}, its process running"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The height the node on `port` serves, zero while it answers none: what a
/// wait that knows a port and no home tells `Patience`.
#[cfg(feature = "serve")]
pub async fn height_at(client: &reqwest::Client, port: u16) -> u64 {
    let Ok(res) = client.get(format!("http://127.0.0.1:{port}/network")).send().await else { return 0 };
    let Ok(v) = res.json::<serde_json::Value>().await else { return 0 };
    v["height"].as_u64().unwrap_or(0)
}

/// Why a signed read came back with nothing to read.
#[cfg(feature = "serve")]
#[derive(Debug)]
pub enum ReadFail {
    /// Never answered: the node is down, or the connection broke.
    Transport(String),
    /// Answered with a status that is not a success.
    Status(u16),
    /// Answered with bytes that do not open with the reader's key, or open to
    /// something that is not JSON.
    Unopened(String),
}

/// **One signed read, as a wallet makes it**: `GET path` under member
/// `member`'s credential, a fresh nonce and the wall clock's second, signed
/// with `secret`, answered sealed to that key and opened. Every such read is
/// one entry in the node's replay store until its window closes
/// (`edet_viewer_seen`) and is charged to the member's own read budget
/// (`edet_limiter_buckets{table="member_read"}`).
#[cfg(feature = "serve")]
pub async fn read_as(
    client: &reqwest::Client,
    port: u16,
    chain: &str,
    member: u64,
    secret: &[u8; 32],
    path: &str,
) -> Result<serde_json::Value, ReadFail> {
    use ed25519_dalek::{Signer as _, SigningKey};
    use std::sync::atomic::{AtomicU64, Ordering};
    static CREDENTIALS: AtomicU64 = AtomicU64::new(0);
    let sk = SigningKey::from_bytes(secret);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("wall clock after the unix epoch")
        .as_secs();
    let nonce = format!("{:016x}{:016x}", std::process::id(), CREDENTIALS.fetch_add(1, Ordering::Relaxed));
    let sig = sk.sign(&edet_node::serve::viewer_auth_message(
        chain,
        "GET",
        path,
        &edet_node::serve::body_digest(b""),
        ts,
        &nonce,
    ));
    let sig: String = sig.to_bytes().iter().map(|b| format!("{b:02x}")).collect();
    let res = client
        .get(format!("http://127.0.0.1:{port}{path}"))
        .header("x-edet-viewer", member.to_string())
        .header("x-edet-viewer-sig", sig)
        .header("x-edet-viewer-ts", ts.to_string())
        .header("x-edet-viewer-nonce", nonce)
        .send()
        .await
        .map_err(|e| ReadFail::Transport(e.to_string()))?;
    if !res.status().is_success() {
        return Err(ReadFail::Status(res.status().as_u16()));
    }
    let bytes = res.bytes().await.map_err(|e| ReadFail::Transport(e.to_string()))?;
    let plain = edet_node::serve::sealed::open_with(chain, &bytes, &sk)
        .map_err(|e| ReadFail::Unopened(format!("did not open ({e:?}): {}", String::from_utf8_lossy(&bytes))))?;
    serde_json::from_slice(&plain).map_err(|e| ReadFail::Unopened(format!("not JSON: {e}")))
}

/// **What became of a transaction, as the ones it is told to read it**:
/// `GET /tx/outcome/<hash>` read as member `member` (`read_as`). An outcome is
/// told to the ones who signed the transaction, to a validator, and, where
/// nobody signed it, to anybody (`views::tx_outcome`), and any other caller,
/// an anonymous one included, is told what an unknown hash is told. So a
/// harness that watches the transactions its founders sign polls as a founder
/// that validates, and one that asserts a hash is UNKNOWN does so as one as
/// well, or the assertion holds of every hash and says nothing. `{"status":
/// "unreachable"}` for a node that does not answer yet.
#[cfg(feature = "serve")]
pub async fn outcome_as(
    client: &reqwest::Client,
    port: u16,
    chain: &str,
    member: u64,
    secret: &[u8; 32],
    hash: &str,
) -> serde_json::Value {
    let path = format!("/tx/outcome/{hash}");
    match read_as(client, port, chain, member, secret, &path).await {
        Ok(v) => v,
        Err(ReadFail::Unopened(why)) => panic!("GET {path} on :{port}: {why}"),
        Err(ReadFail::Status(status)) => {
            serde_json::json!({ "status": "unreachable", "why": format!("HTTP {status}") })
        }
        Err(ReadFail::Transport(why)) => serde_json::json!({ "status": "unreachable", "why": why }),
    }
}

/// **Wait for the chain's epoch to reach wall-clock before computing a
/// window.**
///
/// A fresh chain climbs `MAX_EPOCH_ADVANCE_PER_BLOCK` epochs per block until
/// its clock catches up, so an expiry computed before that is already in the
/// past when the proposer includes the transaction — and the failure arrives
/// as `ET-TX-002` on a transaction that was about something else entirely.
/// A commit does not prove the catch-up is over: a submitter that RETRIES past
/// a stale window succeeds while the epoch is still climbing.
#[cfg(feature = "serve")]
pub async fn await_epoch_settled(client: &reqwest::Client, port: u16) -> u64 {
    let want = edet_kernel::constants::epoch_at(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("wall clock after the unix epoch")
            .as_secs(),
    );
    let mut patience = Patience::within(120);
    loop {
        let url = format!("http://127.0.0.1:{port}/network");
        let v: serde_json::Value = client
            .get(url)
            .send()
            .await
            .expect("GET /network")
            .json()
            .await
            .expect("GET /network returned non-JSON");
        let epoch = v["epoch"].as_u64().unwrap_or(0);
        if epoch >= want {
            return epoch;
        }
        if let Some(why) = patience.spent(&[v["height"].as_u64().unwrap_or(0)]) {
            panic!("the chain's epoch never reached wall-clock ({epoch} < {want}): {why}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// The 128-hex line a proving command prints: the proof of possession.
fn proof_line(out: &str) -> String {
    out.lines()
        .map(str::trim)
        .find(|l| l.len() == 128 && l.chars().all(|c| c.is_ascii_hexdigit()))
        .expect("the proof of possession, a 128-hex line")
        .to_string()
}

/// **The PROOFHEX of a founder's `--validator` entry**: `malachite prove`
/// for the consensus key in `file`, for the member whose genesis member key
/// is `member_key` on `chain_id`, as an operator runs it.
pub fn prove_founder(file: &Path, chain_id: &str, member_key: &[u8; 32]) -> String {
    let member_key = edet_node::block::hex32(member_key);
    proof_line(&run_cli_out(&[
        "malachite",
        "prove",
        "--key",
        file.to_str().unwrap(),
        "--chain-id",
        chain_id,
        "--member-key",
        &member_key,
    ]))
}

/// The same for the member at `address`, as a recovery's new key is proved
/// for the address the copied ledger holds.
pub fn prove_member(file: &Path, chain_id: &str, address: &[u8; 20]) -> String {
    let address: String = address.iter().map(|b| format!("{b:02x}")).collect();
    proof_line(&run_cli_out(&[
        "malachite",
        "prove",
        "--key",
        file.to_str().unwrap(),
        "--chain-id",
        chain_id,
        "--member",
        &address,
    ]))
}

/// The proof for a consensus secret the harness holds, minted in process for
/// the founder whose genesis member key is `member_key`.
pub fn founder_proof(secret: &[u8; 32], chain_id: &str, member_key: &[u8; 32]) -> String {
    let address = edet_state::State::address_of(chain_id, member_key);
    edet_state::possession::prove_consensus_key(secret, chain_id, &address)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// ----------------------------------------------- signals, and what a process is --

/// Send `sig` (`-STOP`, `-CONT`, `-KILL`) to the child at `slot`. Unix only,
/// as every engine test here is.
pub fn signal(cluster: &Cluster, slot: usize, sig: &str) {
    let status = Command::new("kill")
        .args([sig, &cluster.pid(slot).to_string()])
        .status()
        .expect("send a signal to the child");
    assert!(status.success(), "kill {sig} on slot {slot}");
}

/// The kernel's one-letter state of a process: `T` stopped, `S` or `R`
/// running, `Z` a corpse nobody reaped. `None` where `/proc` has no such
/// process. What a probe reads to ASSERT that a stop reached the process, not
/// only that the signal was sent.
pub fn process_state(pid: u32) -> Option<char> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // `pid (comm) S ...`: the command may hold spaces and parentheses, the
    // state follows the LAST closing one.
    stat.rsplit_once(')')?.1.trim_start().chars().next()
}

impl Cluster {
    /// Whether the child at `slot` is still running (it has not exited, been
    /// killed or halted itself). A validator that fail-stops exits non-zero
    /// (`engine_halt`), which this reads.
    pub fn running(&mut self, slot: usize) -> bool {
        matches!(self.0[slot].try_wait(), Ok(None))
    }
}

// ------------------------------------------------------ what the engine logs --
//
// The consensus core prints at INFO, which a node's default filter leaves out,
// so every probe that reads these runs its nodes under `RUST_LOG=info`
// (`info_logs`). A line reads `... INFO consensus{height=3 round=0}: <target>:
// Decided round=0 height=3 value=<hex>`: the span names the height consensus
// is deciding, the message the rest.

/// `RUST_LOG=info` for `spawn_env`.
pub fn info_logs() -> (&'static str, String) {
    ("RUST_LOG", "info".to_string())
}

/// The text of `line` after `marker`, if it has it.
fn after<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    line.split_once(marker).map(|(_, rest)| rest)
}

/// The value of `name=value` in `text`, up to the next whitespace.
fn named<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=");
    text.split_whitespace().find_map(|word| word.strip_prefix(key.as_str()))
}

/// The height of the consensus span a line was printed under.
fn span_height(line: &str) -> Option<u64> {
    after(line, "consensus{height=")?
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// One `Decided round=R height=H value=ID` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub height: u64,
    pub round: i64,
    pub value: String,
}

/// Every height the engine logged as decided, in order.
pub fn decisions(log: &str) -> Vec<Decision> {
    log.lines()
        .filter_map(|line| {
            let rest = after(line, ": Decided ")?;
            Some(Decision {
                height: named(rest, "height")?.parse().ok()?,
                round: named(rest, "round")?.parse().ok()?,
                value: named(rest, "value")?.to_string(),
            })
        })
        .collect()
}

/// One `Starting new round height=H round=R proposer=P` line: who the
/// consensus core says proposes the round, on the node that printed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Round {
    pub height: u64,
    pub round: i64,
    pub proposer: u64,
}

pub fn rounds(log: &str) -> Vec<Round> {
    log.lines()
        .filter_map(|line| {
            let rest = after(line, ": Starting new round ")?;
            Some(Round {
                height: named(rest, "height")?.parse().ok()?,
                round: named(rest, "round")?.parse().ok()?,
                proposer: named(rest, "proposer")?.parse().ok()?,
            })
        })
        .collect()
}

/// One `Proposing value id=ID height=H round=R` line, printed by the node
/// that proposes, and by that node alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub height: u64,
    pub round: i64,
    pub value: String,
}

pub fn proposals(log: &str) -> Vec<Proposal> {
    log.lines()
        .filter_map(|line| {
            let rest = after(line, ": Proposing value ")?;
            Some(Proposal {
                height: named(rest, "height")?.parse().ok()?,
                round: named(rest, "round")?.parse().ok()?,
                value: named(rest, "id")?.to_string(),
            })
        })
        .collect()
}

/// A vote at (height, round, kind) for a value id or `Nil`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cast {
    pub height: u64,
    pub round: i64,
    /// `Prevote` or `Precommit`.
    pub kind: String,
    pub value: String,
}

/// Every vote this node's log says it cast (`Voting vote_type=T value=V
/// round=R`), the height read off the span it was printed under.
pub fn votes_cast(log: &str) -> Vec<Cast> {
    log.lines()
        .filter_map(|line| {
            let rest = after(line, ": Voting ")?;
            Some(Cast {
                height: span_height(line)?,
                round: named(rest, "round")?.parse().ok()?,
                kind: named(rest, "vote_type")?.to_string(),
                value: named(rest, "value")?.to_string(),
            })
        })
        .collect()
}

/// Every vote this node's log says it received, with the validator that
/// signed it (`Received vote ... vote.msg=Prevote(height: H, round: R, value:
/// V, from: F)`). A vote is logged after its signature verified, so a line is
/// a vote `from` signed.
pub fn votes_received(log: &str) -> Vec<(Cast, u64)> {
    log.lines()
        .filter_map(|line| {
            let msg = after(line, "vote.msg=")?;
            let (kind, body) = msg.split_once('(')?;
            let body = body.split(')').next()?;
            let field = |name: &str| {
                let key = format!("{name}: ");
                body.split(", ").find_map(|part| part.strip_prefix(key.as_str()))
            };
            Some((
                Cast {
                    height: field("height")?.parse().ok()?,
                    round: field("round")?.parse().ok()?,
                    kind: kind.to_string(),
                    value: field("value")?.to_string(),
                },
                field("from")?.parse().ok()?,
            ))
        })
        .collect()
}

// ---------------------------------------------------- a chain with its own powers --
//
// `malachite testnet` gives every validator power 1 on the published dev keys.
// A chain whose validators differ in power is founded the way an operator
// founds one: a consensus key per validator, a proof of possession for it, a
// genesis naming the powers, and a home written per validator with its own
// listen address and peers (`genesis init`, `malachite init`).

/// A founder's MEMBER key: what the genesis names and what signs governance,
/// one per index under `tag`.
#[cfg(feature = "malachite")]
pub fn member_secret(tag: u8, i: usize) -> [u8; 32] {
    let mut s = [tag; 32];
    s[0] = i as u8;
    s
}

/// A fresh consensus key written to `file`; its public half, 64 hex characters.
#[cfg(feature = "malachite")]
pub fn keygen(file: &Path) -> String {
    run_cli_out(&["malachite", "keygen", "--out", file.to_str().unwrap()])
        .lines()
        .map(str::trim)
        .find(|l| l.len() == 64 && l.chars().all(|c| c.is_ascii_hexdigit()))
        .expect("keygen prints the public half as a 64-hex line")
        .to_string()
}

/// A founded chain: its genesis file and each validator's consensus key, the
/// key file of validator `i` being `home/key<i>.json`.
#[cfg(feature = "malachite")]
pub struct Founded {
    pub genesis: PathBuf,
    pub consensus_hex: Vec<String>,
}

/// Found a chain `chain_id` whose validator `i` is member `i`, holds
/// `powers[i]`, and has a consensus key `home/key<i>.json` with its proof of
/// possession (`malachite prove`). Members 0 and 1 declare a larger seed, the
/// others the least a founding validator must (`check_founding_validators_seed`).
#[cfg(feature = "malachite")]
pub fn found(home: &Path, chain_id: &str, tag: u8, powers: &[u64]) -> Founded {
    std::fs::create_dir_all(home).expect("scratch home");
    let consensus_hex: Vec<String> = (0..powers.len()).map(|i| keygen(&home.join(format!("key{i}.json")))).collect();
    let genesis = home.join("genesis.json");
    let mut args: Vec<String> = vec![
        "genesis".into(),
        "init".into(),
        "--chain-id".into(),
        chain_id.into(),
        "--out".into(),
        genesis.to_str().unwrap().into(),
    ];
    for (i, (ck, power)) in consensus_hex.iter().zip(powers).enumerate() {
        let member = edet_node::block::pubkey_of(&member_secret(tag, i));
        let proof = prove_founder(&home.join(format!("key{i}.json")), chain_id, &member);
        args.push("--validator".into());
        args.push(format!("{i}:{}:{ck}:{power}:{proof}", edet_node::block::hex32(&member)));
        args.push("--seed-member".into());
        args.push(format!("{i}:{}", if i < 2 { 5000 } else { 100 }));
    }
    run_cli(&args.iter().map(String::as_str).collect::<Vec<_>>());
    Founded { genesis, consensus_hex }
}

/// The peer entry that names validator `consensus_hex` at `ip:port`, as
/// `config.toml` lists it.
#[cfg(feature = "malachite")]
pub fn peer_entry(ip: &str, port: u16, consensus_hex: &str) -> String {
    let id = edet_node::engine_node::peer_id_of_public(&edet_node::block::unhex32(consensus_hex).expect("64 hex"))
        .expect("an Ed25519 key");
    format!("/ip4/{ip}/tcp/{port}/p2p/{id}")
}

/// Write validator `i`'s home `home/<i>` (`malachite init`): listening on
/// `listen` (a multiaddr), naming `peers`, its metrics port configured and
/// never bound.
#[cfg(feature = "malachite")]
pub fn init_home(home: &Path, founded: &Founded, i: usize, listen: &str, peers: &[String], metrics_port: u16) {
    let home_i = home.join(i.to_string());
    let key = home.join(format!("key{i}.json"));
    let metrics = metrics_port.to_string();
    let peers = peers.join(",");
    run_cli(&[
        "malachite",
        "init",
        "--home",
        home_i.to_str().unwrap(),
        "--genesis",
        founded.genesis.to_str().unwrap(),
        "--key",
        key.to_str().unwrap(),
        "--listen",
        listen,
        "--peers",
        &peers,
        "--metrics-port",
        &metrics,
    ]);
}
