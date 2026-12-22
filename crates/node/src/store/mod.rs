//! Durable storage: a write-ahead log of decided blocks plus periodic state
//! snapshots. Recovery = load the latest snapshot, replay the WAL tail.
//! Closed history prunes with each snapshot: the reputation quantities are
//! carried state, so blocks below the snapshot height can archive.
//!
//! A store's files: `wal.bin` (the blocks) and `certificates.bin` (their
//! commit certificates), both append-only and compacted below the prune
//! floor; `snapshot.bin`, the latest snapshot, and `snapshot.prev.bin`, the
//! one it replaced, which only `export-snapshot` reads (`write_snapshot`);
//! `snapshot.shape<S>.bin`, the snapshot of shape S that `upgrade` converted,
//! kept for a build of that shape to start from and read by nothing here
//! (`write_converted_snapshot`); `undecided.bin`, the proposals held for the
//! height being decided (`write_undecided`); and `LOCK`, held by the one writer.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::block::{sha256, Block};

use snapshot::{
    read_snapshot_bytes_at, read_snapshot_file, shaped_snapshot_digest, snapshot_height, PREVIOUS_SNAPSHOT, SNAPSHOT,
    SNAPSHOT_MAGIC,
};
use wal::{
    cut_torn_tail, height_prefix, index_wal, judge_wal, kept_tails_line, quarantine_tail, read_frame_at, FrameReader,
    WalDamage,
};

#[cfg(test)]
mod bitrot_tests;
mod snapshot;

#[cfg(test)]
mod tests;
mod undecided;
mod wal;

#[cfg(feature = "fuzzing")]
pub(crate) use snapshot::parse_snapshot_bytes;
#[cfg(all(test, feature = "malachite"))]
pub(crate) use snapshot::write_unshaped_snapshot;
pub use snapshot::{kept_snapshot_name, SnapshotBytes};
pub use undecided::{read_undecided, write_undecided};

#[derive(Debug)]
pub enum StoreError {
    Io(std::io::Error),
    Corrupt(String),
    Codec(crate::block::CodecError),
    /// Another opener holds this store's lock (`LOCK_FILE`).
    Busy(PathBuf),
    /// A snapshot of another state shape than this build's, named by the
    /// protocol that first wrote that shape (`codec::STATE_SHAPE_STAMP`).
    Shape(u32),
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        StoreError::Io(e)
    }
}

impl From<crate::block::CodecError> for StoreError {
    fn from(e: crate::block::CodecError) -> Self {
        StoreError::Codec(e)
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Io(e) => write!(f, "io: {e}"),
            StoreError::Corrupt(m) => write!(f, "corrupt store: {m}"),
            StoreError::Codec(e) => write!(f, "codec: {e}"),
            StoreError::Busy(dir) => write!(
                f,
                "the store at {} is held by another process (a running node, an `upgrade`, an \
                 `import-snapshot`, an `adopt-undecided` or a `log-aside`): stop it first",
                dir.display()
            ),
            StoreError::Shape(shape) => write!(
                f,
                "the snapshot holds the state in the shape of protocol {shape}, and this build reads the shape of \
                 protocol {}: a home of an earlier shape crosses by `malachite upgrade --home DIR` at a halt \
                 (doc/runbook.md, \"Coordinated protocol upgrade\"), one of a later shape was written by a later build",
                edet_state::codec::STATE_SHAPE_STAMP
            ),
        }
    }
}

impl std::error::Error for StoreError {}

/// **The file every writable opener of a store holds an exclusive lock on**,
/// for as long as it holds the store: the node, `upgrade`, `import-snapshot`
/// and `adopt-undecided`, and `log-aside`, which writes beside it
/// (`hold_lock`). A second opener is refused (`StoreError::Busy`) before it
/// reads or writes anything.
///
/// Nothing else stopped one: `upgrade` and `import-snapshot` on a running
/// home snapshot, prune and rename files under the node's feet (`open_as`
/// creates and appends, `compact_from` renames the log), and the only guards
/// were the consensus port's bind check, which a subcommand never makes, and
/// the engine's lock on its own log, taken after this store is opened and
/// replayed. Advisory: a process that does not ask is not stopped, and a
/// reader beside the node (`open_read_only`, `export-snapshot`) does not ask.
pub const LOCK_FILE: &str = "LOCK";

/// What a write is counted under (`written`).
#[derive(Clone, Copy)]
enum Wrote {
    Wal,
    Certificates,
    Snapshot,
    Undecided,
    Compact,
    BlockPayload,
}

/// **Bytes this process has written to a store's files**, counted where they
/// are written and read at a scrape (`written`): the frames appended to
/// `wal.bin` and `certificates.bin`, the snapshots staged, the undecided cache
/// rewritten, the copies a compaction makes of what it keeps, and beside them
/// the payload bytes of the blocks appended. **Write amplification is the
/// first over the last**: a block costs its frame and its certificate's, its
/// share of a snapshot every interval, the undecided cache's rewrites while it
/// is decided, and the copies a compaction makes of the log it keeps.
///
/// Counters of the process, not of one store: a node holds one writable store,
/// and the undecided cache is written by a function that holds none. A repair
/// that copies bytes aside (a torn tail kept, a log quarantined) is not
/// counted: it is rare, and not a write the commit path makes.
static WRITTEN: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

fn count(kind: Wrote, bytes: u64) {
    WRITTEN[kind as usize].fetch_add(bytes, Ordering::Relaxed);
}

/// The counters of `WRITTEN`, read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Written {
    pub wal: u64,
    pub certificates: u64,
    pub snapshot: u64,
    pub undecided: u64,
    pub compact: u64,
    /// The payload bytes of the blocks among `wal`'s: what amplification is
    /// measured against.
    pub block_payload: u64,
}

/// What this process has written to the store's files so far.
pub fn written() -> Written {
    let get = |kind: Wrote| WRITTEN[kind as usize].load(Ordering::Relaxed);
    Written {
        wal: get(Wrote::Wal),
        certificates: get(Wrote::Certificates),
        snapshot: get(Wrote::Snapshot),
        undecided: get(Wrote::Undecided),
        compact: get(Wrote::Compact),
        block_payload: get(Wrote::BlockPayload),
    }
}

pub struct Store {
    dir: PathBuf,
    wal: File,
    /// `certificates.bin`, held open for the store's life like the WAL. One
    /// descriptor per store rather than one per commit: a commit that had to
    /// open the file found `EMFILE` whenever something else on the process
    /// was holding descriptors, and a failed append is a failed commit, which
    /// halts the node (`commit_certified`). `None` only for a read-only store
    /// over a home that never wrote one.
    certs: Option<File>,
    /// Height -> byte offset of the FRAME START in `wal.bin`. Built once
    /// at `open` by walking the WAL's frame headers, then kept current
    /// incrementally by `append_block`. This is what turns `find_block` from an
    /// O(WAL length) full re-scan (the amplification DoS the adversarial review
    /// found — every peer sync request paid for the whole chain) into one seek
    /// plus one frame read. `BTreeMap`, not `HashMap`: this codebase keeps that
    /// rule even for node-local, non-replicated structures like this one, on
    /// the general principle that a keyed collection here is a `BTreeMap`
    /// unless there's a specific reason otherwise — and it makes the range
    /// queries replay and pruning ask ("every height above N") cheap.
    block_index: BTreeMap<u64, u64>,
    /// Same idea as `block_index`, over `certificates.bin`.
    cert_index: BTreeMap<u64, u64>,
    /// Frame starts in `wal.bin` that were found UNUSABLE at `open` — a
    /// failed digest (bit rot) or a payload that would not decode — AND that
    /// `open` proved are not needed, because the snapshot on disk already
    /// covers their height. They are absent from `block_index`, so nothing
    /// can serve them (`find_block`), and `read_wal` skips exactly these
    /// offsets and no others: a frame that rots AFTER this set was computed
    /// still refuses the read, because it was never proved unnecessary.
    degraded: std::collections::BTreeSet<u64>,
    /// The lock on `LOCK_FILE`, held for the store's life by a writable
    /// opener; `None` for a reader.
    _lock: Option<File>,
    /// A compaction copying the logs' kept parts off the commit path
    /// (`prune_below`), handed over at a later call.
    compacting: Option<Compaction>,
    /// The `prune_below` a copy in flight turned away, kept so the hand-over
    /// acts on it (`settle_compaction`, the next prune): a log ends as pruned
    /// as the last call asked, however slow the copy was.
    asked_keep_from: Option<u64>,
}

/// **A compaction running beside the store**: both logs' kept parts copied
/// into temporary files by threads of their own, while blocks go on being
/// appended to the live files (`prune_below`).
struct Compaction {
    /// The lowest height kept.
    keep_from: u64,
    wal: Copy,
    certs: Option<Copy>,
}

/// One log's background copy: its bytes from `cut` to `end` (its length when
/// the copy began), streamed into `<name>.compact` and synced by `job`.
struct Copy {
    name: &'static str,
    cut: u64,
    end: u64,
    job: std::thread::JoinHandle<std::io::Result<()>>,
}

impl Copy {
    /// Start copying `name`'s bytes from `cut` to `end` in a thread.
    fn start(dir: &Path, name: &'static str, cut: u64, end: u64) -> Copy {
        let (from, to) = (dir.join(name), dir.join(format!("{name}.compact")));
        let job = std::thread::spawn(move || {
            let mut src = File::open(&from)?;
            src.seek(SeekFrom::Start(cut))?;
            let mut dst = File::create(&to)?;
            count(Wrote::Compact, std::io::copy(&mut src.take(end - cut), &mut dst)?);
            dst.sync_data()
        });
        Copy { name, cut, end, job }
    }
}

/// **The prunable prefix of a log is dropped once it is a quarter of the
/// file**, not at every snapshot.
///
/// The WAL holds a margin of blocks counted in blocks, a day of them by
/// default, and a block at the batch ceiling is about 150 KB, so a busy day's
/// log is gigabytes. Rewriting it at every snapshot — every 128 blocks, on
/// every validator at the same height, under the node lock — wrote the whole
/// margin again for each interval appended. Compacting only once the dead
/// prefix is a quarter of the file bounds the rewrite at three bytes per byte
/// appended at any size, and the file at four thirds of the margin. An
/// absolute trigger (so many MiB) would not: its rewrite per byte appended
/// grows with the margin.
///
/// **And the rewrite runs beside the commit, not under it** (`prune_below`).
/// Measured on this box (a scratch probe over `prune_below` at the trigger,
/// release build, honest full blocks): 879 MiB kept took 1.06 s on tmpfs and
/// 0.40 s on btrfs, whose copies share extents. A busy day's margin, 86,400
/// such blocks, is about 12 GiB kept: six to fifteen seconds every
/// validator held the node lock at the same height, every read and every
/// commit waiting behind it.
const COMPACT_WHEN_PRUNABLE_IS_ONE_IN: u64 = 4;

/// WAL frame: [len: u32 LE][sha256 of payload: 32][payload]. Shared by
/// `wal.bin`, `certificates.bin` and (
/// written directly against a directory rather than through a `Store`
/// handle — see `write_undecided`) `undecided.bin`.
impl Store {
    pub fn open(dir: impl AsRef<Path>) -> Result<Store, StoreError> {
        Store::open_as(dir.as_ref(), true)
    }

    /// **Open a store to read it beside the node that owns it**, as
    /// `export-snapshot` does: nothing is created, nothing is truncated or
    /// quarantined, and a damaged frame ends the index there instead of
    /// rolling the owner's log back. Writes through it fail.
    pub fn open_read_only(dir: impl AsRef<Path>) -> Result<Store, StoreError> {
        Store::open_as(dir.as_ref(), false)
    }

    fn open_as(dir: &Path, writable: bool) -> Result<Store, StoreError> {
        let dir = dir.to_path_buf();
        let lock = if writable {
            fs::create_dir_all(&dir)?;
            let lock = hold_lock(&dir)?;
            // A compaction a crash or a kill cut short left its copy behind;
            // the live logs were never touched until a copy was whole.
            for name in ["wal.bin", "certificates.bin"] {
                let _ = fs::remove_file(dir.join(format!("{name}.compact")));
            }
            // Read before this open cuts anything, which says so itself.
            if let Some(line) = kept_tails_line(&dir) {
                say!("{line}");
            }
            Some(lock)
        } else {
            None
        };
        let mut wal = if writable {
            OpenOptions::new()
                .create(true)
                .append(true)
                .read(true)
                .open(dir.join("wal.bin"))?
        } else {
            File::open(dir.join("wal.bin"))?
        };

        // Build the height->offset index by walking the frame HEADERS and
        // seeking over the bodies (`index_wal`): a body is read only where a
        // header cannot be trusted alone or the replay that follows needs it,
        // so the cost of opening a store is the frames above its snapshot,
        // not the margin of history it keeps for its peers. Tolerates a torn
        // tail as every reader here does: a partial final frame from a crash
        // mid-append is dropped from the index, not an error, and a writer
        // cuts it off (`cut_torn_tail`) so the next append starts a frame.
        let snapshot_at = snapshot_height(&dir).unwrap_or(0);
        let (frames, wal_whole) = index_wal(&mut wal, snapshot_at)?;
        if writable {
            cut_torn_tail(&dir, "wal.bin", &mut wal, wal_whole)?;
        }
        let (block_index, degraded) = match judge_wal(&frames, snapshot_at) {
            Ok(indexed) => indexed,
            Err(WalDamage::Unrecoverable { at }) => {
                // Roll back to the last good frame rather than refusing to
                // start, and keep everything: `quarantine_tail` copies the
                // whole WAL aside before truncating, so nothing is destroyed
                // and the damage stays available to look at. A reader beside
                // a running node never truncates its log; it indexes the
                // prefix and leaves the damage to the owner.
                if writable {
                    quarantine_tail(&dir, &mut wal, at)?;
                }
                // The prefix is intact by construction — `judge_wal` stops at
                // the FIRST frame it cannot recover, so everything before `at`
                // already indexed cleanly. A second failure here would mean
                // the walk is not deterministic, which is a bug rather than
                // bit rot, and it is right to refuse then.
                let kept: Vec<(u64, Option<u64>)> = frames.into_iter().filter(|&(o, _)| o < at).collect();
                judge_wal(&kept, snapshot_at).map_err(|d| StoreError::Corrupt(d.to_string()))?
            }
        };
        for offset in &degraded {
            say!(
                "store {}: the WAL frame at offset {offset} is unreadable (bit rot) — it is below the snapshot \
                 height, so nothing needs it: dropped from the index and never served to a peer",
                dir.display()
            );
        }
        let path = dir.join("certificates.bin");
        let mut certs = if writable {
            Some(OpenOptions::new().create(true).append(true).read(true).open(&path)?)
        } else {
            File::open(&path).ok()
        };
        let cert_index = match certs.as_mut() {
            Some(file) => {
                let (index, whole) = Store::build_cert_index(&dir, file)?;
                if writable {
                    cut_torn_tail(&dir, "certificates.bin", file, whole)?;
                }
                index
            }
            None => BTreeMap::new(),
        };

        Ok(Store {
            dir,
            wal,
            certs,
            block_index,
            cert_index,
            degraded,
            _lock: lock,
            compacting: None,
            asked_keep_from: None,
        })
    }

    /// **Finish one log's background copy**: what was appended since it began
    /// is copied after it, the copy synced and renamed over the live file, and
    /// the live handle reopened. Never the whole file in memory: the kept part
    /// is a margin of blocks, gigabytes on a busy chain. The kept frames are
    /// copied verbatim, so nothing is decoded and nothing re-verified; a frame
    /// that rotted stays as rotted as it was, for `open` to judge as it always
    /// does.
    ///
    /// Written to a temporary file and renamed, so a crash mid-compaction
    /// leaves the original intact: the frames are the node's only copy of
    /// anything it has not snapshotted. What this costs the caller is the tail
    /// appended while the thread copied, not the margin.
    fn hand_over(dir: &Path, file: &mut File, copy: Copy) -> Result<(), StoreError> {
        let tmp = dir.join(format!("{}.compact", copy.name));
        let copied = copy
            .job
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("the copy thread panicked")));
        if let Err(e) = copied {
            let _ = fs::remove_file(&tmp);
            return Err(StoreError::Io(e));
        }
        {
            let mut src = &*file;
            src.seek(SeekFrom::Start(copy.end))?;
            let mut dst = OpenOptions::new().append(true).open(&tmp)?;
            count(Wrote::Compact, std::io::copy(&mut src, &mut dst)?);
            dst.sync_data()?;
        }
        fs::rename(&tmp, dir.join(copy.name))?;
        sync_dir(dir)?;
        *file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(dir.join(copy.name))?;
        Ok(())
    }

    /// Hand over a finished compaction: both logs renamed, the indexes and the
    /// degraded set moved by the length of each prefix. A copy that failed (a
    /// full disk) is logged and dropped, and the logs stay whole: a log kept
    /// too long costs disk, a refused commit halts the node.
    fn finish_compaction(&mut self, c: Compaction) -> Result<(), StoreError> {
        let dir = self.dir.clone();
        let (keep_from, cut) = (c.keep_from, c.wal.cut);
        if let Err(e) = Store::hand_over(&dir, &mut self.wal, c.wal) {
            say!("store {}: compacting wal.bin failed, the log is kept whole: {e}", dir.display());
            if let Some(certs) = c.certs {
                let _ = certs.job.join();
                let _ = fs::remove_file(dir.join("certificates.bin.compact"));
            }
            return Ok(());
        }
        self.block_index = self.block_index.range(keep_from..).map(|(&h, &at)| (h, at - cut)).collect();
        self.degraded = self.degraded.range(cut..).map(|&at| at - cut).collect();
        if let (Some(copy), Some(certs)) = (c.certs, self.certs.as_mut()) {
            let cert_cut = copy.cut;
            match Store::hand_over(&dir, certs, copy) {
                Ok(()) => {
                    self.cert_index = self
                        .cert_index
                        .range(keep_from..)
                        .filter(|(_, &at)| at >= cert_cut)
                        .map(|(&h, &at)| (h, at - cert_cut))
                        .collect();
                }
                Err(e) => {
                    say!("store {}: compacting certificates.bin failed, the log is kept whole: {e}", dir.display())
                }
            }
        }
        Ok(())
    }

    /// **Wait for a compaction in flight and hand it over**, as a store being
    /// closed does: what the floor is after a prune, at once.
    pub fn settle_compaction(&mut self) -> Result<(), StoreError> {
        loop {
            if let Some(c) = self.compacting.take() {
                self.finish_compaction(c)?;
            }
            let Some(keep_from) = self.asked_keep_from.take() else { return Ok(()) };
            self.start_compaction(keep_from)?;
            if self.compacting.is_none() {
                return Ok(());
            }
        }
    }

    /// **Prune both logs below `keep_from`, once there is enough to prune.**
    ///
    /// A WAL that is never pruned grows with the chain's age, for ever, and an
    /// empty block is paced at one a second — about 31.5 million frames a year
    /// on an idle chain. Nothing replays a height below the last snapshot, so
    /// nothing needs one. **What is lost is the ability to SERVE those heights
    /// to a peer**, which is why the caller keeps a margin below the snapshot
    /// and why `min_block_height` exists: a node that has pruned must say so,
    /// or it answers a sync request for a height it does not have. A chain
    /// whose every node has pruned the same range has those blocks only in
    /// whatever archive its operators kept — a property of a log that is
    /// replayable rather than authoritative, and the one `quarantine_tail`
    /// already relies on.
    ///
    /// A no-op until the prunable prefix is a quarter of the WAL
    /// (`COMPACT_WHEN_PRUNABLE_IS_ONE_IN`), so the log keeps at least the
    /// margin and at most four thirds of it plus what is appended while a
    /// compaction runs, and `min_block_height` says exactly where it starts.
    /// Heights ascend through both files, so what is dropped is a prefix and
    /// what is kept is copied whole.
    ///
    /// **The copy runs in threads of its own** (`Copy::start`) while blocks go
    /// on being appended, and the call that finds it finished hands it over
    /// (`hand_over`): the caller holds the node lock, and a busy day's margin
    /// held it for seconds. Until then the floor stays where it was, so a
    /// prune shows at the snapshot after the copy ends, or at once through
    /// `settle_compaction`; a prune a running copy turns away is kept as the
    /// ask the hand-over acts on, so the log ends as pruned as the last call
    /// asked; a store being closed hands over what is in flight.
    pub fn prune_below(&mut self, keep_from: u64) -> Result<(), StoreError> {
        if let Some(c) = self.compacting.take() {
            if !(c.wal.job.is_finished() && c.certs.as_ref().is_none_or(|copy| copy.job.is_finished())) {
                self.compacting = Some(c);
                // Kept for the hand-over: the floor the last call asked for,
                // not the one the copy in flight happened to carry.
                self.asked_keep_from = Some(keep_from);
                return Ok(());
            }
            self.finish_compaction(c)?;
        }
        self.asked_keep_from = None;
        self.start_compaction(keep_from)
    }

    /// Start copying both logs' kept parts below `keep_from`, once the
    /// prunable prefix is a quarter of the WAL (`prune_below` says the rest).
    fn start_compaction(&mut self, keep_from: u64) -> Result<(), StoreError> {
        if keep_from == 0 || self.block_index.keys().next().is_none_or(|&lowest| lowest >= keep_from) {
            return Ok(());
        }
        let wal_len = self.wal.metadata()?.len();
        let cut = self.block_index.range(keep_from..).next().map_or(wal_len, |(_, &at)| at);
        if cut.saturating_mul(COMPACT_WHEN_PRUNABLE_IS_ONE_IN) < wal_len {
            return Ok(());
        }
        let wal = Copy::start(&self.dir, "wal.bin", cut, wal_len);
        let certs = match self.certs.as_ref() {
            Some(file) => {
                let certs_len = file.metadata()?.len();
                let cert_cut = self.cert_index.range(keep_from..).next().map_or(certs_len, |(_, &at)| at);
                (cert_cut > 0).then(|| Copy::start(&self.dir, "certificates.bin", cert_cut, certs_len))
            }
            None => None,
        };
        self.compacting = Some(Compaction { keep_from, wal, certs });
        Ok(())
    }

    /// The lowest block height this store can still serve. `None` when it
    /// holds no block at all.
    pub fn min_block_height(&self) -> Option<u64> {
        self.block_index.keys().next().copied()
    }

    /// The highest height still in the WAL, or `None` for an empty log.
    ///
    /// What `import-snapshot` asks before it writes: a home already at or past
    /// the imported height would be REWOUND by the import, which is the one
    /// thing a recovery must not do.
    pub fn max_block_height(&self) -> Option<u64> {
        self.block_index.keys().next_back().copied()
    }

    /// The certificate log's index, by a walk of `file` that reads each frame
    /// (they are a few hundred bytes) and decodes nothing: a frame's height is
    /// its payload's first eight bytes, the consensus encoding's `u64`.
    ///
    /// An unreadable certificate frame is dropped from the index rather
    /// than refusing the whole store — unconditionally, unlike the WAL, and
    /// for a reason that does not depend on any snapshot height: a
    /// certificate is provenance served to peers (`decided_value_at`), never
    /// input to this node's own state. Nothing reconstructs anything from
    /// this file (`read_certificates` has no production caller), so a rotted
    /// entry costs one height's worth of proof this node can hand a syncing
    /// peer — which then asks another node — and refusing to boot over it
    /// would trade a whole validator for that. Dropped from the index means
    /// `find_certificate` answers `None`, so a corrupt certificate is never
    /// served either.
    ///
    /// The offset the last whole frame ends at comes back with the index: what
    /// lies past it is a torn tail (`cut_torn_tail`).
    fn build_cert_index(dir: &Path, file: &mut File) -> Result<(BTreeMap<u64, u64>, u64), StoreError> {
        let mut index = BTreeMap::new();
        let mut frames = FrameReader::new(file)?;
        for (offset, payload) in &mut frames {
            let payload = payload?;
            match payload.as_deref().and_then(height_prefix) {
                // First frame per height wins, matching `block_index`'s rule
                // (see `judge_wal`) so the two files answer consistently.
                Some(height) => {
                    index.entry(height).or_insert(offset);
                }
                None => say!(
                    "store {}: the certificate frame at offset {offset} is unreadable — dropped from the index; \
                     this node can no longer serve that height's commit certificate to a syncing peer",
                    dir.display()
                ),
            }
        }
        Ok((index, frames.at))
    }

    pub fn append_block(&mut self, block: &Block) -> Result<(), StoreError> {
        let payload = block.encode()?;
        let digest = sha256(&payload);
        let len = payload.len() as u32;
        // Capture the frame start BEFORE writing, from a metadata call
        // rather than the file's cursor. The WAL is opened in append mode,
        // so every write lands at EOF regardless of the cursor; querying the
        // length explicitly is the only way to learn where that EOF is
        // without assuming append-mode cursor semantics we don't control.
        let offset = self.wal.metadata()?.len();
        self.wal.write_all(&len.to_le_bytes())?;
        self.wal.write_all(&digest)?;
        self.wal.write_all(&payload)?;
        self.wal.sync_data()?;
        count(Wrote::Wal, 36 + payload.len() as u64);
        count(Wrote::BlockPayload, payload.len() as u64);
        // FIRST frame per height wins, never the last. `Replica::open`'s
        // replay applies the frame the index names for each height
        // (`replay_above`), so an index that let a duplicate overwrite the
        // entry would answer `find_block` with a block this node never
        // applied — serving a peer one history while holding another.
        // Unreachable through the commit path (`commit_block_unchecked` refuses
        // anything but `height + 1`), which is exactly why the two rules must
        // be written down as one rather than left to coincide.
        self.block_index.entry(block.height).or_insert(offset);
        Ok(())
    }

    /// **Replay every block above `height`, one frame at a time**, in height
    /// order, handing each to `apply` — what `Replica::open` runs on top of
    /// its snapshot. Only the frames above the snapshot are read, and never
    /// more than one is held: the margin of history below it is for peers.
    ///
    /// Every such frame was read and judged by `open` (`index_wal` reads the
    /// bodies above the snapshot), so a frame that fails here rotted after
    /// that, and it refuses the replay: it may be a height this node has to
    /// replay, and a silently shortened history would resume the ledger from a
    /// state no other node holds.
    pub fn replay_above<E: From<StoreError>>(
        &mut self,
        height: u64,
        mut apply: impl FnMut(Block) -> Result<(), E>,
    ) -> Result<(), E> {
        let frames: Vec<(u64, u64)> = self
            .block_index
            .range(height.saturating_add(1)..)
            .map(|(&h, &at)| (h, at))
            .collect();
        for (_, at) in frames {
            let payload = read_frame_at(&self.wal, at)?;
            apply(Block::decode(&payload).map_err(StoreError::from)?)?;
        }
        Ok(())
    }

    /// Read every usable frame, in the order written; a torn tail (partial
    /// final frame from a crash mid-append) is tolerated and ignored. A full
    /// O(WAL length) read for a test or a tool that wants the whole log;
    /// replay reads only what is above the snapshot (`replay_above`).
    ///
    /// Skips exactly the frames `open` recorded as `degraded` — unreadable
    /// AND provably below the snapshot height. Any OTHER unreadable frame
    /// refuses the read.
    pub fn read_wal(&mut self) -> Result<Vec<Block>, StoreError> {
        let mut blocks = Vec::new();
        for (offset, payload) in FrameReader::new(&self.wal)? {
            match payload?.map(|p| Block::decode(&p)) {
                Some(Ok(block)) => blocks.push(block),
                _ if self.degraded.contains(&offset) => continue,
                Some(Err(e)) => return Err(e.into()),
                None => return Err(StoreError::Corrupt(format!("frame at offset {offset}"))),
            }
        }
        Ok(blocks)
    }

    /// **Write the snapshot at `height`**: `SNAPSHOT_MAGIC`, the state's shape
    /// stamp, the height, the SHA-256 of the three together, then the state,
    /// to a temporary file synced and renamed over the last one.
    ///
    /// The height is inside the digest because it is what the replay starts
    /// above and what `index_wal` trusts frames below: a height that rotted
    /// outside the digest resumed the ledger at the wrong height on a state
    /// that verified.
    ///
    /// **The snapshot it replaces is kept as `snapshot.prev.bin`**, one and no
    /// more. A chain that stopped at a snapshot's height has no certified
    /// block above its latest snapshot, which is what certifies a snapshot,
    /// and a stopped chain commits none: the previous one has a whole
    /// interval of them above it, which the prune floor (two intervals at
    /// least below the latest, `Replica::snapshot_now`) leaves in the logs,
    /// so `export-snapshot` starts from it (`engine_malachite::export_snapshot`).
    /// Nothing else reads it: a start, `upgrade` and `import-snapshot` read
    /// the latest, and the floor and the replay are measured from it. A
    /// snapshot written by `upgrade` or `import-snapshot` keeps a previous
    /// too, which costs the disk of one more state and changes nothing they
    /// read. The old file gets its new name by a hard link (a copy where the
    /// filesystem has none) renamed into place BEFORE the new snapshot is
    /// renamed over it, so `snapshot.bin` is whole at every instant: a crash
    /// between the two leaves the previous naming the latest, never a store
    /// with no snapshot to replay from.
    pub fn write_snapshot(&mut self, height: u64, state: &edet_state::State) -> Result<(), StoreError> {
        write_snapshot_in(&self.dir, height, state)
    }

    /// The directory this store keeps its files in.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `state` at `height` in the snapshot format, written to
    /// `snapshot.tmp` and synced, for a rename to put in place.
    fn stage_snapshot(&self, height: u64, state: &edet_state::State) -> Result<PathBuf, StoreError> {
        stage_snapshot_in(&self.dir, height, state)
    }

    /// **Replace a snapshot of shape `from` with `state`, its conversion**
    /// (`engine_malachite::upgrade_home`), keeping the file it replaces as
    /// `snapshot.shape<from>.bin`, byte for byte, for a build of that shape
    /// to start from if the set goes back (`doc/runbook.md`). Nothing here
    /// reads the kept file. The kept copy is renamed into place BEFORE the
    /// converted state is renamed over the snapshot, so at every instant the
    /// snapshot is whole and of one shape, and the original is on disk until
    /// the conversion is; a retry before that rename converts the snapshot
    /// again, and one after it finds it converted (its header names this
    /// build's shape). Then the previous snapshot goes
    /// (`forget_previous_snapshot`). Returns the kept file.
    pub fn write_converted_snapshot(
        &mut self,
        height: u64,
        state: &edet_state::State,
        from: u32,
    ) -> Result<PathBuf, StoreError> {
        let tmp = self.stage_snapshot(height, state)?;
        let latest = self.dir.join(SNAPSHOT);
        let kept = self.dir.join(kept_snapshot_name(from));
        let staged = self.dir.join(format!("{}.tmp", kept_snapshot_name(from)));
        count(Wrote::Snapshot, fs::copy(&latest, &staged)?);
        File::open(&staged)?.sync_all()?;
        fs::rename(&staged, &kept)?;
        fs::rename(&tmp, &latest)?;
        sync_dir(&self.dir)?;
        self.forget_previous_snapshot()?;
        Ok(kept)
    }

    /// **Drop the previous snapshot** (`snapshot.prev.bin`), where a
    /// conversion left it of the shape before: `export-snapshot` would start
    /// from it and replay blocks of the old rules under this build's. With
    /// none, an export waits for a certified block above the converted
    /// snapshot, which says so.
    pub fn forget_previous_snapshot(&mut self) -> Result<(), StoreError> {
        match fs::remove_file(self.dir.join(PREVIOUS_SNAPSHOT)) {
            Ok(()) => sync_dir(&self.dir)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    /// The snapshot and the height it is at, its digest checked, refused
    /// (`StoreError::Shape`) where its header names another shape than this
    /// build's. A file in a format that names no shape is read as this
    /// build's: a build starts, upgrades and exports only a home its stamp
    /// says holds it (`check_protocol_stamp`, `upgrade_home`).
    pub fn read_snapshot(&self) -> Result<Option<(u64, edet_state::State)>, StoreError> {
        read_snapshot_file(&self.dir.join(SNAPSHOT))
    }

    /// **The snapshot's bytes, undecoded**: its height, the shape its header
    /// names (`None` for a format that names none) and the encoded state, the
    /// digest checked. What `upgrade` reads a snapshot of an earlier shape
    /// with (`edet_state::shape::read`).
    pub fn read_snapshot_bytes(&self) -> Result<Option<SnapshotBytes>, StoreError> {
        read_snapshot_bytes_at(&self.dir.join(SNAPSHOT))
    }

    /// **The snapshot the latest replaced** (`write_snapshot`), read and
    /// checked as the latest is; `None` where no snapshot has been replaced
    /// yet. What `export-snapshot` starts from when no certified block stands
    /// above the latest.
    pub fn read_previous_snapshot(&self) -> Result<Option<(u64, edet_state::State)>, StoreError> {
        read_snapshot_file(&self.dir.join(PREVIOUS_SNAPSHOT))
    }

    /// The decided block at `height`, or `None` if the WAL holds no such
    /// height. One seek plus one frame read, via `block_index` (built at
    /// `open`, kept current by `append_block`) — never a full `read_wal`
    /// re-scan (decode every block in the chain, then throw away everything but
    /// one) on EVERY call. That matters because
    /// this is the handler behind `AppMsg::GetDecidedValues`
    /// (`Replica::decided_value_at`), which peer sync requests drive — an
    /// untrusted remote could impose O(chain length) work on a target with
    /// each request. The digest check on the single frame is still done
    /// (`read_frame_at`): it is the store's only corruption detector, and
    /// skipping it here — of all places, on a path fed by network peers —
    /// would be exactly backwards. Below the snapshot it is the ONLY check a
    /// frame body gets (`open` reads headers there), so a frame that rotted
    /// in the margin answers an error here and is never served.
    pub fn find_block(&mut self, height: u64) -> Result<Option<Block>, StoreError> {
        let Some(&offset) = self.block_index.get(&height) else { return Ok(None) };
        let payload = read_frame_at(&self.wal, offset)?;
        Ok(Some(Block::decode(&payload)?))
    }

    /// Append one entry to the commit-certificate journal — the opaque,
    /// caller-encoded bytes of the `CommitCertificate` that decided the block
    /// at `height`. Deliberately opaque (`&[u8]`, not a concrete certificate
    /// type): `store` is part of the crate's default (non-`malachite`)
    /// build, so it must never depend on `malachitebft-core-types`; encoding
    /// a real `CommitCertificate<EdetContext>` into these bytes is
    /// `engine_malachite`'s job (`--features malachite` only). Same manual
    /// frame format as `append_block`
    /// (`[len:u32][sha256:32][payload]`), its own file, held open for the
    /// store's life (`certs`).
    ///
    /// Still NOT atomic with `append_block` — a crash between the two
    /// writes can leave one of the pair without the other. `Replica::
    /// commit_block_with_certificate` orders these calls, both after the
    /// audit, certificate-first so
    /// that the only reachable partial state is an ORPHAN certificate (one
    /// with no matching block), which is harmless: nothing indexes
    /// certificates by looking at blocks, and `decided_value_at` requires
    /// `find_block` to succeed before it even looks at `find_certificate`.
    /// Closing this fully would need a combined WAL frame format that writes
    /// both in one fsync — out of scope for this pass; see the doc comment on
    /// `commit_block_with_certificate` for the reasoning in full.
    pub fn append_certificate(&mut self, height: u64, certificate_bytes: &[u8]) -> Result<(), StoreError> {
        // FIRST certificate per height wins, as `build_cert_index` has it at
        // open: a height certified again after a crash between the two
        // writes keeps the certificate already on disk, so a node answers a
        // peer the same before and after a restart.
        if self.cert_index.contains_key(&height) {
            return Ok(());
        }
        let payload = edet_state::codec::encode(&(height, certificate_bytes))
            .map_err(|e| StoreError::Corrupt(format!("certificate encode: {e}")))?;
        let digest = sha256(&payload);
        let len = payload.len() as u32;
        let certs = self
            .certs
            .as_mut()
            .ok_or_else(|| StoreError::Corrupt("this store was opened to read, not to write".into()))?;
        // Same reasoning as `append_block`: the frame start is the current
        // file length, read from the descriptor, not assumed from a cursor.
        let offset = certs.metadata()?.len();
        certs.write_all(&len.to_le_bytes())?;
        certs.write_all(&digest)?;
        certs.write_all(&payload)?;
        certs.sync_data()?;
        count(Wrote::Certificates, 36 + payload.len() as u64);
        self.cert_index.insert(height, offset);
        Ok(())
    }

    /// Read every `(height, certificate_bytes)` entry recorded by
    /// `append_certificate`, in append (ascending height) order. Tolerates a
    /// torn tail exactly like `read_wal`. A store with no certificate file
    /// reads as an empty `Vec`, not an error.
    pub fn read_certificates(&mut self) -> Result<Vec<(u64, Vec<u8>)>, StoreError> {
        let Some(certs) = self.certs.as_mut() else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for (offset, payload) in FrameReader::new(certs)? {
            let payload = payload?.ok_or_else(|| StoreError::Corrupt(format!("frame at offset {offset}")))?;
            out.push(
                edet_state::codec::decode(&payload)
                    .map_err(|e| StoreError::Corrupt(format!("certificate frame decode: {e}")))?,
            );
        }
        Ok(out)
    }

    /// The commit-certificate bytes recorded for `height`, or `None` if
    /// none were ever appended for it — same fix as `find_block`, via
    /// `cert_index`: one seek, one frame, digest verified, on the descriptor
    /// the store holds.
    pub fn find_certificate(&self, height: u64) -> Result<Option<Vec<u8>>, StoreError> {
        let Some(&offset) = self.cert_index.get(&height) else { return Ok(None) };
        let Some(certs) = self.certs.as_ref() else { return Ok(None) };
        let payload = read_frame_at(certs, offset)?;
        let (_height, certificate_bytes): (u64, Vec<u8>) = edet_state::codec::decode(&payload)
            .map_err(|e| StoreError::Corrupt(format!("certificate frame decode: {e}")))?;
        Ok(Some(certificate_bytes))
    }
}

/// **A store being closed hands over the compaction in flight**, so no copy
/// thread outlives it writing beside the next opener, and the logs on disk
/// end as pruned as the last call asked.
impl Drop for Store {
    fn drop(&mut self) {
        if let Err(e) = self.settle_compaction() {
            say!("store {}: the compaction in flight was not handed over: {e}", self.dir.display());
        }
    }
}

/// **Refuse a store another opener holds, writing nothing**: what a command
/// asks before work that ends in a writable open (`import-snapshot`), so the
/// refusal comes first and names who holds it. Advisory, since the holder may
/// change before the open, which takes the lock and refuses on its own.
pub fn refuse_if_held(dir: &Path) -> Result<(), StoreError> {
    let Ok(lock) = OpenOptions::new().write(true).open(dir.join(LOCK_FILE)) else { return Ok(()) };
    match lock.try_lock() {
        Err(fs::TryLockError::WouldBlock) => Err(StoreError::Busy(dir.to_path_buf())),
        _ => Ok(()),
    }
}

/// **Hold a store's lock without opening the store**: what a writable open
/// takes first, and what a command that writes BESIDE the store holds through
/// its write (`log-aside`, which moves the consensus log aside), so no node
/// starts on the home meanwhile. Refused as `Busy` while another opener holds
/// it; released when the file is dropped.
pub fn hold_lock(dir: &Path) -> Result<File, StoreError> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))?;
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(fs::TryLockError::WouldBlock) => Err(StoreError::Busy(dir.to_path_buf())),
        Err(fs::TryLockError::Error(e)) => Err(StoreError::Io(e)),
    }
}

/// Make a rename durable. `fs::rename` is atomic, but the directory entry it
/// writes reaches disk only when the directory itself is synced, so a crash
/// right after the rename can come back holding the old name.
pub(crate) fn sync_dir(dir: &Path) -> std::io::Result<()> {
    File::open(dir)?.sync_all()
}

/// **Write `state` at `height` as this store's snapshot, in the directory
/// alone** (`Store::write_snapshot`), so a thread holding no store can write it
/// beside the commit (`Replica::snapshot_beside`): staged and synced, the
/// snapshot it replaces kept as the previous one, then renamed into place and
/// the directory synced. Nothing else in a running node writes these files.
pub fn write_snapshot_in(dir: &Path, height: u64, state: &edet_state::State) -> Result<(), StoreError> {
    let tmp = stage_snapshot_in(dir, height, state)?;
    let latest = dir.join(SNAPSHOT);
    if latest.exists() {
        let staged = dir.join("snapshot.prev.tmp");
        let _ = fs::remove_file(&staged);
        if fs::hard_link(&latest, &staged).is_err() {
            count(Wrote::Snapshot, fs::copy(&latest, &staged)?);
            File::open(&staged)?.sync_all()?;
        }
        fs::rename(&staged, dir.join(PREVIOUS_SNAPSHOT))?;
    }
    fs::rename(&tmp, &latest)?;
    sync_dir(dir)?;
    Ok(())
}

/// `state` at `height` in the snapshot format, written to `snapshot.tmp` in
/// `dir` and synced, for a rename to put in place.
fn stage_snapshot_in(dir: &Path, height: u64, state: &edet_state::State) -> Result<PathBuf, StoreError> {
    let payload = edet_state::codec::encode(state).map_err(|e| StoreError::Corrupt(format!("snapshot encode: {e}")))?;
    let shape = edet_state::codec::STATE_SHAPE_STAMP;
    let digest = shaped_snapshot_digest(shape, height, &payload);
    let tmp = dir.join("snapshot.tmp");
    let mut f = File::create(&tmp)?;
    f.write_all(SNAPSHOT_MAGIC)?;
    f.write_all(&shape.to_le_bytes())?;
    f.write_all(&height.to_le_bytes())?;
    f.write_all(&digest)?;
    f.write_all(&payload)?;
    f.sync_data()?;
    count(Wrote::Snapshot, (SNAPSHOT_MAGIC.len() + 4 + 8 + 32 + payload.len()) as u64);
    Ok(tmp)
}
