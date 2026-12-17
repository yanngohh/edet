//! **A validator's consensus log is moved aside only once validators holding
//! more than a third of the power attest a head past the height it was
//! deciding, and the validator then takes that height by sync**
//! (`log-aside`, doc/runbook.md section 4).
//!
//! A log that may lack a vote already sent cannot be replayed, and a fresh one
//! could sign that step again: safe only where the vote reaches peers that have
//! moved on, which is where an honest validator has committed the height, and
//! that is what more than a third of the power attesting a head past it says.
//!
//! Four validators of equal power serve their client API. B and C stop, so A
//! and D hold half the power and decide nothing more; D stops at height T, and
//! the last entry of its log for height H = T + 1 is corrupted while it is down
//! (a restart on it hangs on `Corrupted WAL entry`). With B back, A and B are at
//! T, and `log-aside` asking A, B and C counts nobody: refused, the log left in
//! place. With C back the three decide H and on; asked again, they carry three
//! quarters of the power past H, the log is moved to `wal/consensus.wal.at-H`,
//! and D, started, syncs and agrees.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_log_aside
//!
//! Consensus ports 28620-28623 (the metrics ports 29924-29927 are configured
//! and never bound), client ports 7750-7753.
#![cfg(feature = "malachite")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

mod common;
use common::{
    await_height, bin, heights, node_log, observe, read_status, run_cli_env, scratch, spawn_env, Budget, Cluster,
};

const CONSENSUS: u16 = 28620;
const METRICS: u16 = 29924;
const CLIENT: u16 = 7750;
const NODES: usize = 4;
const A: usize = 0;
const B: usize = 1;
const C: usize = 2;
const D: usize = 3;

fn url(i: usize) -> String {
    format!("http://127.0.0.1:{}", CLIENT + i as u16)
}

/// Node `i`'s client port and the others' to gossip transactions to.
fn extra(i: usize) -> Vec<String> {
    let peers: Vec<String> = (0..NODES).map(url).collect();
    vec!["--client-port".into(), (CLIENT + i as u16).to_string(), "--client-peers".into(), peers.join(",")]
}

fn start(home: &Path, cluster: &mut Cluster, i: usize) {
    let mut fresh = spawn_env(home, &[i], extra, &[]);
    cluster.0[i] = fresh.0.remove(0);
}

/// `SIGKILL` node `i` and reap it.
fn kill(cluster: &mut Cluster, i: usize) {
    let child = &mut cluster.0[i];
    child.kill().expect("SIGKILL the validator");
    child.wait().expect("reap the validator");
}

/// Wait until node `i` answers `GET /head` with a 200: its ledger is open and
/// its client API serves. `status.json` keeps its last height across a
/// restart, so a height read there says nothing of a node just started.
fn await_serving(i: usize) {
    let start = Instant::now();
    while !matches!(common::http_get(CLIENT + i as u16, "/head"), Ok((status, _)) if status.contains(" 200 ")) {
        assert!(start.elapsed() < Duration::from_secs(120), "node {i} never served /head");
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn height(home: &Path, i: usize) -> u64 {
    read_status(home, i).map_or(0, |s| s.height)
}

/// Wait for `cond` over the cluster's heights, failing with `what` at the
/// ceiling.
fn await_heights(home: &Path, what: &str, ceiling: Duration, cond: impl Fn(&[u64]) -> bool) {
    let start = Instant::now();
    loop {
        let now = heights(home, &[A, B, C, D]);
        if cond(&now) {
            return;
        }
        assert!(start.elapsed() < ceiling, "{what}: heights {now:?} after {ceiling:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// An upstream consensus log's height (the sequence in its header: a `u32`
/// version, then the `u64` big-endian) and where each whole entry's data ends.
/// An entry is `[flag: u8][len: u64 BE][crc: u32 BE][data]`.
fn log_entries(path: &Path) -> (u64, Vec<usize>) {
    let bytes = std::fs::read(path).unwrap_or_default();
    if bytes.len() < 12 {
        return (0, Vec::new());
    }
    let sequence = u64::from_be_bytes(bytes[4..12].try_into().unwrap());
    let (mut at, mut ends) = (12usize, Vec::new());
    while at + 13 <= bytes.len() {
        let len = u64::from_be_bytes(bytes[at + 1..at + 9].try_into().unwrap()) as usize;
        let end = at + 13 + len;
        if end > bytes.len() {
            break;
        }
        ends.push(end);
        at = end;
    }
    (sequence, ends)
}

/// The last whole entry of a consensus log corrupted by one bit of its data,
/// so its checksum no longer holds.
fn corrupt_last_entry(path: &Path) {
    let (_, ends) = log_entries(path);
    let last = *ends.last().expect("D's log holds an entry for the height it was deciding") - 1;
    let mut bytes = std::fs::read(path).expect("D's consensus log");
    bytes[last] ^= 0x01;
    std::fs::write(path, bytes).expect("write the log back");
}

/// Run `log-aside` on `dir` asking `peers`: whether it succeeded, and what it
/// printed on stdout and stderr.
fn log_aside(dir: &Path, peers: &[usize]) -> (bool, String) {
    let peers: Vec<String> = peers.iter().copied().map(url).collect();
    let out = Command::new(bin())
        .args(["malachite", "log-aside", "--home", dir.to_str().unwrap(), "--peer", &peers.join(",")])
        .output()
        .expect("run log-aside");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// **A consensus log is moved aside only once more than a third of the power
/// attests a head past its height, and the validator then syncs.**
///
/// Mutation that bites: count every answer that verifies, whatever height it
/// attests (`tally_heads`): the log is moved aside while A and B are at T.
#[test]
fn a_consensus_log_is_moved_aside_only_once_more_than_a_third_of_the_power_is_past_its_height() {
    let home = scratch("malachite-log-aside");
    run_cli_env(
        &["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", &NODES.to_string()],
        &[("EDET_CONSENSUS_BASE_PORT", CONSENSUS.to_string()), ("EDET_METRICS_BASE_PORT", METRICS.to_string())],
    );
    let mut cluster = spawn_env(&home, &[A, B, C, D], extra, &[]);
    await_height(&home, &[A, B, C, D], 2, Budget::within(180)).unwrap_or_else(|why| panic!("the four start: {why}"));

    // B and C stop: A and D hold half the power, and decide nothing more.
    kill(&mut cluster, B);
    kill(&mut cluster, C);
    await_heights(&home, "A and D come to rest at one height", Duration::from_secs(90), |h| h[A] == h[D]);
    // D's log holds entries for the height it cannot decide: its own votes and
    // timeouts, round after round.
    let dir: PathBuf = home.join(D.to_string());
    let live = dir.join("wal").join("consensus.wal");
    let started = Instant::now();
    while !matches!(log_entries(&live), (s, ends) if s == height(&home, D) + 1 && ends.len() >= 2) {
        assert!(started.elapsed() < Duration::from_secs(90), "D's log never held the height after its tip");
        std::thread::sleep(Duration::from_millis(200));
    }
    kill(&mut cluster, D);
    let t = height(&home, D);
    let h = t + 1;
    assert_eq!(log_entries(&live).0, h, "D's log is at the height after its tip");
    let aside = dir.join("wal").join(format!("consensus.wal.at-{h}"));
    corrupt_last_entry(&live);

    // The corruption is the failure the runbook names: a restart on it hangs.
    let said = node_log(&home, D).len();
    start(&home, &mut cluster, D);
    let started = Instant::now();
    while !node_log(&home, D)[said..].contains("Corrupted WAL entry") {
        assert!(
            started.elapsed() < Duration::from_secs(90),
            "D restarted on a corrupted log without saying so:\n{}",
            &node_log(&home, D)[said..]
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    kill(&mut cluster, D);

    // B back: A and B are at T, half the power, nobody past H.
    start(&home, &mut cluster, B);
    await_serving(B);
    await_heights(&home, "B catches up with A", Duration::from_secs(120), |now| now[B] == now[A]);
    let (moved, said) = log_aside(&dir, &[A, B, C]);
    assert!(!moved, "the log was moved aside with the set at {h}:\n{said}");
    assert!(
        said.contains(&format!("validators holding 0 of 4 power attest a head at or past height {h}")),
        "nobody is counted:\n{said}"
    );
    assert!(said.contains(&format!("attests height {t}, below {h}: not counted")), "A and B are at T:\n{said}");
    assert!(live.is_file() && !aside.exists(), "the log stays in place");

    // C back: the three decide H and on.
    start(&home, &mut cluster, C);
    await_heights(&home, "A, B and C pass H", Duration::from_secs(180), |now| now[A] > h && now[B] > h && now[C] > h);
    let (moved, said) = log_aside(&dir, &[A, B, C]);
    assert!(moved, "the log is moved aside once the set is past {h}:\n{said}");
    assert!(said.contains(&format!("validators holding 3 of 4 power attest a head at or past height {h}")), "{said}");
    assert!(!live.exists() && aside.is_file(), "moved to {}, deleted nowhere", aside.display());
    let (again, said) = log_aside(&dir, &[A, B, C]);
    assert!(!again && said.contains("holds no consensus log"), "nothing to move twice:\n{said}");

    // D starts on a fresh log and takes H by sync.
    start(&home, &mut cluster, D);
    let top = heights(&home, &[A, B, C]).into_iter().max().unwrap_or(0);
    await_height(&home, &[A, B, C, D], top + 1, Budget::within(180))
        .unwrap_or_else(|why| panic!("D syncs past H: {why}\nD's log:\n{}", node_log(&home, D)));
    let seen = observe(&home, &[A, B, C, D], 1, Budget::within(60))
        .unwrap_or_else(|why| panic!("a height all reported: {why}"));
    if let Some(split) = seen.disagreement() {
        panic!("the validators disagree: {split}");
    }
    drop(cluster);
    let _ = std::fs::remove_dir_all(&home);
}
