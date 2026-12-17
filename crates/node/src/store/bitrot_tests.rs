//! Tests of bit rot in a log frame: a flipped byte is repaired or named, never a permanent
//! refusal.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::block::Block;

use super::Store;

fn block_at(height: u64) -> Block {
    Block { height, time_secs: height * 60, app_hash: [0u8; 32], txs: vec![] }
}

fn dir_for(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("edet-bitrot-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

/// Flip one byte inside the payload of the frame holding `height`.
fn rot(dir: &Path, offsets: &BTreeMap<u64, u64>, height: u64) {
    let at = offsets[&height] as usize;
    let path = dir.join("wal.bin");
    let mut bytes = fs::read(&path).expect("read wal");
    // Frame layout is `[len:u32][sha256:32][payload]`, so the first
    // payload byte sits 36 in. Corrupting the PAYLOAD (not the header)
    // is what bit rot looks like: the walk still finds the next frame,
    // and only the digest catches it.
    bytes[at + 36] ^= 0xff;
    fs::write(&path, bytes).expect("write wal");
}

/// The defect this closes: one flipped bit in a WAL frame that replay
/// still needs must not refuse the store PERMANENTLY, with no repair path.
/// Detection without recovery turns a recoverable fault into a terminal
/// one — and the WAL is a replayable log, not the authority, so the cure
/// is to roll back to the last good frame and re-sync the rest.
#[test]
fn a_rotted_frame_rolls_the_wal_back_instead_of_bricking_the_node() {
    let dir = dir_for("needed");
    let offsets = {
        let mut w = Store::open(&dir).expect("open");
        for h in 1..=5 {
            w.append_block(&block_at(h)).expect("append");
        }
        w.block_index.clone()
    };
    rot(&dir, &offsets, 3);

    let mut reopened = Store::open(&dir).expect("PROVEN: bit rot must not brick the node");
    // Heights before the damage survive; the damaged one and everything
    // after it are gone, to be re-fetched from peers.
    assert!(reopened.find_block(1).expect("read").is_some());
    assert!(reopened.find_block(2).expect("read").is_some());
    for h in 3..=5 {
        assert!(reopened.find_block(h).expect("read").is_none(), "height {h} must be rolled back");
    }
    // And nothing was destroyed: the original is kept for an operator who
    // has no peer to re-fetch from.
    let kept: Vec<_> = fs::read_dir(&dir)
        .expect("list")
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("wal.corrupt-at-"))
        .collect();
    assert_eq!(kept.len(), 1, "the damaged WAL must be quarantined, not deleted");
    assert!(fs::metadata(kept[0].path()).expect("stat").len() > 0);
    drop(reopened);

    // Idempotent: a second open of the now-consistent store is quiet.
    let again = Store::open(&dir).expect("reopen");
    assert_eq!(again.block_index.len(), 2);
    let _ = fs::remove_dir_all(&dir);
}

/// The other half, unchanged: a frame the replay would SKIP anyway,
/// because a snapshot already covers its height, is dropped from the
/// index rather than rolled back to. Rolling back there would throw away
/// good heights above it to no purpose.
#[test]
fn a_rotted_frame_below_the_snapshot_is_merely_degraded() {
    let dir = dir_for("superseded");
    let offsets = {
        let mut w = Store::open(&dir).expect("open");
        for h in 1..=5 {
            w.append_block(&block_at(h)).expect("append");
        }
        w.write_snapshot(4, &edet_state::State::default()).expect("snapshot at 4");
        w.block_index.clone()
    };
    rot(&dir, &offsets, 2);

    let mut reopened = Store::open(&dir).expect("a superseded frame must not refuse the store");
    assert!(reopened.find_block(2).expect("read").is_none(), "the rotted frame is dropped");
    assert!(reopened.find_block(5).expect("read").is_some(), "but the heights above it survive");
    assert!(
        !dir.join("wal.corrupt-at-0.bin").exists(),
        "nothing was rolled back, so nothing should have been quarantined"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A torn tail — a partial final frame from a crash mid-append — is still
/// tolerated silently and must NOT trigger a rollback: there is no damage,
/// only an incomplete write that was never acknowledged.
#[test]
fn a_torn_tail_is_not_treated_as_damage() {
    let dir = dir_for("torn");
    {
        let mut w = Store::open(&dir).expect("open");
        for h in 1..=3 {
            w.append_block(&block_at(h)).expect("append");
        }
    }
    let path = dir.join("wal.bin");
    let mut bytes = fs::read(&path).expect("read");
    bytes.truncate(bytes.len() - 4); // a half-written final frame
    fs::write(&path, bytes).expect("write");

    let mut reopened = Store::open(&dir).expect("a torn tail is not corruption");
    assert!(reopened.find_block(2).expect("read").is_some());
    assert!(reopened.find_block(3).expect("read").is_none(), "the incomplete frame is simply absent");
    assert!(!dir.join("wal.corrupt-at-0.bin").exists());
    let _ = fs::remove_dir_all(&dir);
}
