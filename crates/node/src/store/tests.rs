//! Tests of the store: the log, the snapshots, compaction, the lock and the repairs.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use edet_state::tx::Tx;

use crate::block::{sha256, Block};

use super::snapshot::{shaped_snapshot_digest, snapshot_height, write_unshaped_snapshot, SNAPSHOT, SNAPSHOT_MAGIC};
use super::undecided::{read_undecided, write_undecided};
use super::wal::{height_prefix, kept_tails_line};
use super::{written, Store, StoreError};

/// A unique-per-test scratch directory under the OS temp dir — no
/// `tempfile` dependency in this crate, so this mirrors what that crate
/// would do: a name unique enough that parallel test runs never collide.
fn scratch_dir(tag: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    std::env::temp_dir().join(format!("edet-store-test-{tag}-{unique}-{:?}", std::thread::current().id()))
}

fn sample_block(height: u64) -> Block {
    Block {
        height,
        time_secs: height * 30,
        app_hash: [0x11; 32],
        txs: vec![crate::block::SignedTx {
            tx: Tx::MarkExpired { contract: height },
            nonce: crate::block::counter_nonce(height),
            not_after_epoch: 30,
            signers: vec![],
            signatures: vec![],
        }],
    }
}

#[test]
fn wal_round_trips_and_find_block_locates_by_height() {
    let dir = scratch_dir("wal");
    let mut store = Store::open(&dir).expect("open");
    for h in 1..=3u64 {
        store.append_block(&sample_block(h)).expect("append");
    }
    assert_eq!(store.read_wal().expect("read").len(), 3);
    assert_eq!(store.find_block(2).expect("find").map(|b| b.height), Some(2));
    assert!(store.find_block(99).expect("find").is_none(), "an unwritten height must not be found");
    fs::remove_dir_all(&dir).ok();
}

/// **The counters read what a store writes**: a block's frame and its
/// payload, a certificate's frame, a snapshot as its file is long, the undecided
/// cache as its file is long. Read as a difference and at least, since
/// other tests of this process write too (the counters are the process's).
#[test]
fn the_counters_read_what_a_store_writes() {
    let dir = scratch_dir("written");
    let mut store = Store::open(&dir).expect("open");
    let before = written();
    let block = sample_block(1);
    let payload = block.encode().expect("encode").len() as u64;
    store.append_block(&block).expect("append");
    store.append_certificate(1, b"a certificate").expect("certificate");
    let after = written();
    assert!(after.wal - before.wal >= 36 + payload, "the frame: header and payload");
    assert!(after.block_payload - before.block_payload >= payload, "and the payload alone");
    assert!(after.certificates - before.certificates >= 36 + 13, "the certificate's frame");

    let mid = written();
    store.write_snapshot(1, &edet_state::State::default()).expect("snapshot");
    let snapshot_len = fs::metadata(dir.join(SNAPSHOT)).expect("the snapshot").len();
    assert!(written().snapshot - mid.snapshot >= snapshot_len, "a snapshot as its file is long");
    let mid = written();
    write_undecided(&dir, 2, &[sample_block(2)]).expect("undecided");
    let undecided_len = fs::metadata(dir.join("undecided.bin")).expect("the cache").len();
    assert!(written().undecided - mid.undecided >= undecided_len, "the undecided cache as its file is long");
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn certificate_journal_round_trips_and_a_missing_dir_reads_as_empty() {
    let dir = scratch_dir("certs");
    let mut store = Store::open(&dir).expect("open");

    // A fresh dir (no certificates ever appended) reads as empty, not an error.
    assert_eq!(store.read_certificates().expect("read empty"), Vec::new());
    assert_eq!(store.find_certificate(1).expect("find on empty"), None);

    store.append_certificate(1, b"cert-for-height-1").expect("append 1");
    store.append_certificate(2, b"cert-for-height-2").expect("append 2");

    let all = store.read_certificates().expect("read");
    assert_eq!(all, vec![(1, b"cert-for-height-1".to_vec()), (2, b"cert-for-height-2".to_vec())]);
    assert_eq!(store.find_certificate(2).expect("find"), Some(b"cert-for-height-2".to_vec()));
    assert_eq!(store.find_certificate(3).expect("find missing"), None);
    fs::remove_dir_all(&dir).ok();
}

/// The core claim: `find_block` must locate the right block for every
/// height across a long chain, and `None` for a height never written —
/// via the index, not a fall-back full scan. 200 is arbitrary but large
/// enough that an accidental O(n) full re-parse per lookup (the bug this
/// is guarding against) would still "work", just slowly — this test only
/// checks correctness; the point of the fix is the complexity, which
/// `open_builds_the_index_by_scanning_a_preexisting_data_dir` below
/// exercises the mechanism of (index built at `open`, not just appended
/// to incrementally).
#[test]
fn find_block_locates_every_height_across_two_hundred_blocks_after_reopen() {
    let dir = scratch_dir("index-200");
    {
        let mut store = Store::open(&dir).expect("open");
        for h in 1..=200u64 {
            store.append_block(&sample_block(h)).expect("append");
        }
    }
    let mut store = Store::open(&dir).expect("reopen");
    for h in 1..=200u64 {
        let found = store
            .find_block(h)
            .expect("find")
            .unwrap_or_else(|| panic!("height {h} must be present"));
        assert_eq!(found.height, h);
    }
    assert!(store.find_block(0).expect("find").is_none(), "height 0 was never written");
    assert!(store.find_block(201).expect("find").is_none(), "an unwritten height must not be found");
    fs::remove_dir_all(&dir).ok();
}

/// Proves the `open()`-time scan builds the index, not merely the
/// incremental `append_block` path — by writing with one `Store` handle,
/// dropping it (so nothing incremental carries over), then opening a
/// FRESH `Store` over the same directory and querying immediately with
/// no further appends.
#[test]
fn open_builds_the_index_by_scanning_a_preexisting_data_dir() {
    let dir = scratch_dir("preexisting");
    {
        let mut writer = Store::open(&dir).expect("open to write");
        for h in 1..=5u64 {
            writer.append_block(&sample_block(h)).expect("append");
        }
        writer.append_certificate(3, b"cert-for-3").expect("append certificate");
    } // dropped — a fresh open() must rebuild both indices from disk alone

    let mut reader = Store::open(&dir).expect("reopen a preexisting data dir");
    for h in 1..=5u64 {
        assert_eq!(
            reader.find_block(h).expect("find").map(|b| b.height),
            Some(h),
            "height {h} must be indexed by the open()-time scan alone"
        );
    }
    assert_eq!(reader.find_certificate(3).expect("find cert"), Some(b"cert-for-3".to_vec()));
    fs::remove_dir_all(&dir).ok();
}

/// A torn tail (a crash mid-append, leaving a partial final frame)
/// must not prevent `open()` from succeeding or from indexing every
/// frame that DID complete — matching `read_wal`'s existing tolerance,
/// now extended to the index-building scan.
#[test]
fn torn_tail_is_tolerated_and_intact_frames_before_it_are_still_indexed() {
    let dir = scratch_dir("torn-tail");
    {
        let mut store = Store::open(&dir).expect("open");
        for h in 1..=5u64 {
            store.append_block(&sample_block(h)).expect("append");
        }
    }
    // Chop bytes off the end of the WAL so the last frame is torn.
    let wal_path = dir.join("wal.bin");
    let full_len = fs::metadata(&wal_path).expect("stat").len();
    let f = OpenOptions::new().write(true).open(&wal_path).expect("open for truncate");
    f.set_len(full_len - 5).expect("truncate mid-frame");
    drop(f);

    let mut store = Store::open(&dir).expect("open must tolerate a torn tail, not error");
    for h in 1..=4u64 {
        assert_eq!(
            store.find_block(h).expect("find").map(|b| b.height),
            Some(h),
            "intact frame at height {h} must still be indexed"
        );
    }
    assert!(store.find_block(5).expect("find torn").is_none(), "the torn final frame must not be indexed");
    fs::remove_dir_all(&dir).ok();
}

// --- one rotted archived frame must not refuse the whole store ------

/// A WAL of `heights`, plus a snapshot at `snapshot_at` if given.
fn store_with(dir: &Path, heights: std::ops::RangeInclusive<u64>, snapshot_at: Option<u64>) {
    let mut store = Store::open(dir).expect("open");
    for h in heights {
        store.append_block(&sample_block(h)).expect("append");
    }
    if let Some(h) = snapshot_at {
        store.write_snapshot(h, &edet_state::State::default()).expect("write snapshot");
    }
}

/// Flip one bit INSIDE the payload of the frame indexed for `height` —
/// silent bit rot exactly as a failing disk produces it. The frame header
/// is untouched, so the walk still finds every later frame and only the
/// digest reveals the damage.
fn rot_block(dir: &Path, height: u64) {
    let offset = {
        let store = Store::open(dir).expect("open to locate the frame");
        *store
            .block_index
            .get(&height)
            .expect("height must be indexed before it can be rotted")
    };
    let path = dir.join("wal.bin");
    let mut bytes = fs::read(&path).expect("read wal");
    bytes[offset as usize + 36 + 1] ^= 0x01;
    fs::write(&path, bytes).expect("write wal");
}

/// The proven defect: one bit flipped in an archived block permanently
/// refused the store — `Store::open` walked and digest-checked EVERY
/// frame before anything decided which heights were still needed, so a
/// `Corrupt` propagated through `Replica::open` → `serve::build` →
/// `EdetApp::start` and the node never came up again. Replay would have
/// skipped that block outright: the snapshot already covers its height.
#[test]
fn a_rotted_frame_below_the_snapshot_height_degrades_instead_of_refusing_the_store() {
    let dir = scratch_dir("rot-archived");
    store_with(&dir, 1..=6, Some(6));
    rot_block(&dir, 1);

    let mut store = Store::open(&dir).expect("a rotted ARCHIVED frame must not refuse the store");
    assert!(
        store.find_block(1).expect("find").is_none(),
        "a corrupt frame must never be served to a peer — degraded means absent, not readable"
    );
    for h in 2..=6u64 {
        assert_eq!(store.find_block(h).expect("find").map(|b| b.height), Some(h), "height {h} is still intact");
    }
    let replayed: Vec<u64> = store
        .read_wal()
        .expect("replay must not error either")
        .iter()
        .map(|b| b.height)
        .collect();
    assert_eq!(replayed, vec![2, 3, 4, 5, 6], "replay skips exactly the degraded frame, and nothing else");
    fs::remove_dir_all(&dir).ok();
}

/// The other half, and the rule that must not regress: a rotted frame the
/// node still NEEDS ends the usable WAL there. Everything from it onward
/// is rolled back, whether or not those later frames are themselves
/// intact — a WAL that quietly kept the heights ABOVE a lost one would
/// resume the ledger from a state no other node holds, which is a safety
/// fault where this is only an availability one.
///
/// What changed is what happens next. Refusing to SERVE a corrupt frame
/// is right and stays; refusing to START was the wrong half of the same
/// instinct, and it made one flipped bit permanent.
#[test]
fn a_rotted_frame_that_is_still_needed_ends_the_wal_there() {
    for (rot_at, snapshot_at) in [(5u64, Some(3u64)), (4, Some(3)), (2, None)] {
        let dir = scratch_dir(&format!("rot-needed-{rot_at}-{}", snapshot_at.unwrap_or(0)));
        store_with(&dir, 1..=6, snapshot_at);
        rot_block(&dir, rot_at);
        let mut store = Store::open(&dir).expect("bit rot must not brick the node");
        for h in 1..rot_at {
            assert!(store.find_block(h).expect("find").is_some(), "height {h} is below the damage and survives");
        }
        for h in rot_at..=6 {
            assert!(
                store.find_block(h).expect("find").is_none(),
                "height {h} is at or above the damage and must be rolled back, not kept"
            );
        }
        assert!(
            fs::read_dir(&dir)
                .expect("list")
                .filter_map(|e| e.ok())
                .any(|e| e.file_name().to_string_lossy().starts_with("wal.corrupt-at-")),
            "and the damaged WAL is quarantined rather than deleted"
        );
        fs::remove_dir_all(&dir).ok();
    }
}

/// The boundary is exact: a frame AT the snapshot height is already
/// superseded (replay skips `block.height <= height`), one above it is
/// not. Same chain, same rot, one height apart.
#[test]
fn the_degradable_boundary_is_the_snapshot_height_itself() {
    let tolerated = scratch_dir("rot-boundary-at");
    store_with(&tolerated, 1..=6, Some(3));
    rot_block(&tolerated, 3);
    assert!(Store::open(&tolerated).is_ok(), "a frame at the snapshot height is already superseded");
    fs::remove_dir_all(&tolerated).ok();

    let rolled_back = scratch_dir("rot-boundary-above");
    store_with(&rolled_back, 1..=6, Some(3));
    rot_block(&rolled_back, 4);
    let mut store = Store::open(&rolled_back).expect("still not fatal");
    assert!(store.find_block(3).expect("find").is_some());
    assert!(store.find_block(4).expect("find").is_none(), "one height above it is still needed, so the WAL ends");
    fs::remove_dir_all(&rolled_back).ok();
}

/// A rotted frame with nothing readable after it has no upper bound on
/// its own height, so it cannot be proved unnecessary. It is rolled back
/// rather than degraded on a guess — the conservative reading is still
/// the one taken, it just no longer costs the node its life.
#[test]
fn a_rotted_final_frame_is_never_degraded_on_a_guess() {
    let dir = scratch_dir("rot-tail");
    store_with(&dir, 1..=6, Some(6));
    rot_block(&dir, 6);
    let mut store = Store::open(&dir).expect("rolled back, not refused");
    assert!(
        store.find_block(6).expect("find").is_none(),
        "with no readable frame after it, nothing bounds this frame's height — it must not be kept on a guess"
    );
    assert!(store.find_block(5).expect("find").is_some(), "and everything below it is untouched");
    fs::remove_dir_all(&dir).ok();
}

/// The index and replay must answer the same question the same way. The
/// index must not keep the LAST frame written for a height while replay
/// applies the FIRST, so a duplicated height would have made this node
/// serve a peer a block it never applied. Unreachable through
/// `commit_block_unchecked` today; written down as one rule so it stays
/// that way.
#[test]
fn the_index_and_replay_agree_about_a_duplicated_height() {
    let dir = scratch_dir("duplicate-height");
    let mut first = sample_block(1);
    first.time_secs = 111;
    let mut second = sample_block(1);
    second.time_secs = 222;
    {
        let mut store = Store::open(&dir).expect("open");
        store.append_block(&first).expect("append first");
        store.append_block(&second).expect("append duplicate");
        assert_eq!(
            store.find_block(1).expect("find").map(|b| b.time_secs),
            Some(111),
            "the incremental index must keep the first frame for a height"
        );
    }
    let mut store = Store::open(&dir).expect("reopen");
    let served = store.find_block(1).expect("find").expect("height 1 present").time_secs;
    let replayed = store.read_wal().expect("replay").first().expect("at least one block").time_secs;
    assert_eq!(served, 111, "the open()-time index must keep the first frame too");
    assert_eq!(served, replayed, "what a peer is served must be what this node applied");
    fs::remove_dir_all(&dir).ok();
}

/// **The store reads a frame's height off its first eight bytes**
/// (`height_prefix`), for a block and for a certificate entry alike, and
/// opens a margin of history without reading its bodies on that premise.
/// It holds because the consensus encoding writes a `u64` little-endian at
/// a fixed width and both payloads begin with their height; a change to
/// either breaks this before it breaks an index.
#[test]
fn a_frame_names_its_height_in_its_first_eight_bytes() {
    let height = 0x0102_0304_0506_0708u64;
    let block = sample_block(height).encode().expect("encode");
    assert_eq!(height_prefix(&block), Some(height));
    let entry = edet_state::codec::encode(&(height, &b"certificate"[..])).expect("encode");
    assert_eq!(height_prefix(&entry), Some(height));
}

/// **A body in the margin is not read at open, and a rotted one is never
/// served.** Below the snapshot nothing is replayed, so `open` takes such
/// a frame at its header's word when its height sits between its
/// neighbours'; the digest is asked when a peer asks for the block. A
/// flip deep in the body leaves the header consistent: the store opens
/// with nothing rolled back and nothing reported, `find_block` refuses
/// that one height with an error, every other height serves, and the
/// replay above the snapshot is untouched.
#[test]
fn a_rotted_body_in_the_margin_costs_nothing_at_open_and_is_never_served() {
    let dir = scratch_dir("rot-margin-body");
    store_with(&dir, 1..=6, Some(6));
    let offset = *Store::open(&dir).expect("open").block_index.get(&2).expect("indexed");
    let path = dir.join("wal.bin");
    let mut bytes = fs::read(&path).expect("read wal");
    bytes[offset as usize + 36 + 40] ^= 0x01; // past the height, inside the body
    fs::write(&path, bytes).expect("write wal");

    let mut store = Store::open(&dir).expect("open");
    assert!(store.degraded.is_empty(), "nothing in the margin was read, so nothing was judged");
    assert!(
        !fs::read_dir(&dir).expect("list").any(|e| e
            .expect("entry")
            .file_name()
            .to_string_lossy()
            .starts_with("wal.corrupt-at-")),
        "and nothing was rolled back"
    );
    assert!(
        matches!(store.find_block(2), Err(StoreError::Corrupt(_))),
        "a rotted frame is refused when asked for, never served"
    );
    for h in [1u64, 3, 4, 5, 6] {
        assert_eq!(store.find_block(h).expect("find").map(|b| b.height), Some(h));
    }
    let mut replayed = Vec::new();
    store
        .replay_above(6, |b| {
            replayed.push(b.height);
            Ok::<(), StoreError>(())
        })
        .expect("replay");
    assert!(replayed.is_empty(), "nothing above the snapshot, so nothing replays");
    fs::remove_dir_all(&dir).ok();
}

/// The other half: a body ABOVE the snapshot is read at open, because the
/// replay needs it, so a flip deep inside it still ends the WAL there.
#[test]
fn a_rotted_body_above_the_snapshot_still_ends_the_wal_there() {
    let dir = scratch_dir("rot-needed-body");
    store_with(&dir, 1..=6, Some(3));
    let offset = *Store::open(&dir).expect("open").block_index.get(&5).expect("indexed");
    let path = dir.join("wal.bin");
    let mut bytes = fs::read(&path).expect("read wal");
    bytes[offset as usize + 36 + 40] ^= 0x01;
    fs::write(&path, bytes).expect("write wal");

    let mut store = Store::open(&dir).expect("rolled back, not refused");
    assert!(store.find_block(4).expect("find").is_some());
    assert!(store.find_block(5).expect("find").is_none(), "the damaged height is rolled back");
    assert!(store.find_block(6).expect("find").is_none(), "and everything above it");
    fs::remove_dir_all(&dir).ok();
}

/// The replay reads the heights above the snapshot and no others, in
/// order.
#[test]
fn the_replay_reads_only_the_heights_above_the_snapshot() {
    let dir = scratch_dir("replay-above");
    store_with(&dir, 1..=9, Some(5));
    let mut store = Store::open(&dir).expect("open");
    let mut replayed = Vec::new();
    store
        .replay_above(5, |b| {
            replayed.push(b.height);
            Ok::<(), StoreError>(())
        })
        .expect("replay");
    assert_eq!(replayed, vec![6, 7, 8, 9]);
    fs::remove_dir_all(&dir).ok();
}

/// **The log is compacted once the prunable prefix is a quarter of it,
/// and then all of it goes, beside the store rather than under its
/// caller.** Below that a prune is a no-op and the floor stays where it
/// was; at it, the call that starts the copy moves nothing and writes
/// nothing in the live logs, blocks appended meanwhile are kept, and at
/// the hand over both files lose everything below the keep height, every
/// kept frame serves from its moved offset, and a reopen agrees.
///
/// Mutations that bite: compact at every call (the threshold gone), and
/// the first prune below already moves the floor; compact in the call, and
/// the floor moves before the hand over; copy only what the thread copied
/// at the hand over, and the block appended meanwhile is lost.
#[test]
fn pruning_waits_until_the_prunable_prefix_is_a_quarter_of_the_log() {
    let dir = scratch_dir("prune-quarter");
    {
        let mut store = Store::open(&dir).expect("open");
        for h in 1..=100u64 {
            store.append_certificate(h, format!("cert-{h}").as_bytes()).expect("cert");
            store.append_block(&sample_block(h)).expect("append");
        }
    }
    let mut store = Store::open(&dir).expect("open");
    let full = fs::metadata(dir.join("wal.bin")).expect("stat").len();
    store.prune_below(20).expect("prune");
    assert_eq!(store.min_block_height(), Some(1), "a fifth of the log is not worth rewriting the rest");
    assert_eq!(fs::metadata(dir.join("wal.bin")).expect("stat").len(), full, "and nothing was written");

    store.prune_below(26).expect("prune");
    assert_eq!(store.min_block_height(), Some(1), "the copy runs beside the store: nothing has moved");
    assert_eq!(fs::metadata(dir.join("wal.bin")).expect("stat").len(), full, "nor been rewritten");
    store.append_certificate(101, b"cert-101").expect("cert while it copies");
    store.append_block(&sample_block(101)).expect("append while it copies");
    store.settle_compaction().expect("hand over");
    assert_eq!(store.min_block_height(), Some(26), "a quarter is");
    for h in 26..=101u64 {
        assert_eq!(store.find_block(h).expect("find").map(|b| b.height), Some(h));
        assert_eq!(store.find_certificate(h).expect("cert"), Some(format!("cert-{h}").into_bytes()));
    }
    assert!(store.find_block(25).expect("find").is_none());
    assert_eq!(store.find_certificate(25).expect("cert"), None, "the certificates go with their blocks");
    store.append_block(&sample_block(102)).expect("append after a compaction");
    assert_eq!(store.find_block(102).expect("find").map(|b| b.height), Some(102));
    drop(store);

    let mut reopened = Store::open(&dir).expect("reopen");
    assert_eq!(reopened.min_block_height(), Some(26));
    assert_eq!(reopened.max_block_height(), Some(102));
    let heights: Vec<u64> = reopened.read_wal().expect("read").iter().map(|b| b.height).collect();
    assert_eq!(heights, (26..=102).collect::<Vec<_>>());
    assert_eq!(reopened.read_certificates().expect("certs").first().map(|c| c.0), Some(26));
    fs::remove_dir_all(&dir).ok();
}

/// **A reader beside a running node changes nothing in its store**
/// (`open_read_only`, what `export-snapshot` opens): a frame that would
/// make a writable open roll the log back only ends the reader's index,
/// and the file keeps its length.
#[test]
fn a_read_only_open_never_rolls_the_owners_log_back() {
    let dir = scratch_dir("read-only");
    store_with(&dir, 1..=6, None);
    rot_block(&dir, 4);
    let len = fs::metadata(dir.join("wal.bin")).expect("stat").len();
    let mut store = Store::open_read_only(&dir).expect("a reader opens a damaged log");
    assert!(store.find_block(3).expect("find").is_some());
    assert!(store.find_block(4).expect("find").is_none());
    assert_eq!(fs::metadata(dir.join("wal.bin")).expect("stat").len(), len, "the owner's log is untouched");
    assert!(!dir.join(format!("wal.corrupt-at-{}", 0)).exists());
    assert!(store.append_certificate(7, b"x").is_err() || store.append_block(&sample_block(7)).is_err());
    fs::remove_dir_all(&dir).ok();
}

/// **One writer at a time**: while a store is open to write, a second
/// writable open is refused with a reason that names who holds it, before
/// it reads or writes anything; a reader beside it still opens; once the
/// first is closed the next writer opens. `upgrade` and `import-snapshot`
/// on a running home renamed files under the node.
///
/// Mutation that bites: drop the `try_lock` from `open_as`; the second
/// writer opens.
#[test]
fn a_store_open_to_write_refuses_a_second_writer_and_admits_a_reader() {
    let dir = scratch_dir("lock");
    store_with(&dir, 1..=3, None);
    let holder = Store::open(&dir).expect("the first writer");
    let refused = Store::open(&dir).err().expect("a second writer is refused");
    assert!(matches!(&refused, StoreError::Busy(d) if d == &dir), "{refused}");
    assert!(refused.to_string().contains("held by another process"), "{refused}");
    let mut reader = Store::open_read_only(&dir).expect("a reader is not");
    assert!(reader.find_block(3).expect("find").is_some());
    drop(holder);
    assert!(Store::open(&dir).is_ok(), "the next writer opens once the first is closed");
    fs::remove_dir_all(&dir).ok();
}

/// **The snapshot's height and shape are inside its digest**: a height
/// that rotted is refused as corruption, where it resumed the ledger at
/// the wrong height on a state that verified, and so is a shape that
/// rotted; a snapshot naming another shape than this build's is refused
/// by name, never decoded; the two formats before the shape was named
/// still read, as this build's shape.
///
/// Mutation that bites: digest the state alone in `shaped_snapshot_digest`'s
/// place, or read the state whatever shape the header names.
#[test]
fn the_snapshot_height_and_shape_are_inside_its_digest() {
    let dir = scratch_dir("snapshot-height");
    let mut store = Store::open(&dir).expect("open");
    let state = edet_state::State::default();
    store.write_snapshot(10, &state).expect("write");
    assert_eq!(store.read_snapshot().expect("read").map(|(h, _)| h), Some(10));
    assert_eq!(snapshot_height(&dir), Some(10));
    let shape = edet_state::codec::STATE_SHAPE_STAMP;
    assert_eq!(store.read_snapshot_bytes().expect("read").and_then(|s| s.shape), Some(shape));

    let path = dir.join("snapshot.bin");
    let written = fs::read(&path).expect("read the file");
    assert!(written.starts_with(SNAPSHOT_MAGIC));
    for (at, what) in [(12, "height"), (8, "shape")] {
        let mut bytes = written.clone();
        bytes[at] ^= 0x01;
        fs::write(&path, &bytes).expect("rot it");
        assert!(matches!(store.read_snapshot(), Err(StoreError::Corrupt(_))), "a rotted {what} is corruption");
    }

    let payload = edet_state::codec::encode(&state).expect("encode");
    let other = shape - 1;
    let foreign = [&SNAPSHOT_MAGIC[..], &other.to_le_bytes(), &10u64.to_le_bytes()].concat();
    let digest = shaped_snapshot_digest(other, 10, &payload);
    fs::write(&path, [&foreign[..], &digest, &payload].concat()).expect("a snapshot of another shape");
    assert!(matches!(store.read_snapshot(), Err(StoreError::Shape(s)) if s == other), "refused by name");
    assert_eq!(snapshot_height(&dir), Some(10));

    write_unshaped_snapshot(&dir, SNAPSHOT, 8, &payload);
    assert_eq!(store.read_snapshot().expect("read").map(|(h, _)| h), Some(8), "the unshaped format reads");
    assert_eq!(store.read_snapshot_bytes().expect("read").map(|s| (s.height, s.shape)), Some((8, None)));
    assert_eq!(snapshot_height(&dir), Some(8));
    let legacy = [&7u64.to_le_bytes()[..], &sha256(&payload), &payload].concat();
    fs::write(&path, legacy).expect("a snapshot in the earliest format");
    assert_eq!(store.read_snapshot().expect("read").map(|(h, _)| h), Some(7), "it still reads");
    assert_eq!(snapshot_height(&dir), Some(7));
    fs::remove_dir_all(&dir).ok();
}

/// **The undecided cache is replaced whole**: a write that cannot finish
/// leaves the last cache readable, where a truncate-then-write left a torn
/// frame read back as nothing, and a value this node voted for unheld.
///
/// Mutation that bites: write `undecided.bin` in place; the failing write
/// replaces the cache.
#[test]
fn a_failed_write_of_the_undecided_cache_leaves_the_last_one_readable() {
    let dir = scratch_dir("undecided");
    fs::create_dir_all(&dir).expect("dir");
    write_undecided(&dir, 5, &[sample_block(5)]).expect("write");
    assert!(!dir.join("undecided.tmp").exists(), "nothing is left beside it");
    fs::create_dir_all(dir.join("undecided.tmp")).expect("a write that cannot finish");
    assert!(write_undecided(&dir, 6, &[sample_block(6)]).is_err());
    let (height, blocks) = read_undecided(&dir).expect("the last cache still reads");
    assert_eq!((height, blocks.len()), (5, 1));
    fs::remove_dir_all(&dir).ok();
}

/// **A store closed with a compaction in flight hands it over**: no copy
/// thread outlives the store beside the next opener, and the log on disk
/// is as pruned as the last call asked.
#[test]
fn a_store_closed_mid_compaction_hands_it_over() {
    let dir = scratch_dir("close-mid-compaction");
    store_with(&dir, 1..=100, None);
    {
        let mut store = Store::open(&dir).expect("open");
        store.prune_below(40).expect("starts a copy");
        store.append_block(&sample_block(101)).expect("append while it copies");
    }
    assert!(!dir.join("wal.bin.compact").exists());
    let reopened = Store::open(&dir).expect("reopen");
    assert_eq!((reopened.min_block_height(), reopened.max_block_height()), (Some(40), Some(101)));
    fs::remove_dir_all(&dir).ok();
}

/// A rotted certificate frame costs one height's provenance, never the
/// store: certificates are served to peers, never replayed into this
/// node's own state. It must also not be served — a corrupt certificate
/// proves nothing.
#[test]
fn a_rotted_certificate_frame_drops_that_height_and_keeps_the_rest() {
    let dir = scratch_dir("rot-cert");
    {
        let mut store = Store::open(&dir).expect("open");
        store.append_certificate(1, b"cert-for-height-1").expect("append 1");
        store.append_certificate(2, b"cert-for-height-2").expect("append 2");
    }
    let path = dir.join("certificates.bin");
    let mut bytes = fs::read(&path).expect("read certificates");
    bytes[36 + 1] ^= 0x01; // inside the first frame's payload
    fs::write(&path, bytes).expect("write certificates");

    let store = Store::open(&dir).expect("a rotted certificate must not refuse the store");
    assert_eq!(store.find_certificate(1).expect("find"), None, "a corrupt certificate is never served");
    assert_eq!(
        store.find_certificate(2).expect("find"),
        Some(b"cert-for-height-2".to_vec()),
        "the intact certificates are unaffected"
    );
    fs::remove_dir_all(&dir).ok();
}

/// **A torn final frame of either log is cut at open, so the next append
/// lands on a frame boundary.** A full disk during an append leaves a
/// partial frame; "free the disk and restart" then appended after those
/// bytes, the torn header swallowed the frames that followed and, at the
/// restart after that, every one from the tear on was unreadable. The cut
/// bytes are kept beside the log, and a read-only open touches nothing.
///
/// Mutation that bites: take the cut out of `open_as`; the frames written
/// after the tear are lost at the second reopen.
#[test]
fn a_torn_final_frame_is_cut_at_open_and_the_next_appends_read_back() {
    for name in ["certificates.bin", "wal.bin"] {
        let dir = scratch_dir(&format!("torn-cut-{name}"));
        let cert = name == "certificates.bin";
        let append = |store: &mut Store, h: u64| {
            if cert {
                store.append_certificate(h, &[h as u8; 300]).expect("append certificate");
            } else {
                store.append_block(&sample_block(h)).expect("append block");
            }
        };
        let has = |store: &mut Store, h: u64| {
            if cert {
                store.find_certificate(h).expect("find").is_some()
            } else {
                store.find_block(h).expect("find").is_some()
            }
        };
        let one;
        {
            let mut store = Store::open(&dir).expect("open");
            append(&mut store, 1);
            one = fs::metadata(dir.join(name)).expect("stat").len();
            append(&mut store, 2);
        }
        let path = dir.join(name);
        let whole = fs::metadata(&path).expect("stat").len();
        let torn = OpenOptions::new().write(true).open(&path).expect("open for truncate");
        torn.set_len(whole - 100).expect("tear the final frame");
        drop(torn);

        {
            let mut beside = Store::open_read_only(&dir).expect("a read-only open");
            assert!(has(&mut beside, 1) && !has(&mut beside, 2), "{name}: the torn frame is not indexed");
            assert_eq!(fs::metadata(&path).expect("stat").len(), whole - 100, "{name}: a reader cuts nothing");
        }
        {
            let mut store = Store::open(&dir).expect("open");
            assert!(has(&mut store, 1) && !has(&mut store, 2), "{name}: the earlier frame is intact");
            for h in 2..=6 {
                append(&mut store, h);
                assert!(has(&mut store, h), "{name}: {h} reads back in the same run");
            }
        }
        let mut again = Store::open(&dir).expect("reopen");
        for h in 1..=6 {
            assert!(has(&mut again, h), "{name}: {h} reads back after the next restart");
        }
        let kept: Vec<_> = fs::read_dir(&dir)
            .expect("dir")
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(&format!("{name}.torn-at-")))
            .collect();
        assert_eq!(kept.len(), 1, "{name}: the cut bytes are kept");
        assert_eq!(kept[0].metadata().expect("stat").len(), whole - one - 100, "{name}: and are the torn tail");
        fs::remove_dir_all(&dir).ok();
    }
}

/// **A torn tail kept beside the logs is named at every open**, with its
/// bytes, until it is removed: the cut says so once, and the files are
/// the operator's to read and delete. A store with none says nothing.
///
/// Mutation that bites: match the kept name without its marker (the logs
/// are named with the tails).
#[test]
fn a_kept_torn_tail_is_named_at_every_open() {
    let dir = scratch_dir("kept-tails-named");
    drop(Store::open(&dir).expect("open"));
    assert_eq!(kept_tails_line(&dir), None, "a store with no kept tail says nothing");
    fs::write(dir.join("wal.bin.torn-at-96"), [0u8; 40]).expect("a kept tail");
    fs::write(dir.join("certificates.bin.torn-at-12"), [0u8; 2]).expect("another");
    let line = kept_tails_line(&dir).expect("named");
    assert!(line.contains("2 torn tail(s)") && line.contains("42 bytes"), "{line}");
    assert!(line.contains("certificates.bin.torn-at-12, wal.bin.torn-at-96"), "both, in order: {line}");
    drop(Store::open(&dir).expect("an open with tails kept opens"));
    assert!(kept_tails_line(&dir).is_some(), "and the node never removes them");
    fs::remove_dir_all(&dir).ok();
}

/// An intact log is never touched by an open: no cut, no file beside it.
#[test]
fn an_open_of_intact_logs_cuts_nothing() {
    let dir = scratch_dir("intact-no-cut");
    {
        let mut store = Store::open(&dir).expect("open");
        store.append_block(&sample_block(1)).expect("block");
        store.append_certificate(1, b"cert").expect("certificate");
    }
    let sizes = |dir: &Path| ["wal.bin", "certificates.bin"].map(|n| fs::metadata(dir.join(n)).expect("stat").len());
    let before = sizes(&dir);
    drop(Store::open(&dir).expect("reopen"));
    assert_eq!(sizes(&dir), before);
    let beside: Vec<_> = fs::read_dir(&dir)
        .expect("dir")
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".torn-at-"))
        .collect();
    assert!(beside.is_empty(), "nothing was cut, so nothing is kept");
    fs::remove_dir_all(&dir).ok();
}
