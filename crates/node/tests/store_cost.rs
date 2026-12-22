//! **What a full log costs a validator at open and at a snapshot.** By hand,
//! never in a gate:
//!
//!   cargo nextest run --release -p edet-node --test store_cost \
//!     --run-ignored=only --no-capture
//!
//! A home whose log holds `BLOCKS` blocks at the batch ceiling (512
//! transactions, about 150 KB each) below a snapshot at the top, a
//! certificate per height, and the margin at all but one interval of it: the
//! shape every validator of a busy chain holds a day in. Printed: the store's
//! size, `Replica::open` over it (the best of three), the peak memory that
//! open added, one `snapshot_now` in the steady state (a fresh copy each
//! time, best of three), and twenty intervals appended with a snapshot after
//! each. Only the store API both sides of a change expose is used, so the
//! same file measures a tree before a change and after it in one sitting.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use edet_node::block::{Block, SignedTx};
use edet_node::replica::Replica;
use edet_node::store::Store;
use edet_state::tx::Tx;
use edet_state::types::Party;
use edet_state::State;

const BLOCKS: u64 = 2_048;
const INTERVAL: u64 = 128;

fn full_block(height: u64) -> Block {
    let tx = |i: u64| SignedTx {
        tx: Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 10.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        nonce: edet_node::block::counter_nonce(height * 1_000 + i),
        not_after_epoch: 30,
        signers: vec![[1u8; 32], [2u8; 32]],
        signatures: vec![[7u8; 64].to_vec(), [8u8; 64].to_vec()],
    };
    Block { height, time_secs: height, app_hash: [0x11; 32], txs: (0..512).map(tx).collect() }
}

fn copy_dir(from: &Path, to: &Path) {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
}

fn dir_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len())
        .sum()
}

/// The process's peak resident set so far, in KiB (`VmHWM`).
fn peak_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        })
        .unwrap_or(0)
}

fn best_of(n: usize, mut f: impl FnMut() -> Duration) -> Duration {
    (0..n).map(|_| f()).min().unwrap()
}

#[test]
#[ignore]
fn a_full_log_at_open_and_at_a_snapshot() {
    let root = std::env::temp_dir().join(format!("edet-store-cost-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let home: PathBuf = root.join("home");
    {
        let mut store = Store::open(&home).unwrap();
        let certificate = vec![0xCEu8; 400];
        for h in 1..=BLOCKS {
            store.append_certificate(h, &certificate).unwrap();
            store.append_block(&full_block(h)).unwrap();
        }
        store.write_snapshot(BLOCKS, &State::default()).unwrap();
    }
    let size = dir_bytes(&home);
    println!("store: {BLOCKS} blocks of {} bytes, {} MiB on disk", full_block(1).encode().unwrap().len(), size >> 20);

    let before = peak_kib();
    let mut opened = None;
    let open = best_of(3, || {
        let t = Instant::now();
        let replica = Replica::open(&home, State::default(), INTERVAL).unwrap();
        let took = t.elapsed();
        assert_eq!(replica.height, BLOCKS);
        opened.get_or_insert(peak_kib());
        took
    });
    let open_peak = opened.unwrap().saturating_sub(before);
    println!("Replica::open: {:.1} ms, peak memory added {} MiB", open.as_secs_f64() * 1e3, open_peak >> 10);

    // One snapshot in the steady state: the margin is every block but the
    // last interval's worth, so one interval is prunable.
    let snapshot = best_of(3, || {
        let copy = root.join("copy");
        copy_dir(&home, &copy);
        let mut replica = Replica::open(&copy, State::default(), INTERVAL).unwrap();
        replica.prune_margin_blocks = BLOCKS - INTERVAL;
        let t = Instant::now();
        replica.snapshot_now().unwrap();
        t.elapsed()
    });
    println!("snapshot_now, one interval prunable: {:.1} ms", snapshot.as_secs_f64() * 1e3);

    // Twenty intervals appended, each followed by what `snapshot_now` does to
    // the store: the snapshot, then the prune. Only the snapshot-and-prune
    // half is timed; the appends cost both sides the same.
    let copy = root.join("rounds");
    copy_dir(&home, &copy);
    let mut store = Store::open(&copy).unwrap();
    let certificate = vec![0xCEu8; 400];
    let mut spent = Duration::ZERO;
    let mut top = BLOCKS;
    for _ in 0..20 {
        for h in top + 1..=top + INTERVAL {
            store.append_certificate(h, &certificate).unwrap();
            store.append_block(&full_block(h)).unwrap();
        }
        top += INTERVAL;
        let t = Instant::now();
        store.write_snapshot(top, &State::default()).unwrap();
        store.prune_below(top - (BLOCKS - INTERVAL)).unwrap();
        spent += t.elapsed();
    }
    println!(
        "twenty intervals, snapshot and prune after each: {:.1} ms in all, log {} MiB at the end",
        spent.as_secs_f64() * 1e3,
        dir_bytes(&copy) >> 20
    );
    let _ = std::fs::remove_dir_all(&root);
}
