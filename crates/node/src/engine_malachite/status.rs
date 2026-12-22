//! The status a running node writes after a commit, and the pending file the loop persists.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::block::Block;
use crate::engine_context::EdetValueId;

use super::streams::PendingValue;

// ---------------------------------------------------------------------------
// External observability for a real running node (loopback cluster
// harness + its automated test — this crate has no other window into a
// node once its `Replica` is moved into this loop's ownership below).
// Deliberately NOT part of the consensus-critical path: nothing here is
// consulted by any `AppMsg` handler, only written after a commit already
// landed, so a failure to write it can never affect agreement itself.
// ---------------------------------------------------------------------------

/// What one node currently knows about its own committed state — the
/// height and the state hash `serve::views`'s `/network` endpoint also
/// serves, and the chain they are of — mirrored here for a node with no
/// client port and for a reader on the host. The desktop client's Node
/// screen reads it (`src-tauri/src/node_host.rs`): the file's modification
/// time is when this node last committed, by the host's clock, and the chain
/// id is what lets that screen compare this height with the heights the
/// wallet reads for the network it signs for, and with no other.
#[derive(Serialize)]
struct EngineStatus<'a> {
    height: u64,
    state_hash: String,
    chain_id: &'a str,
}

/// Best-effort, atomic (write-temp-then-rename) status write after a commit.
/// Never propagates an error — this is an observability side channel, not
/// something the consensus loop should ever fail over.
pub(super) fn write_status(path: &std::path::Path, height: u64, state_hash: [u8; 32], chain_id: &str) {
    let status = EngineStatus { height, state_hash: state_hash.iter().map(|b| format!("{b:02x}")).collect(), chain_id };
    let Ok(json) = serde_json::to_vec_pretty(&status) else { return };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// Snapshot `pending` to `undecided.bin` under `node.cfg.data_dir` — a
/// no-op for an in-memory replica (`data_dir: None`, e.g. every unit test in
/// this module), matching `Replica`'s own durability gating. Reads
/// `node.cfg.data_dir` directly, never `node.lock()`: `cfg` is a plain
/// field, not behind the core `Mutex`, which is exactly what lets this be
/// called from inside the `Decided` handler while that handler still holds
/// the lock (`core.record_outcomes` et al) without deadlocking.
///
/// A write failure (full disk, permissions) is logged and swallowed, never
/// propagated: this cache is a liveness optimization only (`store::
/// write_undecided`'s doc comment), and a consensus loop that stalled or
/// crashed over a failed BACKUP write would be strictly worse than one that
/// just tries again next time `pending` changes.
pub(super) fn persist_pending(node: &crate::serve::Node, height: u64, pending: &BTreeMap<EdetValueId, PendingValue>) {
    let Some(dir) = &node.cfg.data_dir else { return };
    let blocks: Vec<Block> = pending.values().map(|pv| pv.block.clone()).collect();
    if let Err(e) = crate::store::write_undecided(dir, height, &blocks) {
        say!("persist_pending(height={height}): failed to write the undecided-proposal cache: {e}");
    }
}
