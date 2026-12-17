//! The write-ahead log's frames: walking them, indexing a log against a snapshot, and
//! repairing its tail.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::block::{sha256, Block};

use super::{sync_dir, StoreError};

/// Walk the manual `[len:u32 LE][sha256:32][payload]` frame format shared by
/// `wal.bin`/`certificates.bin`, verifying each payload's
/// digest as it goes. Returns `(offset, payload)` pairs where `offset` is the
/// byte position of the FRAME START (the `len` field), not the payload — this
/// is exactly what `block_index`/`cert_index` store, since a later seek-and-
/// read (`read_frame_at`) needs to read the header too, not just the payload.
/// `payload` is `None` for a frame whose stored digest does not match its
/// bytes: the frame is structurally intact (its length header still says
/// where the next frame begins, so the walk continues past it) but its
/// contents are not what was written.
///
/// A torn tail (a partial final frame left by a crash mid-append) is
/// tolerated and silently dropped — the frame headers built so far give no
/// way to distinguish "more bytes are coming" from "this is genuinely the
/// last complete frame", so treating an incomplete trailing frame as absent
/// rather than corrupt is the only sound choice.
///
/// What to DO about a failed digest is the caller's decision, and it differs
/// per file — see `judge_wal` (needed vs. already superseded) and
/// `build_cert_index` (provenance only). No caller may ever treat a `None`
/// payload as data: the digest is this store's only defence against silent
/// bit rot, and a corrupted frame must never be replayed or served.
///
/// Over bytes in memory, for the small single-frame file (`read_undecided`);
/// the logs are walked from disk (`FrameReader`, `walk_heads`).
fn walk_frames_raw(bytes: &[u8]) -> Vec<(u64, Option<&[u8]>)> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at + 36 <= bytes.len() {
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4-byte slice")) as usize;
        let start = at + 36;
        if start + len > bytes.len() {
            break; // torn tail
        }
        let digest: [u8; 32] = bytes[at + 4..at + 36].try_into().expect("32-byte slice");
        let payload = &bytes[start..start + len];
        out.push((at as u64, (sha256(payload) == digest).then_some(payload)));
        at = start + len;
    }
    out
}

/// `walk_frames_raw` for the callers that must have every frame or none: the
/// small single-frame files. A failed digest is an error here, not a
/// gap.
pub(super) fn walk_frames(bytes: &[u8]) -> Result<Vec<(u64, &[u8])>, StoreError> {
    walk_frames_raw(bytes)
        .into_iter()
        .map(|(at, payload)| {
            payload
                .map(|p| (at, p))
                .ok_or_else(|| StoreError::Corrupt(format!("frame at offset {at}")))
        })
        .collect()
}

/// The same walk over a log on disk, one frame in memory at a time:
/// `(offset, Some(payload))` for a frame whose digest matches, `None` for one
/// that does not, and the walk ends at a torn tail. The file's length is read
/// once, so a frame appended during the walk is not met half-written.
pub(super) struct FrameReader<'a> {
    reader: std::io::BufReader<&'a File>,
    pub(super) at: u64,
    end: u64,
    done: bool,
}

impl<'a> FrameReader<'a> {
    pub(super) fn new(file: &'a File) -> Result<FrameReader<'a>, StoreError> {
        let end = file.metadata()?.len();
        let mut cursor = file;
        cursor.seek(SeekFrom::Start(0))?;
        Ok(FrameReader { reader: std::io::BufReader::with_capacity(1 << 16, file), at: 0, end, done: false })
    }
}

impl Iterator for FrameReader<'_> {
    type Item = (u64, Result<Option<Vec<u8>>, StoreError>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.done || self.at + 36 > self.end {
            return None;
        }
        let at = self.at;
        let mut header = [0u8; 36];
        if let Err(e) = self.reader.read_exact(&mut header) {
            self.done = true;
            return Some((at, Err(e.into())));
        }
        let len = u64::from(u32::from_le_bytes(header[0..4].try_into().expect("4-byte slice")));
        if at + 36 + len > self.end {
            self.done = true;
            return None; // torn tail
        }
        let mut payload = vec![0u8; len as usize];
        if let Err(e) = self.reader.read_exact(&mut payload) {
            self.done = true;
            return Some((at, Err(e.into())));
        }
        self.at = at + 36 + len;
        Some((at, Ok((sha256(&payload)[..] == header[4..36]).then_some(payload))))
    }
}

/// The height a frame's payload names in its first eight bytes. A block and a
/// certificate entry both begin with their height, a `u64` the consensus
/// encoding writes little-endian at a fixed width (`edet_state::codec`, and
/// `a_frame_names_its_height_in_its_first_eight_bytes`).
pub(super) fn height_prefix(payload: &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(payload.get(..8)?.try_into().ok()?))
}

/// One WAL frame's header, read without its body: where it starts and the
/// height its payload's first eight bytes name (`None` for a body shorter
/// than that).
struct FrameHead {
    at: u64,
    prefix: Option<u64>,
}

/// Every complete frame's header, seeking over the bodies. The buffer is
/// small on purpose: at a full block's 150 KB a frame is one seek and one
/// short read, and at an empty block's hundred bytes a buffer holds dozens.
fn walk_heads(file: &File) -> Result<(Vec<FrameHead>, u64), StoreError> {
    let end = file.metadata()?.len();
    let mut cursor = file;
    cursor.seek(SeekFrom::Start(0))?;
    let mut reader = std::io::BufReader::with_capacity(8 << 10, file);
    let mut heads = Vec::new();
    let mut at = 0u64;
    while at + 36 <= end {
        let mut header = [0u8; 36];
        reader.read_exact(&mut header)?;
        let len = u64::from(u32::from_le_bytes(header[0..4].try_into().expect("4-byte slice")));
        if at + 36 + len > end {
            break; // torn tail
        }
        let prefix = if len >= 8 {
            let mut height = [0u8; 8];
            reader.read_exact(&mut height)?;
            reader.seek_relative((len - 8) as i64)?;
            Some(u64::from_le_bytes(height))
        } else {
            reader.seek_relative(len as i64)?;
            None
        };
        heads.push(FrameHead { at, prefix });
        at += 36 + len;
    }
    Ok((heads, at))
}

/// A WAL frame's offset and the height its body names, `None` where the body
/// is unreadable.
type WalFrames = Vec<(u64, Option<u64>)>;

/// **Each WAL frame's height, reading a body only where it must**: `(offset,
/// Some(height))` for a frame taken as readable, `None` for one that is not.
///
/// A body is read whole — digest checked and decoded, as replay will — where
/// the replay that follows needs it (a height above the snapshot), where the
/// header cannot say (a body under eight bytes), and where the height its
/// first eight bytes name does not sit between its neighbours' (one apart,
/// since heights are appended strictly ascending), which is what a rotted
/// prefix and a desynchronised walk look like. Every other frame is in the
/// margin below the snapshot, kept to serve peers and never replayed, and is
/// taken at its header's word: `find_block` checks its digest when a peer
/// asks for it, and a frame that fails there is not served.
///
/// So a store opens at the cost of its headers and of the frames above its
/// snapshot, and a margin of gigabytes is not read at every start.
pub(super) fn index_wal(wal: &mut File, snapshot_height: u64) -> Result<(WalFrames, u64), StoreError> {
    let (heads, whole) = walk_heads(wal)?;
    let mut frames = Vec::with_capacity(heads.len());
    for (i, head) in heads.iter().enumerate() {
        let trusted = match head.prefix {
            Some(p) if p <= snapshot_height => {
                let prev = i == 0 || heads[i - 1].prefix == p.checked_sub(1);
                let next = i + 1 == heads.len() || heads[i + 1].prefix == p.checked_add(1);
                prev && next
            }
            _ => false,
        };
        let height = if trusted {
            head.prefix
        } else {
            match read_frame_at(wal, head.at) {
                Ok(payload) => Block::decode(&payload).ok().map(|b| b.height),
                Err(StoreError::Corrupt(_)) => None,
                Err(e) => return Err(e),
            }
        };
        frames.push((head.at, height));
    }
    Ok((frames, whole))
}

/// Build the WAL's height->offset index, deciding per unreadable frame
/// whether it is archived, or damage the caller must roll back to.
///
/// Refusing the store entirely — permanently — over one flipped bit anywhere
/// in the WAL, which holds a pruning margin of heights below the last
/// snapshot, is wrong in two ways, and they need different answers.
///
/// **A frame the replay would have skipped anyway.** A snapshot already
/// covers its height, so nothing reads it. A node dying over a block nobody
/// was going to read is an availability defect and nothing else; these are
/// dropped from the index and reported (`degraded`).
///
/// **A frame that is still needed.** This is the case that would brick the
/// node for good, and refusing is the wrong half of the right instinct.
/// Refusing to SERVE a corrupt frame is correct and stays. Refusing to START
/// is not: a WAL is a replayable log, not the authority, so the cure is to
/// roll back to the last good frame and let sync bring the rest. The caller
/// does that (`quarantine_tail`), keeping the original file.
///
/// The tolerance is the same one the torn tail already gets, extended by one
/// condition rather than by a separate repair mode: a frame may be dropped
/// only if it is provably not needed. Heights are appended in strictly
/// ascending order (`commit_block_unchecked` accepts nothing but
/// `height + 1`), so the first READABLE frame after an unreadable one bounds
/// the unreadable one's height from above: it is at most `h - 1`. If even
/// that bound is at or below the snapshot height, replay would skip it and
/// dropping it changes nothing. Everything else — including an unreadable
/// frame with no readable frame after it, where there is no bound at all —
/// still refuses the store, because a WAL that quietly lost a height this
/// node has to replay would resume the ledger from a state no other node
/// holds.
///
/// "Unreadable" covers both a failed digest and a payload that will not
/// decode into a `Block`: neither can be indexed, replayed or served, and
/// the caller's question is the same for both.
/// What `judge_wal` could not index. Distinguished from `StoreError` because
/// the caller's response is not "fail" but "roll back to here".
pub(super) enum WalDamage {
    /// The frame at this offset is unreadable and still needed. Everything
    /// from here on is unusable, whether or not it is itself intact.
    Unrecoverable { at: u64 },
}

impl std::fmt::Display for WalDamage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WalDamage::Unrecoverable { at } => write!(f, "unrecoverable WAL frame at offset {at}"),
        }
    }
}

/// **The torn tails an earlier open kept beside the logs** (`cut_torn_tail`),
/// named with their bytes at every writable open, since the cut is said once
/// and the files are never removed by the node: they are the evidence of what
/// the disk did, the operator's to read and then delete.
pub(super) fn kept_tails_line(dir: &Path) -> Option<String> {
    let mut kept: Vec<(String, u64)> = fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.contains(".torn-at-").then(|| (name, e.metadata().map_or(0, |m| m.len())))
        })
        .collect();
    if kept.is_empty() {
        return None;
    }
    kept.sort();
    let bytes: u64 = kept.iter().map(|(_, len)| len).sum();
    let names: Vec<&str> = kept.iter().map(|(name, _)| name.as_str()).collect();
    Some(format!(
        "store {}: {} torn tail(s) an earlier open cut off its logs are kept beside them, {bytes} bytes ({}): what \
         a full disk or a kill left of an append, evidence of the disk; read them and remove them (doc/runbook.md, \
         section 5)",
        dir.display(),
        kept.len(),
        names.join(", ")
    ))
}

/// **Cut a torn final frame off a log a writer opens**, so the next append
/// lands on a frame boundary. A full disk or a kill during an append leaves a
/// partial frame at the end (`walk_heads`, `FrameReader` stop there and index
/// nothing of it); appended after, its header would claim the bytes of the
/// frames that follow and every frame from the tear on would read as one
/// damaged frame at the next open. `whole` is where the last whole frame ends.
/// The bytes cut are kept beside the log (`<name>.torn-at-<offset>`) and
/// synced first, so nothing is destroyed; a log that ends on a frame boundary
/// is not touched, and a reader beside a running node never calls this.
pub(super) fn cut_torn_tail(dir: &Path, name: &str, log: &mut File, whole: u64) -> Result<(), StoreError> {
    let end = log.metadata()?.len();
    if whole >= end {
        return Ok(());
    }
    let kept = dir.join(format!("{name}.torn-at-{whole}"));
    {
        // Streamed: a length header rotted mid-log makes every later frame
        // look torn, and the tail is then the rest of a file of gigabytes.
        let mut reading = &*log;
        reading.seek(SeekFrom::Start(whole))?;
        let mut copy = File::create(&kept)?;
        let copied = std::io::copy(&mut reading.take(end - whole), &mut copy)?;
        if copied != end - whole {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                format!("{name} shrank while its tail was kept"),
            )
            .into());
        }
        copy.sync_all()?;
    }
    sync_dir(dir)?;
    log.set_len(whole)?;
    log.sync_all()?;
    say!(
        "store {}: {name} ended in {} bytes of a frame that was never completed (a full disk or a kill during an \
         append). Cut at offset {whole}; the bytes are kept at {}.",
        dir.display(),
        end - whole,
        kept.display()
    );
    Ok(())
}

/// Copy the WAL aside, then truncate it at `at`.
///
/// **Nothing is deleted.** The whole file is copied to
/// `wal.corrupt-at-<offset>.bin` first, so an operator can still examine the
/// damage — and, if the lost heights exist nowhere else, recover them by hand.
/// That matters because the safety of this whole operation rests on the blocks
/// being re-fetchable: on a chain with peers they are, since consensus decided
/// them and any node holding them can serve them back; on a chain with none,
/// they are not, and a store that had silently deleted them would have turned
/// bit rot into data loss.
///
/// Truncation is the right shape rather than a repair, because a WAL is a
/// replayable log and not the authority. Losing the tail costs this node its
/// place in the chain, which sync restores. Losing a frame in the MIDDLE would
/// cost it a height nobody else could tell it about — which is why `judge_wal`
/// truncates from the first unrecoverable frame ONWARD rather than skipping it
/// and keeping what follows. A WAL that quietly lost one height would resume
/// the ledger from a state no other node holds, and that is a safety fault
/// where this is only an availability one.
pub(super) fn quarantine_tail(dir: &Path, wal: &mut File, at: u64) -> Result<(), StoreError> {
    let copy = dir.join(format!("wal.corrupt-at-{at}.bin"));
    fs::copy(dir.join("wal.bin"), &copy)?;
    wal.set_len(at)?;
    wal.sync_all()?;
    say!(
        "store {}: the WAL frame at offset {at} is unreadable and still needed. Rolled the WAL back to that \
         point and kept the original at {} — this node resumes at the last good height and re-syncs the rest \
         from its peers. If this chain has no peers holding those heights, they exist only in that copy.",
        dir.display(),
        copy.display()
    );
    Ok(())
}

pub(super) fn judge_wal(
    frames: &[(u64, Option<u64>)],
    snapshot_height: u64,
) -> Result<(BTreeMap<u64, u64>, std::collections::BTreeSet<u64>), WalDamage> {
    let mut degraded = std::collections::BTreeSet::new();
    let mut earliest_damage: Option<u64> = None;
    let mut next_readable_height: Option<u64> = None;
    for (at, height) in frames.iter().rev() {
        match height {
            Some(h) => next_readable_height = Some(*h),
            None => match next_readable_height {
                Some(h) if h.saturating_sub(1) <= snapshot_height => {
                    degraded.insert(*at);
                }
                // Unreadable and needed. The walk runs in REVERSE, so this
                // is not necessarily the first such frame — `earliest_damage`
                // keeps the lowest offset seen, which is where the truncation
                // has to start.
                _ => earliest_damage = Some(earliest_damage.map_or(*at, |e: u64| e.min(*at))),
            },
        }
    }

    if let Some(at) = earliest_damage {
        return Err(WalDamage::Unrecoverable { at });
    }

    // First frame per height wins — the same rule `append_block` follows, and
    // the one `Replica::open`'s replay reads through (`replay_above` walks the
    // index). See `append_block`.
    let mut index = BTreeMap::new();
    for &(at, height) in frames {
        if let Some(h) = height {
            index.entry(h).or_insert(at);
        }
    }
    Ok((index, degraded))
}

/// Seek `file` to `offset` (a frame START, as recorded in `block_index`/
/// `cert_index`) and read exactly that one frame's payload, verifying its
/// digest. The point: `find_block`/`find_certificate` touch the
/// underlying file once per call — one seek, one bounded read — never the
/// whole store.
pub(super) fn read_frame_at(file: &File, offset: u64) -> Result<Vec<u8>, StoreError> {
    // Bound the allocation against the file's actual size BEFORE trusting
    // the on-disk `len` field enough to allocate it: the index that gave us
    // `offset` was built from a digest-verified frame at open/append time,
    // but the header could still bit-rot on disk afterwards, and a header
    // that claims a huge `len` must not turn into a huge allocation attempt
    // on a file that plainly isn't that big.
    let file_len = file.metadata()?.len();
    let mut file = file;
    file.seek(SeekFrom::Start(offset))?;
    let mut header = [0u8; 36];
    file.read_exact(&mut header)?;
    let len = u32::from_le_bytes(header[0..4].try_into().expect("4-byte slice"));
    let digest: [u8; 32] = header[4..36].try_into().expect("32-byte slice");
    if offset + 36 + len as u64 > file_len {
        return Err(StoreError::Corrupt(format!("frame at offset {offset} claims a length past end of file")));
    }
    let mut payload = vec![0u8; len as usize];
    file.read_exact(&mut payload)?;
    if sha256(&payload) != digest {
        return Err(StoreError::Corrupt(format!("frame at offset {offset}")));
    }
    Ok(payload)
}
