//! **A validator killed at any moment, and one restarted over torn files.**
//! Every other harness here stops a node politely (`drop` of a `Cluster`) or
//! with a signal it can survive; the store's own tests tear files in process.
//! Nothing killed a real validator in the middle of a write and started it
//! again. Here a validator is killed with `SIGKILL`, which gives it no chance
//! to finish a syscall sequence, at a moment a seeded generator draws, while a
//! steady load of valid signed transactions keeps blocks and snapshots
//! coming.
//!
//! **What a kill can leave.** A killed process loses nothing it has finished
//! writing (the page cache outlives it): what it leaves is a file in the
//! middle of its writes. A log frame is three `write` calls (length, digest,
//! payload), so a kill between them leaves a torn tail; a snapshot is staged
//! in `snapshot.tmp`, an undecided cache in `undecided.tmp` and a compaction
//! in `<log>.compact`, each renamed only when whole, so a kill leaves the
//! temporary beside the live file. The store opens over each by contract
//! (`Store::open`): a torn tail is cut and kept as `<log>.torn-at-<offset>`
//! and named, a stale `.compact` is removed, a stale temporary is overwritten
//! by the next create.
//!
//! **What this cannot show.** Fsync and power-loss semantics: a kill never
//! loses a write the process finished, so a file the disk would have lost
//! after an acknowledged `sync_data` cannot be made here. That is
//! `malachite_powercut`, which cuts a validator's disk under it (root,
//! `just powercut`). The files in the second
//! probe are written by hand to stand for what a power cut would leave; they
//! show the store opens over them, not that a disk leaves them.
//!
//! Three probes:
//!   - `a_validator_killed_at_any_moment_restarts_and_agrees`: forty
//!     seeded kills of one of four validators (snapshots every four blocks,
//!     the log kept to twenty-four so compactions run), each restarted at once and
//!     waited back to the tip, under a steady load. At the end all four agree
//!     at every height they share, in the polls and in the stores byte for
//!     byte, every one reached the tip, none logged a halt, and every store
//!     reopens. **It also asserts that a kill landed mid-write**: a temporary
//!     or a compaction in flight at the kill, or a torn tail at the restart.
//!     A run whose kills all landed between writes passes nothing: it fails
//!     saying so;
//!   - `a_validator_restarted_over_torn_files_recovers`: the files a power
//!     cut leaves, written by hand while a validator is down: a log torn in
//!     the middle of its last frame, a partial frame on the certificate log, a
//!     half snapshot and a garbage undecided cache in their temporaries, a half
//!     compaction. It opens, names what it cut, keeps the tails, removes the
//!     compaction, catches up and agrees; and at its next start it names the
//!     tails it kept, with their bytes;
//!   - `a_corrupt_snapshot_is_refused_loudly_and_never_started_from`: a byte of
//!     the snapshot flipped while the validator is down.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_crash --test-threads=1
//!
//! Consensus ports 29120, 29130 and 29140 (four each), client ports 7720–7723,
//! 7725–7728 and 7730–7733, metrics base 29400: clear of every other engine
//! harness. The homes are under the target directory, on the disk, where a
//! sync takes the time a sync takes and a kill has a window to land in.
#![cfg(feature = "malachite")]

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod common;
use common::load::{every_pair, Load};
use common::{
    compare_stores, fail_stop_lines, heights, node_log, read_status, run_cli_env, scratch_on_disk, spawn_env, Budget,
    Cluster, Watch, XorShift,
};

const NODES: usize = 4;
/// Snapshots every four blocks, so that a kill lands in one often; the log
/// kept to twenty-four blocks (the floor is two intervals), so that a
/// compaction is started every eight blocks or so and, copied in a moment but
/// handed over at the next snapshot, is in flight for a good part of the time.
/// A restart is immediate, so twenty-four blocks is more than the few the
/// others commit while it boots.
const SNAPSHOT_INTERVAL: u64 = 4;
const PRUNE_MARGIN: u64 = 24;
/// Files a kill in the middle of a write leaves beside the live ones.
const TEMPORARIES: [&str; 5] =
    ["snapshot.tmp", "snapshot.prev.tmp", "undecided.tmp", "wal.bin.compact", "certificates.bin.compact"];

/// A cluster of this harness: where it lives, the client ports its validators
/// serve, and whether the log is kept short enough to compact. The probes that
/// tear a validator's files and leave it down for a while keep the log whole,
/// so that what it missed is always under the floor its peers serve from.
struct Rig {
    home: PathBuf,
    ports: Vec<u16>,
    short_log: bool,
}

impl Rig {
    fn new(name: &str, consensus_base: u16, first_client: u16, short_log: bool) -> Rig {
        Rig { home: testnet(name, consensus_base), ports: client_ports(first_client), short_log }
    }

    fn env(&self) -> Vec<(&'static str, String)> {
        let mut env = vec![("EDET_SNAPSHOT_INTERVAL", SNAPSHOT_INTERVAL.to_string())];
        if self.short_log {
            env.push(("EDET_PRUNE_MARGIN_BLOCKS", PRUNE_MARGIN.to_string()));
        }
        env
    }

    fn live(&self) -> Vec<usize> {
        (0..NODES).collect()
    }

    fn start_all(&self) -> Cluster {
        spawn_env(&self.home, &self.live(), |i| extra(&self.ports, i), &self.env())
    }

    /// Start node `i` again in place of the one that was killed.
    fn restart(&self, cluster: &mut Cluster, i: usize) {
        let mut fresh = spawn_env(&self.home, &[i], |slot| extra(&self.ports, slot), &self.env());
        cluster.0[i] = fresh.0.remove(0);
    }
}

fn testnet(name: &str, consensus_base: u16) -> PathBuf {
    let home = scratch_on_disk(name);
    run_cli_env(
        &["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", &NODES.to_string()],
        &[("EDET_CONSENSUS_BASE_PORT", consensus_base.to_string()), ("EDET_METRICS_BASE_PORT", "29400".to_string())],
    );
    home
}

/// The client ports of a cluster whose first is `first`.
fn client_ports(first: u16) -> Vec<u16> {
    (0..NODES as u16).map(|i| first + i).collect()
}

/// The arguments node `i` starts with: its client port and the others' to
/// gossip transactions to.
fn extra(ports: &[u16], i: usize) -> Vec<String> {
    let peers: Vec<String> = ports.iter().map(|p| format!("http://127.0.0.1:{p}")).collect();
    vec!["--client-port".into(), ports[i].to_string(), "--client-peers".into(), peers.join(",")]
}

/// `SIGKILL` the node's process and reap it.
fn kill(cluster: &mut Cluster, i: usize) {
    let child = &mut cluster.0[i];
    child.kill().expect("SIGKILL the validator");
    child.wait().expect("reap the validator");
}

fn store_dir(home: &Path, i: usize) -> PathBuf {
    home.join(i.to_string()).join("edet-store")
}

/// Block until node `port` serves and the chain's clock has caught up with the
/// wall (`common::await_epoch_settled`), so a transaction's window is not
/// already behind the chain.
fn settle(port: u16) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    rt.block_on(async {
        let client = common::client();
        common::await_health(&client, &[port], Duration::from_secs(120)).await;
        common::await_epoch_settled(&client, port, Duration::from_secs(240)).await;
    });
}

/// The whole frames of a log (`[len: u32][digest: 32][payload]`): where each
/// starts and how long its payload is, and where the last whole one ends.
fn whole_frames(path: &Path) -> (Vec<(u64, u64)>, u64) {
    let bytes = std::fs::read(path).unwrap_or_default();
    let (mut frames, mut at) = (Vec::new(), 0usize);
    while at + 36 <= bytes.len() {
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes")) as usize;
        if at + 36 + len > bytes.len() {
            break;
        }
        frames.push((at as u64, len as u64));
        at += 36 + len;
    }
    (frames, at as u64)
}

/// How many bytes of a log are a frame that was never completed.
fn torn_bytes(path: &Path) -> u64 {
    let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    len - whole_frames(path).1
}

/// The temporaries present in a store directory.
fn temporaries(dir: &Path) -> Vec<String> {
    TEMPORARIES
        .iter()
        .filter(|name| dir.join(name).exists())
        .map(|n| n.to_string())
        .collect()
}

/// The `*.torn-at-*` files in a store directory, with their sizes.
fn kept_tails(dir: &Path) -> Vec<(String, u64)> {
    let mut kept: Vec<(String, u64)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.contains(".torn-at-").then(|| (name, e.metadata().map_or(0, |m| m.len())))
        })
        .collect();
    kept.sort();
    kept
}

/// What one kill left, seen before the node was started again.
#[derive(Debug, Default)]
struct Landing {
    cycle: usize,
    victim: usize,
    delay: Duration,
    /// Temporaries in the store at the kill.
    temporaries: Vec<String>,
    /// Bytes of an unfinished frame at the end of the block log and of the
    /// certificate log.
    torn: (u64, u64),
}

impl Landing {
    fn mid_write(&self) -> bool {
        !self.temporaries.is_empty() || self.torn != (0, 0)
    }
}

/// The height node `i` reports.
fn height_of(home: &Path, i: usize) -> u64 {
    read_status(home, i).map(|s| s.height).unwrap_or(0)
}

/// **Four validators, one killed at a seeded moment and started again, again
/// and again, and they agree.**
///
/// Forty cycles, after the chain has grown past the log it keeps (so that
/// compactions are running from the first kill): the victim and the delay (0 to 1,500 ms after the last
/// restart settled) come from a seeded generator; the kill is `SIGKILL`; the
/// victim is started again at once and waited to the height the others stood
/// at when it started, under the stall rule of `common::Budget`. A load of
/// signed purchases runs throughout, so blocks carry something and snapshots
/// fall every four.
///
/// At the end, after a quiet stretch in which all four commit together:
///   - every height the polls caught on two nodes agrees, and so does every
///     height two stores hold, byte for byte;
///   - every node is at the tip and none exited or logged a halt, a safety
///     failure or a panic;
///   - every store reopens as a replica would open it (`Replica::open`: its
///     snapshot digest, its replay audited, every block's commitment held);
///   - the load committed transactions, so the blocks were not empty;
///   - **a kill landed mid-write** (see above). The count of each kind is
///     printed.
///
/// Mutation that bites: write the snapshot over the live file instead of
/// renaming it whole into place, with a pause between the truncate and the
/// write: a kill in that window leaves a snapshot nobody can read, the victim
/// is refused at its start and never comes back (`did not come back`).
#[test]
fn a_validator_killed_at_any_moment_restarts_and_agrees() {
    const CYCLES: usize = 40;
    let rig = Rig::new("malachite-crash", 29120, 7720, true);
    let (home, ports) = (rig.home.clone(), rig.ports.clone());
    let live: Vec<usize> = (0..NODES).collect();
    let mut cluster = rig.start_all();
    let mut watch = Watch::new(&home, &live, Budget::STALL);
    let reach = |height: u64| move |home: &Path, live: &[usize]| live.iter().all(|&i| height_of(home, i) >= height);
    watch
        .run_until(Duration::from_secs(300), reach(5))
        .unwrap_or_else(|why| panic!("the cluster never reached height 5: {why}"));
    settle(ports[0]);
    let load = Load::start(ports.clone(), every_pair(4), Duration::from_millis(400), 1_000_000);
    watch
        .run_until(Duration::from_secs(300), reach(PRUNE_MARGIN + 16))
        .unwrap_or_else(|why| panic!("the cluster never grew past the log it keeps: {why}"));

    let mut rng = XorShift::new(0xC4A5_0001);
    let mut landings = Vec::new();
    for cycle in 0..CYCLES {
        let victim = rng.below(NODES as u64) as usize;
        let delay = rng.between(Duration::ZERO, Duration::from_millis(1500));
        watch
            .run_for(delay)
            .unwrap_or_else(|why| panic!("cycle {cycle}: the cluster stopped before the kill: {why}"));

        kill(&mut cluster, victim);
        let dir = store_dir(&home, victim);
        let landing = Landing {
            cycle,
            victim,
            delay,
            temporaries: temporaries(&dir),
            torn: (torn_bytes(&dir.join("wal.bin")), torn_bytes(&dir.join("certificates.bin"))),
        };
        rig.restart(&mut cluster, victim);

        // Back to the height the others stood at when it was started, and no
        // node has to have stopped on the way.
        let others: Vec<usize> = live.iter().copied().filter(|&i| i != victim).collect();
        let tip = heights(&home, &others).into_iter().max().unwrap_or(0);
        watch
            .run_until(Duration::from_secs(300), |home, _| height_of(home, victim) > tip)
            .unwrap_or_else(|why| {
                panic!(
                    "cycle {cycle}: node {victim}, killed after {delay:?} with {landing:?}, did not come back to {tip}: \
                     {why}\n{}",
                    node_log(&home, victim).lines().rev().take(25).collect::<Vec<_>>().join("\n")
                )
            });
        landings.push(landing);
    }

    // A quiet stretch: no more kills, and all four committing together.
    let tip = heights(&home, &live).into_iter().max().unwrap_or(0);
    watch
        .run_until(Duration::from_secs(300), reach(tip + 5))
        .unwrap_or_else(|why| panic!("the four did not all go on past {tip} after the last restart: {why}"));
    let (submitted, queued, ok, rejected, lost) = load.stats.counts();
    let codes = load.stats.codes_line();
    drop(load);

    let mid_write: Vec<&Landing> = landings.iter().filter(|l| l.mid_write()).collect();
    let by_kind = |name: &str| landings.iter().filter(|l| l.temporaries.iter().any(|t| t == name)).count();
    let torn_wal = landings.iter().filter(|l| l.torn.0 > 0).count();
    let torn_certs = landings.iter().filter(|l| l.torn.1 > 0).count();
    eprintln!(
        "crash: {CYCLES} kills, {} mid-write: snapshot.tmp {}, undecided.tmp {}, wal.bin.compact {}, \
         certificates.bin.compact {}, snapshot.prev.tmp {}, torn wal {torn_wal}, torn certificates {torn_certs}",
        mid_write.len(),
        by_kind("snapshot.tmp"),
        by_kind("undecided.tmp"),
        by_kind("wal.bin.compact"),
        by_kind("certificates.bin.compact"),
        by_kind("snapshot.prev.tmp"),
    );
    eprintln!("crash: load {submitted} submitted, {queued} queued, {ok} committed, {rejected} rejected, {lost} lost; codes: {codes}");
    for l in &mid_write {
        eprintln!(
            "crash:   cycle {} node {} after {:?}: {:?}, torn {:?}",
            l.cycle, l.victim, l.delay, l.temporaries, l.torn
        );
    }

    assert!(watch.seen.disagreement().is_none(), "{:?}", watch.seen.disagreement());
    assert!(
        watch.seen.common_heights().len() >= 30,
        "only {} heights were caught on all four",
        watch.seen.common_heights().len()
    );
    assert!(cluster.exited().is_empty(), "a node exited: {:?}", cluster.exited());
    for &i in &live {
        assert!(fail_stop_lines(&home, i).is_empty(), "node {i} stopped: {:?}", fail_stop_lines(&home, i));
    }
    assert!(ok > 0, "the load never committed a transaction: {submitted} submitted, {queued} queued; codes: {codes}");
    assert!(
        !mid_write.is_empty(),
        "none of {CYCLES} kills landed in the middle of a write (no temporary, no compaction in flight, no torn \
         tail): the files were never torn, and nothing here was shown about a store that is: raise CYCLES"
    );

    drop(cluster);
    let compared = compare_stores(&home, &live).unwrap_or_else(|split| panic!("the stores disagree: {split}"));
    assert!(compared as u64 >= PRUNE_MARGIN / 2, "only {compared} heights are held by two stores");
    for &i in &live {
        let app = edet_node::engine_node::EdetApp::at(home.join(i.to_string()), None);
        let genesis = app.load_genesis().expect("the node's genesis");
        let state = edet_node::engine_node::genesis_state(&genesis).expect("its state");
        let replica = edet_node::replica::Replica::open(store_dir(&home, i), state, SNAPSHOT_INTERVAL)
            .unwrap_or_else(|e| panic!("node {i}'s store does not reopen: {e}"));
        assert!(
            replica.height >= height_of(&home, i).saturating_sub(1),
            "node {i}'s store reopens at {}, below the {} it reported",
            replica.height,
            height_of(&home, i)
        );
    }
    eprintln!("crash: {compared} heights held by two or more stores, all byte for byte equal; every store reopens");
    let _ = std::fs::remove_dir_all(&home);
}

/// Write `bytes` to a new file (replacing one).
fn put(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}

/// What a node said since byte `from` of its log.
fn said_since(home: &Path, i: usize, from: usize) -> String {
    node_log(home, i).get(from..).unwrap_or_default().to_string()
}

/// **The files a power cut leaves, written by hand while a validator is
/// down, and the validator recovers over them.**
///
/// The victim is killed. Beside it the other three go on. In its store:
/// `wal.bin` is cut in the middle of its last frame; a partial frame (a
/// header that claims 500 bytes and twenty of them) is appended to
/// `certificates.bin`; `snapshot.tmp` holds half a snapshot, `undecided.tmp`
/// garbage and `wal.bin.compact` half a log. It is started, and:
///   - it opens, and says so, with the offset it cut at and the bytes it kept,
///     for the log and for the certificates;
///   - the kept tails are on disk, each the size of what was cut;
///   - the half compaction is gone, and the stale temporaries do not outlive
///     the next snapshot and the next undecided write;
///   - it catches up to the tip and agrees with the other three, in the polls
///     and in the stores;
///   - killed and started once more, it names the tails it kept beside its logs,
///     and their bytes, as the runbook says it does at every start.
///
/// Mutations that bite, each on its own: do not cut the log's torn tail at open
/// (the cut is not named, no tail is kept); do not cut the certificates'; do
/// not remove a stale `.compact` (the half compaction is still there).
#[test]
fn a_validator_restarted_over_torn_files_recovers() {
    const VICTIM: usize = 3;
    let rig = Rig::new("malachite-torn", 29130, 7725, false);
    let home = rig.home.clone();
    let live: Vec<usize> = (0..NODES).collect();
    let mut cluster = rig.start_all();
    let mut watch = Watch::new(&home, &live, Budget::STALL);
    watch
        .run_until(Duration::from_secs(300), |home, live| live.iter().all(|&i| height_of(home, i) >= 24))
        .unwrap_or_else(|why| panic!("the cluster never reached height 24: {why}"));

    kill(&mut cluster, VICTIM);
    let dir = store_dir(&home, VICTIM);
    let (wal, certs) = (dir.join("wal.bin"), dir.join("certificates.bin"));

    // The log, torn in the middle of its last frame.
    let (frames, _) = whole_frames(&wal);
    let &(last_at, last_len) = frames.last().expect("a block log with frames");
    let wal_whole = last_at;
    let wal_len = last_at + 36 + last_len / 2;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&wal)
        .expect("open the log")
        .set_len(wal_len)
        .expect("tear it");
    // The certificates, with a partial frame after the last whole one.
    let (_, certs_whole) = whole_frames(&certs);
    let partial: Vec<u8> = [500u32.to_le_bytes().to_vec(), vec![0xAB; 32], vec![0xCD; 20]].concat();
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&certs)
        .expect("open the certificates");
    file.write_all(&partial).expect("append the partial frame");
    drop(file);
    // The temporaries: half a snapshot, garbage, half a compaction.
    let snapshot = std::fs::read(dir.join("snapshot.bin")).expect("a snapshot");
    put(&dir.join("snapshot.tmp"), &snapshot[..snapshot.len() / 2]);
    let mut rng = XorShift::new(0xC4A5_0002);
    let garbage: Vec<u8> = (0..300).map(|_| rng.next() as u8).collect();
    put(&dir.join("undecided.tmp"), &garbage);
    let log = std::fs::read(&wal).expect("the torn log");
    put(&dir.join("wal.bin.compact"), &log[..log.len() / 2]);
    let (wal_torn, certs_torn) = (wal_len - wal_whole, partial.len() as u64);
    assert_eq!((torn_bytes(&wal), torn_bytes(&certs)), (wal_torn, certs_torn), "the files are torn as meant");
    assert_eq!(temporaries(&dir).len(), 3, "and the three temporaries stand: {:?}", temporaries(&dir));

    let said_before = node_log(&home, VICTIM).len();
    rig.restart(&mut cluster, VICTIM);
    let others: Vec<usize> = live.iter().copied().filter(|&i| i != VICTIM).collect();
    let tip = heights(&home, &others).into_iter().max().unwrap_or(0);
    watch
        .run_until(Duration::from_secs(300), |home, _| height_of(home, VICTIM) >= tip + 8)
        .unwrap_or_else(|why| {
            panic!(
                "the validator did not recover over its torn files: {why}\n{}",
                said_since(&home, VICTIM, said_before)
            )
        });

    let said = said_since(&home, VICTIM, said_before);
    assert!(
        said.contains(&format!("wal.bin ended in {wal_torn} bytes of a frame that was never completed"))
            && said.contains(&format!("Cut at offset {wal_whole};")),
        "the log's cut is named with its bytes and offset:\n{said}"
    );
    assert!(
        said.contains(&format!("certificates.bin ended in {certs_torn} bytes of a frame that was never completed"))
            && said.contains(&format!("Cut at offset {certs_whole};")),
        "the certificates' cut is named with its bytes and offset:\n{said}"
    );
    let kept = kept_tails(&dir);
    assert_eq!(
        kept,
        vec![
            (format!("certificates.bin.torn-at-{certs_whole}"), certs_torn),
            (format!("wal.bin.torn-at-{wal_whole}"), wal_torn),
        ],
        "the cut tails are kept, each the size of what was cut"
    );
    assert!(!dir.join("wal.bin.compact").exists(), "the half compaction is removed at open");
    for (stale, by_hand) in [("snapshot.tmp", &snapshot[..snapshot.len() / 2]), ("undecided.tmp", &garbage[..])] {
        assert!(
            std::fs::read(dir.join(stale)).ok().as_deref() != Some(by_hand),
            "{stale} still holds what was written by hand, eight blocks and two snapshots on"
        );
    }
    assert!(cluster.exited().is_empty(), "a node exited");
    watch.run_for(Duration::from_secs(10)).unwrap_or_else(|why| panic!("{why}"));
    assert!(watch.seen.disagreement().is_none(), "{:?}", watch.seen.disagreement());
    assert!(
        watch.seen.common_heights().iter().any(|&h| h > tip),
        "the four were never seen together past {tip}: {:?}",
        watch.seen.common_heights()
    );

    // The next start names what the last one kept.
    kill(&mut cluster, VICTIM);
    let said_before = node_log(&home, VICTIM).len();
    rig.restart(&mut cluster, VICTIM);
    let tip = heights(&home, &others).into_iter().max().unwrap_or(0);
    watch
        .run_until(Duration::from_secs(300), |home, _| height_of(home, VICTIM) >= tip + 3)
        .unwrap_or_else(|why| panic!("the validator did not come back a second time: {why}"));
    let said = said_since(&home, VICTIM, said_before);
    let bytes = wal_torn + certs_torn;
    assert!(
        said.contains(&format!("2 torn tail(s) an earlier open cut off its logs are kept beside them, {bytes} bytes"))
            && said.contains(&format!("certificates.bin.torn-at-{certs_whole}, wal.bin.torn-at-{wal_whole}")),
        "the next start names the kept tails and their bytes:\n{said}"
    );
    assert_eq!(kept_tails(&dir).len(), 2, "and the node removes none of them");
    for &i in &live {
        assert!(fail_stop_lines(&home, i).is_empty(), "node {i} stopped: {:?}", fail_stop_lines(&home, i));
    }
    assert!(cluster.exited().is_empty(), "a node exited");

    drop(cluster);
    let compared = compare_stores(&home, &live).unwrap_or_else(|split| panic!("the stores disagree: {split}"));
    eprintln!("torn: recovered over a log torn at {wal_whole} ({wal_torn} bytes) and certificates at {certs_whole} ({certs_torn}); {compared} heights held by two stores, equal");
    let _ = std::fs::remove_dir_all(&home);
}

/// Flip one bit of the byte `at` bytes into a file.
fn flip(path: &Path, at: u64) {
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .expect("open the file");
    let mut byte = [0u8; 1];
    file.seek(SeekFrom::Start(at)).expect("seek");
    file.read_exact(&mut byte).expect("read a byte");
    byte[0] ^= 0x01;
    file.seek(SeekFrom::Start(at)).expect("seek");
    file.write_all(&byte).expect("write the byte");
}

/// Wait for node `i`'s process to end by itself, and say how and what it said
/// since byte `from` of its log. A process still running after two minutes is
/// a failure naming what it said.
fn ends_by_itself(cluster: &mut Cluster, home: &Path, i: usize, from: usize) -> (std::process::ExitStatus, String) {
    let started = Instant::now();
    loop {
        if let Some(status) = cluster.0[i].try_wait().expect("wait") {
            return (status, said_since(home, i, from));
        }
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "the node is still running over what should have ended it:\n{}",
            said_since(home, i, from)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// **A snapshot with a flipped bit is refused, loudly, wherever it is
/// flipped, and the node never starts from it.**
///
/// The store's contract (`Store::read_snapshot`, `Replica::open`): a snapshot
/// is read only if its digest over the shape, the height and the state holds,
/// and a digest that does not is `StoreError::Corrupt`, which `Replica::open`
/// returns and the node does not start over. Nothing falls back to
/// `snapshot.prev.bin` (only `export-snapshot` reads that) and nothing starts
/// the node from an empty ledger: a validator that did would sign for a state
/// no other holds.
///
/// So the assertion is the refusal, in the open, for a bit flipped in each part
/// of the file (the magic, the shape stamp, the height, the digest, the middle
/// of the state, its last byte): the process exits non-zero, the line it exits
/// with names the store and the digest, it commits nothing, writes no `HALT:`
/// (it never started) and leaves the file as it found it, as it leaves the log
/// whole. Beside it:
///   - a flipped bit in `snapshot.prev.bin` is NOT noticed by a start (nothing
///     reads that file at a start): the node starts and carries on. It is
///     read, and checked as the latest is, only by `export-snapshot`; and
///   - the file removed, the node replays its log from the genesis and
///     catches up: the way out of a refusal on a chain whose log still starts
///     at height 1, which one pruned below a snapshot does not have (the
///     operator then carries a peer's snapshot in with `import-snapshot`).
///
/// Mutation that bites: do not hold a snapshot to its digest (`no-digest`): a
/// flipped bit is met later, in the decode, and the refusal says `snapshot
/// decode: invalid value` and not the digest, which the probe holds it to; a
/// flip the decode does not meet would start the node over a wrong state.
#[test]
fn a_corrupt_snapshot_is_refused_loudly_and_never_started_from() {
    const VICTIM: usize = 3;
    let rig = Rig::new("malachite-snapshot", 29140, 7730, false);
    let home = rig.home.clone();
    let live = rig.live();
    let mut cluster = rig.start_all();
    let mut watch = Watch::new(&home, &live, Budget::STALL);
    watch
        .run_until(Duration::from_secs(300), |home, live| live.iter().all(|&i| height_of(home, i) >= 20))
        .unwrap_or_else(|why| panic!("the cluster never reached height 20: {why}"));

    kill(&mut cluster, VICTIM);
    let dir = store_dir(&home, VICTIM);
    let (snapshot, previous) = (dir.join("snapshot.bin"), dir.join("snapshot.prev.bin"));
    let good = std::fs::read(&snapshot).expect("a snapshot");
    let good_previous = std::fs::read(&previous).expect("a previous snapshot");
    let log = std::fs::read(dir.join("wal.bin")).expect("the log");
    let len = good.len() as u64;
    let before = height_of(&home, VICTIM);
    // The header is the magic (8), the shape stamp (4), the height (8) and the
    // digest (32).
    let parts = [
        ("the magic", 0),
        ("the shape stamp", 9),
        ("the height", 13),
        ("the digest", 30),
        ("the middle of the state", len / 2),
        ("the last byte of the state", len - 1),
    ];
    for (what, at) in parts {
        std::fs::write(&snapshot, &good).expect("put the snapshot back");
        flip(&snapshot, at);
        let corrupt = std::fs::read(&snapshot).expect("the corrupt snapshot");
        let said_before = node_log(&home, VICTIM).len();
        rig.restart(&mut cluster, VICTIM);
        let (status, said) = ends_by_itself(&mut cluster, &home, VICTIM, said_before);
        eprintln!("snapshot: a bit flipped in {what}: {status}: {}", said.lines().last().unwrap_or(""));
        assert!(!status.success(), "{what}: the refusal exits non-zero: {status}");
        assert!(
            said.contains("corrupt store: snapshot digest mismatch") && said.contains("edet-store"),
            "{what}: the refusal names the store and the digest:\n{said}"
        );
        assert!(!said.contains("HALT:"), "{what}: it never started, so it halted nothing:\n{said}");
        assert_eq!(height_of(&home, VICTIM), before, "{what}: it committed nothing");
        assert_eq!(
            std::fs::read(&snapshot).expect("the snapshot"),
            corrupt,
            "{what}: the file is left as it was found"
        );
        assert_eq!(std::fs::read(dir.join("wal.bin")).expect("the log"), log, "{what}: and the log is untouched");
        assert!(kept_tails(&dir).is_empty(), "{what}: nothing was cut or moved aside");
    }

    // The three others never noticed.
    let others: Vec<usize> = live.iter().copied().filter(|&i| i != VICTIM).collect();
    let tip = heights(&home, &others).into_iter().max().unwrap_or(0);
    watch
        .run_until(Duration::from_secs(120), |home, _| others.iter().all(|&i| height_of(home, i) >= tip + 5))
        .unwrap_or_else(|why| panic!("three of four go on committing: {why}"));

    // The previous snapshot, flipped: a start does not read it.
    std::fs::write(&snapshot, &good).expect("put the snapshot back");
    flip(&previous, good_previous.len() as u64 / 2);
    rig.restart(&mut cluster, VICTIM);
    let tip = heights(&home, &others).into_iter().max().unwrap_or(0);
    watch
        .run_until(Duration::from_secs(300), |home, _| height_of(home, VICTIM) >= tip + 3)
        .unwrap_or_else(|why| panic!("a start over a corrupt previous snapshot did not carry on: {why}"));
    assert!(cluster.exited().is_empty(), "a node exited");
    eprintln!("snapshot: a corrupt snapshot.prev.bin did not stop a start");

    // The latest removed: the log is replayed from the genesis.
    kill(&mut cluster, VICTIM);
    std::fs::remove_file(&snapshot).expect("remove the snapshot");
    std::fs::write(&previous, &good_previous).expect("put the previous snapshot back");
    rig.restart(&mut cluster, VICTIM);
    let tip = heights(&home, &others).into_iter().max().unwrap_or(0);
    watch
        .run_until(Duration::from_secs(300), |home, _| height_of(home, VICTIM) >= tip + 3)
        .unwrap_or_else(|why| {
            panic!(
                "the validator did not replay its log from the genesis: {why}\n{}",
                node_log(&home, VICTIM).lines().rev().take(20).collect::<Vec<_>>().join("\n")
            )
        });
    assert!(cluster.exited().is_empty(), "a node exited");
    watch.run_for(Duration::from_secs(10)).unwrap_or_else(|why| panic!("{why}"));
    assert!(watch.seen.disagreement().is_none(), "{:?}", watch.seen.disagreement());
    for &i in &live {
        assert!(fail_stop_lines(&home, i).is_empty(), "node {i} stopped: {:?}", fail_stop_lines(&home, i));
    }
    drop(cluster);
    let compared = compare_stores(&home, &live).unwrap_or_else(|split| panic!("the stores disagree: {split}"));
    eprintln!("snapshot: replayed from the genesis, and {compared} heights held by two stores are equal");
    let _ = std::fs::remove_dir_all(&home);
}
