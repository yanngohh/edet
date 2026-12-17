//! The snapshot files: their magics, digests and names, and the readers that parse one.

#[cfg(test)]
use std::fs;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::block::sha256;

use super::StoreError;

/// **The first bytes of a snapshot that names its state's shape**
/// (`write_snapshot`): the shape stamp, the height and the digest of the
/// three, so no reader decodes one shape's bytes as another's (they decode
/// without an error and mean something else). What every snapshot is
/// written as.
pub(super) const SNAPSHOT_MAGIC: &[u8; 8] = b"EDETSNP3";

/// The first bytes of a snapshot whose digest covers its height and that
/// names no shape: the format before the shape was named, read as the shape
/// its home's stamp names (`check_protocol_stamp` asked it first). A file
/// with neither magic is the format before the height was covered, read the
/// same way.
const SNAPSHOT_MAGIC_UNSHAPED: &[u8; 8] = b"EDETSNP2";

/// The latest snapshot: what a start, `upgrade` and `import-snapshot` read.
pub(super) const SNAPSHOT: &str = "snapshot.bin";

/// **The snapshot the latest replaced**, one and no more (`write_snapshot`).
/// Read by `export-snapshot` alone, where no certified block stands above the
/// latest: a chain that stopped at a snapshot's height.
pub(super) const PREVIOUS_SNAPSHOT: &str = "snapshot.prev.bin";

/// The digest a snapshot carries: SHA-256 over its height and its state.
fn snapshot_digest(height: u64, payload: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(height.to_le_bytes());
    h.update(payload);
    h.finalize().into()
}

/// The digest of a snapshot that names its shape: the shape, the height and
/// the state together.
pub(super) fn shaped_snapshot_digest(shape: u32, height: u64, payload: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(shape.to_le_bytes());
    h.update(height.to_le_bytes());
    h.update(payload);
    h.finalize().into()
}

/// The file a conversion keeps the snapshot of `shape` in
/// (`Store::write_converted_snapshot`).
pub fn kept_snapshot_name(shape: u32) -> String {
    format!("snapshot.shape{shape}.bin")
}

/// **A snapshot in the format that names no shape**, as a build before the
/// shape was named wrote it: how a probe writes a home of an earlier shape.
#[cfg(test)]
pub(crate) fn write_unshaped_snapshot(dir: &Path, name: &str, height: u64, payload: &[u8]) {
    let bytes =
        [&SNAPSHOT_MAGIC_UNSHAPED[..], &height.to_le_bytes(), &snapshot_digest(height, payload), payload].concat();
    fs::write(dir.join(name), bytes).expect("an unshaped snapshot");
}

/// A snapshot read off its file and not decoded (`Store::read_snapshot_bytes`).
pub struct SnapshotBytes {
    pub height: u64,
    /// The shape stamp its header names; `None` for a format that names none.
    pub shape: Option<u32>,
    /// The state, in the consensus encoding of that shape.
    pub payload: Vec<u8>,
}

/// A snapshot file and the height it is at, its digest checked (`Store::read_snapshot`
/// says which formats read); `None` where there is no such file.
pub(super) fn read_snapshot_file(path: &Path) -> Result<Option<(u64, edet_state::State)>, StoreError> {
    let Some(snapshot) = read_snapshot_bytes_at(path)? else { return Ok(None) };
    if let Some(shape) = snapshot.shape.filter(|s| *s != edet_state::codec::STATE_SHAPE_STAMP) {
        return Err(StoreError::Shape(shape));
    }
    let state = edet_state::codec::decode(&snapshot.payload)
        .map_err(|e| StoreError::Corrupt(format!("snapshot decode: {e}")))?;
    Ok(Some((snapshot.height, state)))
}

/// A snapshot file read and parsed (`parse_snapshot_bytes`); `None` where
/// there is no such file.
pub(super) fn read_snapshot_bytes_at(path: &Path) -> Result<Option<SnapshotBytes>, StoreError> {
    if !path.exists() {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    File::open(path)?.read_to_end(&mut bytes)?;
    parse_snapshot_bytes(&bytes).map(Some)
}

/// A snapshot's header and payload, its digest checked, in any of the three
/// formats: `SNAPSHOT_MAGIC` (the shape, the height, their digest with the
/// state's), `SNAPSHOT_MAGIC_UNSHAPED` (the height and its digest with the
/// state's), neither (the height and the state's digest alone). The state is
/// left encoded.
pub(crate) fn parse_snapshot_bytes(bytes: &[u8]) -> Result<SnapshotBytes, StoreError> {
    let (shape, at) = if bytes.starts_with(SNAPSHOT_MAGIC) {
        let tag = bytes.get(8..12).ok_or_else(|| StoreError::Corrupt("snapshot header".into()))?;
        (Some(u32::from_le_bytes(tag.try_into().map_err(|_| StoreError::Corrupt("snapshot shape".into()))?)), 12)
    } else if bytes.starts_with(SNAPSHOT_MAGIC_UNSHAPED) {
        (None, 8)
    } else {
        (None, 0)
    };
    if bytes.len() < at + 40 {
        return Err(StoreError::Corrupt("snapshot header".into()));
    }
    let height = u64::from_le_bytes(
        bytes[at..at + 8]
            .try_into()
            .map_err(|_| StoreError::Corrupt("snapshot height".into()))?,
    );
    let digest: [u8; 32] = bytes[at + 8..at + 40]
        .try_into()
        .map_err(|_| StoreError::Corrupt("snapshot digest".into()))?;
    let payload = &bytes[at + 40..];
    let expected = match (shape, at) {
        (Some(shape), _) => shaped_snapshot_digest(shape, height, payload),
        (None, 8) => snapshot_digest(height, payload),
        _ => sha256(payload),
    };
    if expected != digest {
        return Err(StoreError::Corrupt("snapshot digest mismatch".into()));
    }
    Ok(SnapshotBytes { height, shape, payload: payload.to_vec() })
}

/// The height in `snapshot.bin`'s header, read without deserializing the
/// state behind it or checking its digest. Deliberately the SAME field
/// `read_snapshot` will hand `Replica::open` moments later, so "this WAL frame
/// is below the snapshot height" always means exactly "the replay that
/// follows will skip it"; a height that rotted fails that read's digest and
/// refuses the open. `None` for a data dir with no snapshot, which `index_wal`
/// reads as height 0: nothing is superseded yet, so nothing may be degraded.
pub(super) fn snapshot_height(dir: &Path) -> Option<u64> {
    let mut header = [0u8; 20];
    let mut file = File::open(dir.join(SNAPSHOT)).ok()?;
    file.read_exact(&mut header[..8]).ok()?;
    let at = match &header[..8] {
        m if m == SNAPSHOT_MAGIC => 12,
        m if m == SNAPSHOT_MAGIC_UNSHAPED => 8,
        _ => return Some(u64::from_le_bytes(header[..8].try_into().ok()?)),
    };
    file.read_exact(&mut header[8..at + 8]).ok()?;
    Some(u64::from_le_bytes(header[at..at + 8].try_into().ok()?))
}
