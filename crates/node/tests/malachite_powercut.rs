//! **A validator whose power is cut at any moment, and it comes back and
//! agrees.** `malachite_crash` kills a validator, and a killed process loses
//! nothing it wrote: the page cache outlives it. A power cut loses the page
//! cache too: every write no sync had sent to the disk. What a validator
//! keeps across one is what it synced, in the order it synced it: the block
//! log and the certificates (`Store`), the snapshot and the undecided cache,
//! each renamed into place and its directory synced, and the consensus WAL,
//! which the engine flushes before a signed vote leaves the node.
//!
//! **The cut.** Validator 3's store and consensus WAL live on a disk that
//! `scripts/powercut.sh` keeps (ext4 on a device-mapper device over a loop
//! file), run as root beside the harness. At a cut the helper stops the node
//! (`SIGSTOP`: it acts on nothing after this instant), turns the device to drop
//! every write, kills the node, unmounts the file system (losing what the page
//! cache held) and mounts it again over a device made afresh. The digests of
//! the files at the stop and after the mount say what the cut lost.
//!
//!   - `a_validator_cut_off_at_any_moment_restarts_and_agrees`: forty cuts,
//!     half at a seeded moment and half while a snapshot is being written,
//!     each followed by a restart and a wait back to the tip, under a load. At
//!     the end all four agree in the polls and in the stores, none halted,
//!     every store reopens, no validator heard two different votes from
//!     validator 3 at one height, round and type, and the engine's
//!     equivocation counters stand at zero on every node. A start the engine
//!     refuses on its own consensus log is met as runbook section 4 says a
//!     person meets it (`log-aside`), and the run fails at the end if any cut
//!     needed that. **It also asserts
//!     that a cut lost something**: a file whose bytes at the stop differ
//!     from the ones on the disk after it. A run whose cuts all landed with
//!     nothing unsynced passes nothing, and fails saying so.
//!
//! Needs root for the helper, so not in `ci` and ignored in `engine-test`:
//!
//!   mkdir -p target/powercut && sudo scripts/powercut.sh target/powercut
//!   just powercut target/powercut      # from another shell
//!
//! Consensus ports 29170-29173, client ports 7760-7763, metrics 29180-29183:
//! clear of every other engine harness.
#![cfg(feature = "malachite")]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod common;
use common::load::{every_pair, Load};
use common::{
    compare_stores, fail_stop_lines, heights, http_get, info_logs, node_log, read_status, run_cli_env, scratch_on_disk,
    spawn_env, votes_cast, votes_received, Budget, Cluster, Watch, XorShift,
};

const NODES: usize = 4;
/// The validator whose store and consensus WAL are on the helper's disk.
const VICTIM: usize = 3;
const CYCLES: usize = 40;
/// As `malachite_crash`'s: a snapshot every four blocks and the log kept to
/// twenty-four, so that a cut lands in a snapshot or a compaction often.
const SNAPSHOT_INTERVAL: u64 = 4;
const PRUNE_MARGIN: u64 = 24;
const CONSENSUS: u16 = 29170;
const CLIENT: u16 = 7760;
const METRICS: u16 = 29180;
/// How long a cut aimed at a snapshot waits for one to begin before it cuts
/// anyway.
const AIM_WITHIN: Duration = Duration::from_secs(10);

/// **The helper's directory** (`scripts/powercut.sh`): its disk mounted at
/// `disk`, the FIFOs it reads a cut from and answers on, and the digests it
/// writes at each cut.
struct Disk {
    dir: PathBuf,
}

impl Disk {
    /// The directory `EDET_POWERCUT_DIR` names, with the helper running over
    /// it. A run with no helper fails: a probe that skips passes nothing.
    fn from_env() -> Disk {
        let named = std::env::var_os("EDET_POWERCUT_DIR").unwrap_or_else(|| {
            panic!(
                "EDET_POWERCUT_DIR names no directory: start `sudo scripts/powercut.sh DIR` and run `just powercut \
                 DIR`"
            )
        });
        let dir = PathBuf::from(named)
            .canonicalize()
            .unwrap_or_else(|e| panic!("EDET_POWERCUT_DIR: {e}"));
        let disk = Disk { dir };
        let mounts = std::fs::read_to_string("/proc/self/mounts").expect("the mount table");
        let mounted = mounts
            .lines()
            .any(|l| l.split_whitespace().nth(1) == Some(disk.mount().to_str().expect("a UTF-8 path")));
        assert!(
            mounted && disk.dir.join("ask").exists(),
            "no helper runs over {}: start `sudo scripts/powercut.sh {}` first",
            disk.dir.display(),
            disk.dir.display()
        );
        disk
    }

    fn mount(&self) -> PathBuf {
        self.dir.join("disk")
    }

    /// Cut `pid`'s power, and say what the cut lost under `under` (a path
    /// relative to the disk): each file whose bytes at the stop are not the
    /// ones on the disk after it, or that is there on one side only.
    fn cut(&self, pid: u32, under: &str) -> Vec<String> {
        let (ask, answer) = (self.dir.join("ask"), self.dir.join("answer"));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let said = std::fs::write(&ask, format!("cut {pid}\n")).and_then(|()| std::fs::read_to_string(&answer));
            let _ = tx.send(said);
        });
        let said = rx
            .recv_timeout(Duration::from_secs(120))
            .unwrap_or_else(|_| panic!("the helper did not answer a cut within 120 s: is it running?"))
            .unwrap_or_else(|e| panic!("asking the helper for a cut: {e}"));
        assert_eq!(said.trim(), "ok", "the helper refused the cut of {pid}: {said}");
        let read = |name: &str| -> BTreeMap<String, String> {
            std::fs::read_to_string(self.dir.join(name))
                .unwrap_or_else(|e| panic!("the helper's {name}: {e}"))
                .lines()
                .filter_map(|l| {
                    let (digest, path) = l.split_once("  ")?;
                    let path = path.strip_prefix("./")?.strip_prefix(under)?.trim_start_matches('/');
                    Some((path.to_string(), digest.to_string()))
                })
                .collect()
        };
        let (before, after) = (read("before"), read("after"));
        let mut lost = Vec::new();
        for (path, digest) in &before {
            match after.get(path) {
                None => lost.push(format!("{path} gone")),
                Some(d) if d != digest => lost.push(format!("{path} changed")),
                Some(_) => {}
            }
        }
        for path in after.keys().filter(|p| !before.contains_key(*p)) {
            lost.push(format!("{path} back"));
        }
        lost
    }
}

fn testnet(name: &str) -> PathBuf {
    let home = scratch_on_disk(name);
    run_cli_env(
        &["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", &NODES.to_string()],
        &[("EDET_CONSENSUS_BASE_PORT", CONSENSUS.to_string()), ("EDET_METRICS_BASE_PORT", METRICS.to_string())],
    );
    home
}

fn client_ports() -> Vec<u16> {
    (0..NODES as u16).map(|i| CLIENT + i).collect()
}

/// Node `i`'s client port, the others' to gossip transactions to, and its
/// metrics page.
fn extra(ports: &[u16], i: usize) -> Vec<String> {
    let peers: Vec<String> = ports.iter().map(|p| format!("http://127.0.0.1:{p}")).collect();
    vec!["--client-port".into(), ports[i].to_string(), "--client-peers".into(), peers.join(","), "--metrics".into()]
}

fn env() -> Vec<(&'static str, String)> {
    vec![
        ("EDET_SNAPSHOT_INTERVAL", SNAPSHOT_INTERVAL.to_string()),
        ("EDET_PRUNE_MARGIN_BLOCKS", PRUNE_MARGIN.to_string()),
        info_logs(),
    ]
}

fn store_dir(home: &Path, i: usize) -> PathBuf {
    home.join(i.to_string()).join("edet-store")
}

fn height_of(home: &Path, i: usize) -> u64 {
    read_status(home, i).map(|s| s.height).unwrap_or(0)
}

/// As `malachite_crash`'s: node `port` serves and the chain's clock has
/// caught up with the wall.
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

/// Move the files under `from` (if any) to a new directory `to` on another
/// file system, each synced, and `to` and its parent too.
fn move_synced(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("a directory on the helper's disk");
    for entry in std::fs::read_dir(from).into_iter().flatten().flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type().expect("a file type").is_dir() {
            move_synced(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy onto the helper's disk");
            std::fs::File::open(&target).and_then(|f| f.sync_all()).expect("sync the copy");
        }
    }
    for dir in [to, to.parent().expect("a parent")] {
        std::fs::File::open(dir).and_then(|f| f.sync_all()).expect("sync the directory");
    }
    let _ = std::fs::remove_dir_all(from);
}

/// A counter on node `i`'s metrics page.
fn counter(i: usize, name: &str) -> Option<u64> {
    let (_, body) = http_get(METRICS + i as u16, "/metrics").ok()?;
    body.lines()
        .find(|l| l.starts_with(&format!("{name}{{")))
        .and_then(|l| l.rsplit(' ').next())
        .and_then(|v| v.parse().ok())
}

/// What one cut lost, read off the helper's digests, and the halts on its own
/// log the victim came back from only by `log-aside`.
#[derive(Debug)]
struct Landing {
    cycle: usize,
    /// Aimed at a snapshot being written, and whether one was.
    aimed: Option<bool>,
    after: Duration,
    lost: Vec<String>,
    asides: Vec<String>,
}

/// What a node prints when the engine refuses its own consensus log
/// (`doc/runbook.md` section 4).
const HALTED_ON_ITS_LOG: &str = "HALT: the consensus engine stopped on a safety failure of its own log";

/// What node `i` said since byte `from` of its log.
fn said_since(home: &Path, i: usize, from: usize) -> String {
    node_log(home, i).get(from..).unwrap_or_default().to_string()
}

/// `log-aside` on node home `dir`, asking `peers` at their client ports:
/// whether it moved the log, and what it printed.
fn log_aside(dir: &Path, peers: &[usize], ports: &[u16]) -> (bool, String) {
    let peers: Vec<String> = peers.iter().map(|&i| format!("http://127.0.0.1:{}", ports[i])).collect();
    let out = std::process::Command::new(common::bin())
        .args(["malachite", "log-aside", "--home", dir.to_str().unwrap(), "--peer", &peers.join(",")])
        .output()
        .expect("run log-aside");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// **Four validators, validator 3's power cut at a seeded moment or in the
/// middle of a snapshot, again and again, and they agree, and none of them
/// ever heard it vote twice.**
///
/// Forty cycles once the chain has grown past the log it keeps. An even cycle
/// cuts after a seeded 0 to 1,500 ms; an odd one waits for `snapshot.tmp` to
/// appear in the victim's store and cuts a seeded 0 to 20 ms after (or after
/// ten seconds, if no snapshot began). The victim is reaped, started again at
/// once and waited past the height the others stood at, under the stall rule
/// of `common::Budget`. A load of signed purchases runs throughout, and every
/// node logs at INFO, so the votes each one cast and heard are on record.
///
/// At the end, after a quiet stretch in which all four commit together:
///   - every height the polls caught on two nodes agrees, and so does every
///     height two stores hold, byte for byte; every store reopens;
///   - every node is at the tip and none exited or logged a halt;
///   - no node heard two different votes signed by the victim at one
///     (height, round, type), and every node's
///     `malachitebft_core_consensus_equivocation_{votes,proposals}_total`
///     reads 0;
///   - **a cut lost something**: some file's bytes at the stop are not the
///     disk's after the cut. Each cut's losses are printed, and so are the
///     votes the victim logged as cast and then cast differently after a
///     restart (a vote the cut took before it was signed and sent: not
///     asserted, since nobody heard it).
///
/// A start the engine refuses on its own log (`Corrupted WAL entry`) is met
/// as runbook section 4 says a person meets it: the node stopped, `log-aside`
/// asking the other three, a start. The run goes on, and fails at the end,
/// after everything above is read, if any cut needed it.
///
/// Mutation that bites: drop the sync of the staged snapshot
/// (`Store::stage_snapshot`). `malachite_crash`'s forty kills pass over it,
/// the page cache keeping the bytes; here, on the helper's disk mounted
/// `noatime,noauto_da_alloc` (ext4 then no longer writes a renamed file's data
/// for a program that did not sync it), the first cut leaves `snapshot.bin`
/// without what it held and the victim is refused at its start (`corrupt
/// store: snapshot header`, `did not come back`). The double-vote check is
/// `malachite_equivocation`'s, which a validator run twice proves bites.
#[test]
#[ignore = "needs `sudo scripts/powercut.sh DIR` running and EDET_POWERCUT_DIR=DIR: `just powercut DIR`"]
fn a_validator_cut_off_at_any_moment_restarts_and_agrees() {
    let disk = Disk::from_env();
    let home = testnet("malachite-powercut");
    let ports = client_ports();
    let live: Vec<usize> = (0..NODES).collect();

    // The victim's store and consensus WAL on the helper's disk, with what
    // `testnet` wrote in them (the protocol stamp), synced as a home made long
    // before the run is; its log and status stay beside the others', on the
    // disk the harness reads.
    let run = format!("run-{}", std::process::id());
    let on_disk = disk.mount().join(&run);
    for part in ["edet-store", "wal"] {
        let at = home.join(VICTIM.to_string()).join(part);
        move_synced(&at, &on_disk.join(part));
        std::os::unix::fs::symlink(on_disk.join(part), &at).expect("link the victim's files to the disk");
    }

    let mut cluster: Cluster = spawn_env(&home, &live, |i| extra(&ports, i), &env());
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

    let mut rng = XorShift::new(0x9C07_0001);
    let mut landings = Vec::new();
    for cycle in 0..CYCLES {
        let started = Instant::now();
        let aimed = if cycle % 2 == 0 {
            let delay = rng.between(Duration::ZERO, Duration::from_millis(1500));
            watch
                .run_for(delay)
                .unwrap_or_else(|why| panic!("cycle {cycle}: the cluster stopped before the cut: {why}"));
            None
        } else {
            let staged = store_dir(&home, VICTIM).join("snapshot.tmp");
            let until = Instant::now() + AIM_WITHIN;
            while !staged.exists() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(1));
            }
            let seen = staged.exists();
            if seen {
                std::thread::sleep(rng.between(Duration::ZERO, Duration::from_millis(20)));
            }
            Some(seen)
        };

        let lost = disk.cut(cluster.pid(VICTIM), &run);
        cluster.0[VICTIM].wait().expect("reap the victim");
        landings.push(Landing { cycle, aimed, after: started.elapsed(), lost, asides: Vec::new() });
        let mut from = node_log(&home, VICTIM).len();
        let mut fresh = spawn_env(&home, &[VICTIM], |i| extra(&ports, i), &env());
        cluster.0[VICTIM] = fresh.0.remove(0);

        // Back past the others' height. A start the engine refuses on its own
        // log is what runbook section 4 hands a person: the node stopped,
        // `log-aside` once the others attest a head past its height, and a
        // start. Done here as that person would, counted, and judged at the end.
        let others: Vec<usize> = live.iter().copied().filter(|&i| i != VICTIM).collect();
        let tip = heights(&home, &others).into_iter().max().unwrap_or(0);
        loop {
            watch
                .run_until(Duration::from_secs(300), |home, _| {
                    height_of(home, VICTIM) > tip || said_since(home, VICTIM, from).contains(HALTED_ON_ITS_LOG)
                })
                .unwrap_or_else(|why| {
                    panic!(
                        "cycle {cycle}: node {VICTIM}, cut with {:?}, did not come back to {tip}: {why}\n{}",
                        landings.last(),
                        node_log(&home, VICTIM).lines().rev().take(25).collect::<Vec<_>>().join("\n")
                    )
                });
            if height_of(&home, VICTIM) > tip {
                break;
            }
            let landing = landings.last_mut().expect("this cycle's landing");
            assert!(landing.asides.len() < 3, "cycle {cycle}: the victim halted on its log again: {landing:?}");
            let halt = said_since(&home, VICTIM, from)
                .lines()
                .find(|l| l.contains(HALTED_ON_ITS_LOG))
                .unwrap_or_default()
                .to_string();
            let _ = cluster.0[VICTIM].kill();
            cluster.0[VICTIM].wait().expect("reap the halted victim");
            let (moved, said) = log_aside(&home.join(VICTIM.to_string()), &others, &ports);
            assert!(moved, "cycle {cycle}: log-aside refused after {halt}:\n{said}");
            landing.asides.push(halt);
            from = node_log(&home, VICTIM).len();
            let mut fresh = spawn_env(&home, &[VICTIM], |i| extra(&ports, i), &env());
            cluster.0[VICTIM] = fresh.0.remove(0);
        }
    }

    let tip = heights(&home, &live).into_iter().max().unwrap_or(0);
    watch
        .run_until(Duration::from_secs(300), reach(tip + 5))
        .unwrap_or_else(|why| panic!("the four did not all go on past {tip} after the last restart: {why}"));
    let (submitted, queued, ok, rejected, lost) = load.stats.counts();
    let codes = load.stats.codes_line();
    drop(load);

    // What the peers heard the victim sign, and what the victim logged as cast.
    let heard_twice: Vec<String> = live
        .iter()
        .filter(|&&i| i != VICTIM)
        .flat_map(|&i| {
            let mut by_key: BTreeMap<(u64, i64, String), BTreeSet<String>> = BTreeMap::new();
            for (c, from) in votes_received(&node_log(&home, i)) {
                if from == VICTIM as u64 {
                    by_key.entry((c.height, c.round, c.kind)).or_default().insert(c.value);
                }
            }
            by_key
                .into_iter()
                .filter(|(_, values)| values.len() > 1)
                .map(move |(key, values)| format!("node {i} heard {key:?}: {values:?}"))
        })
        .collect();
    let mut cast: BTreeMap<(u64, i64, String), BTreeSet<String>> = BTreeMap::new();
    for c in votes_cast(&node_log(&home, VICTIM)) {
        cast.entry((c.height, c.round, c.kind)).or_default().insert(c.value);
    }
    let recast = cast.values().filter(|values| values.len() > 1).count();
    let evidence: Vec<(usize, Option<u64>, Option<u64>)> = live
        .iter()
        .map(|&i| {
            (
                i,
                counter(i, "malachitebft_core_consensus_equivocation_votes_total"),
                counter(i, "malachitebft_core_consensus_equivocation_proposals_total"),
            )
        })
        .collect();

    let losing: Vec<&Landing> = landings.iter().filter(|l| !l.lost.is_empty()).collect();
    let aimed_seen = landings.iter().filter(|l| l.aimed == Some(true)).count();
    eprintln!(
        "powercut: {CYCLES} cuts, {} lost something; {aimed_seen} of {} aimed cuts landed in a snapshot",
        losing.len(),
        CYCLES / 2
    );
    for l in &losing {
        eprintln!("powercut:   cycle {} ({:?}, {:?}): {}", l.cycle, l.aimed, l.after, l.lost.join(", "));
    }
    let set_aside: Vec<&Landing> = landings.iter().filter(|l| !l.asides.is_empty()).collect();
    eprintln!("powercut: {} cuts left a consensus log the engine refused, each moved aside:", set_aside.len());
    for l in &set_aside {
        eprintln!("powercut:   cycle {} lost {}: {}", l.cycle, l.lost.join(", "), l.asides.join(" | "));
    }
    eprintln!(
        "powercut: load {submitted} submitted, {queued} queued, {ok} committed, {rejected} rejected, {lost} lost; \
         codes: {codes}"
    );
    eprintln!(
        "powercut: votes the victim logged as cast and cast differently after a restart: {recast}; evidence \
         counters (node, votes, proposals) {evidence:?}"
    );

    assert!(watch.seen.disagreement().is_none(), "{:?}", watch.seen.disagreement());
    assert!(
        watch.seen.common_heights().len() >= 30,
        "only {} heights were caught on all four",
        watch.seen.common_heights().len()
    );
    assert!(cluster.exited().is_empty(), "a node exited: {:?}", cluster.exited());
    // The victim's halts on its own log are judged last, by their count; any
    // other stop of any node fails here.
    for &i in &live {
        let stops: Vec<String> = fail_stop_lines(&home, i)
            .into_iter()
            .filter(|l| !l.contains("Corrupted WAL entry"))
            .collect();
        assert!(stops.is_empty(), "node {i} stopped: {stops:?}");
    }
    assert!(ok > 0, "the load never committed a transaction: {submitted} submitted, {queued} queued; codes: {codes}");
    assert!(heard_twice.is_empty(), "the victim's peers heard it vote twice: {heard_twice:?}");
    for (i, votes, proposals) in &evidence {
        assert_eq!((*votes, *proposals), (Some(0), Some(0)), "node {i}'s equivocation counters (votes, proposals)");
    }
    assert!(
        !losing.is_empty(),
        "none of {CYCLES} cuts lost a byte (every file at the stop was on the disk after it): nothing here was \
         shown about a write the page cache held: raise CYCLES"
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
    eprintln!("powercut: {compared} heights held by two or more stores, all byte for byte equal; every store reopens");
    assert!(
        set_aside.is_empty(),
        "{} of {CYCLES} cuts left a consensus log the engine refused at the next start (`Corrupted WAL entry`): the \
         victim came back only by `log-aside`, a person's step (doc/runbook.md section 4): {:?}",
        set_aside.len(),
        set_aside.iter().map(|l| (l.cycle, &l.lost)).collect::<Vec<_>>()
    );
    let _ = std::fs::remove_dir_all(&on_disk);
    let _ = std::fs::remove_dir_all(&home);
}
