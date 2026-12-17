//! The undecided cache: the proposals held for the height being decided.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;

use crate::block::{sha256, Block};

use super::wal::walk_frames;
use super::{count, sync_dir, StoreError, Wrote};

/// (`engine_malachite::run` — the `AppMsg::StartedRound`/`Decided`
/// handlers): the undecided-proposal cache — every block this node currently
/// holds in its in-memory `pending` map for the CURRENT height, written to
/// `undecided.bin` so a crash-and-restart does not lose a value this node
/// already voted for and force it to fall back to a full sync (a liveness
/// gap, not a safety one: Malachite's own WAL already covers vote
/// persistence, so nothing here is ever load-bearing for double-signing —
/// see the `engine_malachite` module doc for the measured claim this must
/// not overstate).
///
/// Same manual frame format as `append_block`/`append_certificate`
/// (`[len:u32][sha256:32][payload]`) but its own file. Unlike those two, this
/// is NOT an append-only history: there
/// is exactly one live height's worth of undecided blocks at a time, so each
/// call REPLACES the whole file rather than appending a new frame — the
/// previous content (a stale, now-superseded snapshot, or the previous
/// height's leftovers) is exactly what should stop existing.
///
/// **Replaced whole, like the snapshot**: written to a temporary file, synced
/// and renamed over the last one. Truncated and rewritten in place, a crash
/// between the two left a torn frame, read back as nothing: the values this
/// node voted for were gone, and a decision for one of them was a value it
/// did not hold, a halt (`commit_certified`).
///
/// Free functions taking `dir` directly, not `Store` methods: this file is
/// read once at `run` startup — before the loop, so before `run` has any
/// other reason to hold a `Store` handle open on this directory — and
/// written on every `pending` insertion. Requiring a live `Store` (which
/// re-scans the whole WAL at `open`) just to reach one small side file would
/// make every insertion pay for a WAL scan it does not need.
pub fn write_undecided(dir: impl AsRef<Path>, height: u64, blocks: &[Block]) -> Result<(), StoreError> {
    let payload = edet_state::codec::encode(&(height, blocks))
        .map_err(|e| StoreError::Corrupt(format!("undecided encode: {e}")))?;
    let digest = sha256(&payload);
    let len = payload.len() as u32;
    let dir = dir.as_ref();
    let tmp = dir.join("undecided.tmp");
    {
        let mut f = File::create(&tmp)?;
        f.write_all(&len.to_le_bytes())?;
        f.write_all(&digest)?;
        f.write_all(&payload)?;
        f.sync_data()?;
        count(Wrote::Undecided, 36 + payload.len() as u64);
    }
    fs::rename(&tmp, dir.join("undecided.bin"))?;
    sync_dir(dir)?;
    Ok(())
}

/// Read back whatever `write_undecided` last wrote — `(height, blocks)`.
/// Deliberately `Option`, never `Result`: a missing file (no data dir, or
/// one written before this cache existed), a torn frame (a disk that lost
/// what it acknowledged), or a
/// frame that fails its digest check all collapse to `None` exactly like
/// `walk_frames`' existing torn-tail tolerance, reusing that same function
/// rather than re-implementing its bounds/digest checks. This is what the
/// caller's "tolerate a missing or torn file as empty" contract requires: an
/// undecided-proposal cache that fails to load must degrade to the node's
/// behaviour (empty `pending`, fall back to sync), never turn into
/// a startup error.
pub fn read_undecided(dir: impl AsRef<Path>) -> Option<(u64, Vec<Block>)> {
    let path = dir.as_ref().join("undecided.bin");
    let mut bytes = Vec::new();
    File::open(&path).ok()?.read_to_end(&mut bytes).ok()?;
    let (_offset, payload) = walk_frames(&bytes).ok()?.into_iter().next()?;
    edet_state::codec::decode::<(u64, Vec<Block>)>(payload).ok()
}
