//! Snapshot export and import, and the upgrade of a halted home to this build's state
//! shape.

use malachitebft_core_types::ThresholdParams;
use malachitebft_signing::VerifierExt;
use serde::{Deserialize, Serialize};

use crate::block::Block;
use crate::engine_context::{EdetContext, EdetSigningProvider, EdetValidatorSet, EdetValue};
use crate::replica::Replica;

use super::certificate::{decode_commit_certificate, panic_message};

// ---------------------------------------------------------------------------
// Snapshot export and import — the way back for a node below every peer's
// history floor
// ---------------------------------------------------------------------------

/// What one node hands another when the WAL cannot bridge the gap, and what a
/// recovered chain is founded from (`recovery`).
///
/// A node down longer than the shortest peer's `prune_margin_blocks` is below
/// every peer's floor: nobody holds the blocks it needs and value sync has
/// nothing to serve. The way back is an operator carrying a state, and this is
/// the file — a snapshot, plus exactly what makes it checkable: every block
/// above it the exporting store holds with its commit certificate. The block
/// at `height + 1` claims as its `app_hash` the commitment of the snapshot,
/// which is how a certificate over a BLOCK certifies a STATE, and each block
/// after it extends the certified state by one height, so the file certifies
/// the state after its last block (`certified_state`). Exported from a home
/// that holds a halted chain's last block, that is the last state its set
/// certified, the one a recovery copies; that it IS the last is what the
/// members compare before they sign (`attest::recovery_digest`'s height and
/// app hash), since a store that stopped short certifies an earlier one as
/// well.
///
/// **The state and the blocks are opaque bytes**, so the envelope decodes
/// under any protocol and `protocol` is read before anything whose shape a
/// protocol decides. A bundle written under another protocol than this
/// build's is refused by name. A bundle is converted by nothing: a change of
/// the state's shape is crossed by `upgrade` at a halt (`edet_state::shape`),
/// and a chain re-founded from a bundle crosses to a later build that way.
/// There is no reading of any earlier shape of this file: an operator exports
/// and imports in one sitting, with one build.
///
/// **What the node checks is that this is a CERTIFIED, invariant-satisfying
/// state of this chain.** Trust in the file's source stays the operator's: a
/// state names its own validator set, so a fabricated chain would carry a
/// fabricated set that signed it perfectly. What cannot be fabricated is
/// agreement with the genesis this node already holds, which is where the
/// import starts.
#[derive(Serialize, Deserialize)]
pub struct SnapshotBundle {
    /// The protocol the exporting home's blocks were written under
    /// (`codec::PROTOCOL_VERSION`, the home's stamp).
    pub protocol: u32,
    pub chain_id: String,
    /// The height the snapshot state is AT.
    pub height: u64,
    /// **The exporting home's head**: the highest height its store held when
    /// it wrote the file, the latest snapshot's among them. The file certifies
    /// `height + blocks.len()`; a head above that is a state the exporter had
    /// moved past, which `genesis recover` prints beside the height it
    /// copies.
    pub head: u64,
    /// The state, in the consensus encoding of `protocol`.
    pub state: Vec<u8>,
    /// Every block above `height` the exporting store held with its
    /// certificate, contiguous from `height + 1`: the block's
    /// `Block::encode()` bytes and the certificate's
    /// (`encode_commit_certificate`).
    pub blocks: Vec<(Vec<u8>, Vec<u8>)>,
}

impl SnapshotBundle {
    /// The envelope off its bytes. **The protocol is read first**, from the
    /// envelope's leading field, and a file written under another protocol
    /// than this build's is refused by name before the rest is read: the
    /// envelope's own fields are shaped by the protocol, so a file of an
    /// earlier shape would otherwise end as a decode error that names
    /// nothing. Nothing else a protocol decides is read here.
    pub fn decode(bytes: &[u8]) -> eyre::Result<SnapshotBundle> {
        let written: u32 = edet_state::codec::decode(bytes).map_err(|e| eyre::eyre!("not a snapshot bundle: {e}"))?;
        refuse_other_protocol(written)?;
        edet_state::codec::decode(bytes).map_err(|e| eyre::eyre!("not a snapshot bundle: {e}"))
    }

    /// The envelope's bytes, as `export-snapshot` writes them.
    pub fn encode(&self) -> eyre::Result<Vec<u8>> {
        edet_state::codec::encode(self).map_err(|e| eyre::eyre!("encoding the bundle: {e}"))
    }
}

/// A bundle written under another protocol than this build's, refused by name.
/// A bundle is converted by nothing: read it with a build of the protocol it
/// names.
fn refuse_other_protocol(written: u32) -> eyre::Result<()> {
    let speaks = edet_state::codec::PROTOCOL_VERSION;
    if written != speaks {
        eyre::bail!(
            "the bundle was written under protocol {written}, this build speaks {speaks}, and no conversion from \
             {written} exists: read it with a build of protocol {written}"
        );
    }
    Ok(())
}

/// **The state a bundle certifies**, and where it stands: the state after the
/// bundle's last block, its height, its commitment (`/head`'s `app_hash` on a
/// node at that height, which no block claims yet), the time of that block
/// and its calendar day. On a halted chain that day is the halt's, the floor a
/// recovery is dated from.
pub struct Certified {
    pub height: u64,
    pub state: edet_state::State,
    pub app_hash: [u8; 32],
    pub halt_day: u64,
    pub last_time_secs: u64,
}

/// **Replay a bundle to the state it certifies, or say why it certifies
/// nothing.**
///
/// The protocol first, by name, before any byte a protocol shapes is read;
/// then the snapshot decoded and audited whole, as a node audits the snapshot
/// it starts from (`Replica::open`: the commit's audit on a cold cache, which
/// computes a cut only where a hold is not a flow); then each block in turn on an in-memory replica standing at
/// the snapshot (`Replica::at`): the next height, a certificate deciding that
/// block's value at that height, more than two thirds of the set the state
/// below it names having signed it (the set that decides the height,
/// `next_validator_set`), and then the commit a certified block takes
/// (`Replica::commit_block`: its transactions' signatures against the state's
/// chain id, its time against the last, its `app_hash` against the state
/// below it, validity, apply, audit). The first block's `app_hash` is what
/// ties the snapshot to its certificate, so a state altered by one byte is
/// refused there. A transition that panics is a refusal too, as on a
/// certified block (`commit_certified`).
pub fn certified_state(bundle: &SnapshotBundle) -> eyre::Result<Certified> {
    refuse_other_protocol(bundle.protocol)?;
    let mut state: edet_state::State =
        edet_state::codec::decode(&bundle.state).map_err(|e| eyre::eyre!("the snapshot state does not decode: {e}"))?;
    if state.chain_id != bundle.chain_id {
        eyre::bail!("the bundle names chain \"{}\" and its state names chain \"{}\"", bundle.chain_id, state.chain_id);
    }
    edet_state::invariants::audit_with_cache(&mut state, &mut edet_state::invariants::AuditCache::default())
        .map_err(|v| eyre::eyre!("the snapshot state violates invariant {}: it is not a legal state", v.0))?;
    if bundle.blocks.is_empty() {
        eyre::bail!(
            "the bundle carries no block above its snapshot at height {}: a snapshot is certified by the block above \
             it",
            bundle.height
        );
    }
    let mut replica = Replica::at(state, bundle.height);
    // A verifier needs no key of its own: `verify_commit_certificate` checks
    // signatures against the validator set's public keys, and the provider's
    // own key signs nothing here. The chain id is the state's, which every
    // vote's bytes bind.
    let verifier =
        EdetSigningProvider::new(ed25519_dalek::SigningKey::from_bytes(&[0u8; 32]), replica.state.chain_id.clone());
    for (block_bytes, certificate_bytes) in &bundle.blocks {
        let next = replica.height + 1;
        let block =
            Block::decode(block_bytes).map_err(|e| eyre::eyre!("the block for height {next} does not decode: {e}"))?;
        if block.height != next {
            eyre::bail!("the bundle carries a block at height {} where height {next} comes next", block.height);
        }
        if block.encode().ok().as_deref() != Some(block_bytes.as_slice()) {
            eyre::bail!("the bytes carried for height {next} are not that block's encoding");
        }
        let certificate = decode_commit_certificate(certificate_bytes)
            .map_err(|e| eyre::eyre!("the commit certificate for height {next} does not decode: {e}"))?;
        let value = EdetValue::from_block(block.clone())
            .map_err(|e| eyre::eyre!("the block at height {next} does not encode: {e}"))?;
        if certificate.height.as_u64() != next || certificate.value_id != value.id {
            eyre::bail!("the certificate carried for height {next} decides another value than the block beside it");
        }
        let set = EdetValidatorSet::from_state(&replica.state)
            .map_err(|e| eyre::eyre!("the state below height {next} names a validator set that will not build: {e}"))?;
        futures::executor::block_on(verifier.verify_commit_certificate(
            &EdetContext::default(),
            &certificate,
            &set,
            ThresholdParams::default(),
        ))
        .map_err(|e| {
            eyre::eyre!(
                "the certificate for height {next} does not verify against the validator set the state below it \
                 names: {e:?}"
            )
        })?;
        let committed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| replica.commit_block(&block)));
        match committed {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                eyre::bail!("the block certified at height {next} does not commit on the state below it: {e}")
            }
            Err(payload) => {
                eyre::bail!(
                    "applying the block certified at height {next} panicked ({})",
                    panic_message(payload.as_ref())
                )
            }
        }
    }
    let app_hash = replica.app_hash();
    Ok(Certified {
        height: replica.height,
        halt_day: edet_kernel::constants::epoch_at(replica.last_time_secs),
        last_time_secs: replica.last_time_secs,
        app_hash,
        state: std::mem::take(&mut replica.state),
    })
}

/// Every height above `height` the store holds a block AND a certificate for,
/// up to the first it does not.
fn certified_above(store: &mut crate::store::Store, height: u64) -> eyre::Result<Vec<(Block, Vec<u8>)>> {
    let mut blocks = Vec::new();
    for h in height + 1.. {
        let Some(block) = store.find_block(h)? else { break };
        let Some(certificate) = store.find_certificate(h)? else { break };
        blocks.push((block, certificate));
    }
    Ok(blocks)
}

/// Write this node's latest snapshot, with every block and certificate above
/// it the store holds, to `out`. Returns the height of the snapshot the file
/// starts from and the height of the last block carried, the height the file
/// certifies.
///
/// **Where no certified block stands above the latest snapshot, the file
/// starts from the one it replaced** (`Store::read_previous_snapshot`): a
/// chain that stopped at a snapshot's height commits no block above it, and
/// a snapshot is certified only by the block above it. The prune floor keeps
/// every block above the previous snapshot, so the file carries the interval
/// up to the top, the latest snapshot's height among it, and certifies the same
/// state. Refused only when neither has a certified block above it reaching
/// the latest's height, and the refusal says which.
pub fn export_snapshot(home_dir: &std::path::Path, out: &std::path::Path) -> eyre::Result<(u64, u64)> {
    // The bundle says which protocol its blocks mean, and a store is read as
    // the protocol its home is stamped with: this build reads only a home of
    // its own, as a start does (`check_protocol_stamp`).
    let speaks = edet_state::codec::PROTOCOL_VERSION;
    match crate::engine_node::read_protocol_stamp(home_dir)? {
        Some(v) if v == speaks => {}
        Some(v) => eyre::bail!(
            "this home's blocks were written under protocol {v} and this build speaks protocol {speaks}: export it \
             with a build of protocol {v}, so the bundle says what its blocks mean"
        ),
        None => eyre::bail!(
            "this home carries no protocol stamp, so the rules its blocks were written under are not on record: \
             this build speaks protocol {speaks}, and a bundle names the protocol its blocks mean"
        ),
    }
    // Read-only: the export runs beside the node that owns this store, which
    // may be appending, snapshotting and compacting while it reads. Every
    // file it reads is replaced by a rename or only appended to, so what it
    // opened stays whole; it writes, creates and truncates nothing there.
    let mut store = crate::store::Store::open_read_only(home_dir.join("edet-store"))?;
    let (latest, latest_state) = store
        .read_snapshot()?
        .ok_or_else(|| eyre::eyre!("this home holds no snapshot yet — a node writes one every snapshot interval"))?;
    let above = certified_above(&mut store, latest)?;
    let (height, state, blocks) = if !above.is_empty() {
        (latest, latest_state, above)
    } else {
        let previous = store
            .read_previous_snapshot()
            .map_err(|e| eyre::eyre!("the snapshot this home kept before the latest does not read: {e}"))?;
        let Some((earlier, earlier_state)) = previous.filter(|(h, _)| *h < latest) else {
            eyre::bail!(
                "the snapshot is at height {latest}, this store holds no certified block above it and keeps no \
                 earlier snapshot: a snapshot is certified by the block above it, so wait one block (a chain that \
                 stopped at the height of its first snapshot cannot be exported from this home)"
            );
        };
        let blocks = certified_above(&mut store, earlier)?;
        let reached = earlier + blocks.len() as u64;
        if reached < latest {
            eyre::bail!(
                "the snapshot is at height {latest} and this store holds no certified block above it, and the one \
                 before it, at height {earlier}, is certified only to height {reached}: this store lacks the block \
                 or the certificate at height {}",
                reached + 1
            );
        }
        (earlier, earlier_state, blocks)
    };
    // The NEXT block is what ties a certificate to this state: block H+1
    // claims as its `app_hash` the commitment of the state after H, which is
    // exactly what the snapshot holds.
    let next_block = &blocks[0].0;
    let app_hash = crate::block::state_hash(&state)?;
    if next_block.app_hash != app_hash {
        eyre::bail!(
            "this node's own store disagrees with itself: block {} claims app hash {} and the snapshot at {height} \
             commits to {}",
            height + 1,
            crate::block::hex32(&next_block.app_hash),
            crate::block::hex32(&app_hash)
        );
    }
    let top = height + blocks.len() as u64;
    let head = store.max_block_height().unwrap_or(0).max(latest).max(top);
    let bundle = SnapshotBundle {
        protocol: speaks,
        chain_id: state.chain_id.clone(),
        height,
        head,
        state: edet_state::codec::encode(&state).map_err(|e| eyre::eyre!("encoding the snapshot state: {e}"))?,
        blocks: blocks
            .into_iter()
            .map(|(block, certificate)| Ok((block.encode()?, certificate)))
            .collect::<Result<_, crate::block::CodecError>>()?,
    };
    std::fs::write(out, bundle.encode()?)?;
    Ok((height, top))
}

/// Install the state `from` certifies as this home's snapshot, after checking
/// everything a node can check about it.
///
/// The first refusal is the one that makes the rest mean anything: the state
/// has to be a state of THIS chain, by the genesis this home already holds.
/// Then the bundle has to certify it (`certified_state`: the protocol, the
/// audit, every block's certificate against the set the state below it names,
/// every block committed on it), and the salt must be this genesis's. A home
/// already at or past the height it certifies is refused outright —
/// importing into it could only ever rewind it. Returns that height.
pub fn import_snapshot(home_dir: &std::path::Path, from: &std::path::Path) -> eyre::Result<u64> {
    // A home a running node holds is refused first, by name, before the file
    // is read; the open that writes takes the lock itself and refuses too.
    crate::store::refuse_if_held(&home_dir.join("edet-store"))?;
    let app = crate::engine_node::EdetApp::at(home_dir.to_path_buf(), None);
    let genesis = { app.load_genesis()? };
    let expected = crate::engine_node::genesis_state(&genesis)?;

    let bundle = SnapshotBundle::decode(&std::fs::read(from)?).map_err(|e| eyre::eyre!("{}: {e}", from.display()))?;
    if bundle.chain_id != expected.chain_id {
        eyre::bail!(
            "that snapshot is for chain \"{}\" and this home is chain \"{}\"",
            bundle.chain_id,
            expected.chain_id
        );
    }
    let certified = certified_state(&bundle)?;
    let state = certified.state;
    if state.chain_id != expected.chain_id {
        eyre::bail!("the snapshot state names chain \"{}\"", state.chain_id);
    }
    if state.root_salt != expected.root_salt {
        eyre::bail!(
            "the snapshot state carries root salt {} and this home's genesis says {} — every validator must hold \
             the same value or they compute different roots",
            crate::block::hex32(&state.root_salt),
            crate::block::hex32(&expected.root_salt)
        );
    }
    // **The sets that signed are the sets the imported state names**, the one
    // live at each height a certificate decides. Where they differ from the
    // genesis set, that verification is a statement about the file's own
    // internal consistency and not about the chain — so say so, rather than
    // let the word "verified" carry more than it holds.
    if state.validators != expected.validators {
        say!(
            "note: this chain's validator set has changed since genesis, so the certificates in this file verified \
             against the sets the file's own state names. Vouch for where this file came from."
        );
    }

    let mut store = crate::store::Store::open(home_dir.join("edet-store"))?;
    if let Some((have, _)) = store.read_snapshot()? {
        if have >= certified.height {
            eyre::bail!(
                "this home already holds a snapshot at height {have}; importing {} would rewind it",
                certified.height
            );
        }
    }
    if let Some(top) = store.max_block_height() {
        if top >= certified.height {
            eyre::bail!("this home has already committed height {top}; importing {} would rewind it", certified.height);
        }
    }
    store.write_snapshot(certified.height, &state)?;
    // The state decoded under this build's encoding and passed its audit, so
    // the home now holds what this build speaks.
    crate::engine_node::write_protocol_stamp(home_dir)?;
    Ok(certified.height)
}

/// What `upgrade` did to a home (`upgrade_home`).
#[derive(Debug)]
pub struct Upgraded {
    /// The height the home stands at.
    pub height: u64,
    /// The protocol it is stamped with now, this build's.
    pub protocol: u32,
    /// Blocks above the last snapshot replayed under this build's rules.
    pub replayed: u64,
    /// **The commitment of the state at `height`**, the `app_hash` block
    /// `height + 1` must claim: one value on every validator, which the
    /// operators compare before they start.
    pub app_hash: [u8; 32],
    /// Where the snapshot was converted from an earlier shape: that shape's
    /// stamp and the file the snapshot of it is kept in.
    pub converted: Option<(u32, std::path::PathBuf)>,
}

/// **Stamp a stopped home with this build's protocol, converting its state
/// where the shape changed.** The second step of a coordinated upgrade
/// (`doc/runbook.md`): every validator has committed the halt height and
/// stopped (`--halt-at`), and each operator runs this with the NEW build
/// before starting it.
///
/// **A home of an earlier shape is converted at its halt**
/// (`edet_state::shape`): its snapshot is read with the types of the shape
/// its stamp names, converted into this build's, audited, held to the
/// genesis, and written over the snapshot, the original kept beside it
/// (`Store::write_converted_snapshot`); the chain keeps its id, salt and
/// history. Only at the halt: blocks above the snapshot were written under
/// the old rules and this build replays only its own, so a home holding any
/// is refused, and the build that wrote it halts it. A home holding no
/// snapshot and no block is a genesis nobody ran, read as this build reads a
/// genesis. A conversion interrupted after its snapshot was written is
/// found so (the header names this build's shape) and finished. A home
/// stamped below the oldest shape this build converts is refused before the
/// store is opened: it is re-founded.
///
/// Then the home is opened as a start opens it: the snapshot audited cold,
/// and whatever the log holds above it replayed, under THIS build's rules. A
/// halt leaves nothing above its snapshot, which is the point of it, and
/// the snapshot the halt (or the conversion) wrote is kept as it is, so the
/// build before can start the home again where the set goes back; a home
/// stopped some other way is replayed, and the replay holds every block but
/// the last to the commitment the block after it claims, so blocks the new
/// rules read differently are refused here rather than committed past, and
/// a snapshot is written at the tip, so the next start replays nothing.
/// Then the stamp is written.
pub fn upgrade_home(home_dir: &std::path::Path) -> eyre::Result<Upgraded> {
    let shape = edet_state::codec::STATE_SHAPE_STAMP;
    let stamp = crate::engine_node::read_protocol_stamp(home_dir)?;
    // **A home of a shape no converter reads is refused first**, before the
    // store is opened: its snapshot decodes under this encoding (a float
    // counter and an integer one are both eight bytes) and means something
    // else. A home with no stamp keeps the path it had: read as this
    // build's shape.
    let held = match stamp {
        None => shape,
        Some(v) => edet_state::shape::shape_of(v).ok_or_else(|| {
            eyre::eyre!(
                "this home's blocks were written under protocol {v}, a state shape older than any this build \
                 converts (it reads the shape of protocol {shape} and converts from protocol {} on): a home of \
                 that shape is re-founded, a new genesis; see doc/runbook.md, \"Coordinated protocol upgrade\"",
                edet_state::shape::RETIRED.first().copied().unwrap_or(shape)
            )
        })?,
    };
    let app = crate::engine_node::EdetApp::at(home_dir.to_path_buf(), None);
    let genesis = app.load_genesis()?;
    let state = crate::engine_node::genesis_state(&genesis)?;
    let store_dir = home_dir.join("edet-store");
    let converted = if held == shape {
        None
    } else {
        let mut store = crate::store::Store::open(&store_dir)?;
        convert_at_the_halt(&mut store, held, stamp, &state)?.map(|kept| (held, kept))
    };
    let snapshot_at = crate::store::Store::open(&store_dir)?.read_snapshot()?.map_or(0, |(h, _)| h);
    let mut replica = crate::replica::Replica::open(&store_dir, state, 128)
        .map_err(|e| eyre::eyre!("this home's store does not open under this build: {e}"))?;
    let replayed = replica.height.saturating_sub(snapshot_at);
    if replayed > 0 {
        replica.snapshot_now()?;
    }
    let (height, app_hash) = (replica.height, replica.app_hash());
    drop(replica);
    crate::engine_node::write_protocol_stamp(home_dir)?;
    Ok(Upgraded { height, protocol: edet_state::codec::PROTOCOL_VERSION, replayed, app_hash, converted })
}

/// **Convert a halted home's snapshot of shape `held` into this build's**
/// (`upgrade_home`), returning the file the original is kept in; `None` for
/// a home that holds no snapshot and no block, which has nothing to convert.
/// Everything is checked before anything is written: the snapshot's header
/// against the stamp, the halt, the reading, the audit and the genesis.
fn convert_at_the_halt(
    store: &mut crate::store::Store,
    held: u32,
    stamp: Option<u32>,
    genesis: &edet_state::State,
) -> eyre::Result<Option<std::path::PathBuf>> {
    let shape = edet_state::codec::STATE_SHAPE_STAMP;
    let stamp = stamp.map_or_else(|| "none".to_string(), |v| v.to_string());
    let halt = "a change of the state's shape is crossed at a halt: start this home on the build that wrote it with \
                `--halt-at H`, which commits H and writes a snapshot there, then run this again (doc/runbook.md, \
                \"Coordinated protocol upgrade\")";
    let Some(snapshot) = store.read_snapshot_bytes()? else {
        if let Some(top) = store.max_block_height() {
            eyre::bail!("this home (stamped {stamp}) holds blocks up to height {top} and no snapshot: {halt}");
        }
        return Ok(None);
    };
    let kept = store.dir().join(crate::store::kept_snapshot_name(held));
    match snapshot.shape {
        // Converted already, the stamp not yet written: finish.
        Some(s) if s == shape && kept.exists() => {
            store.forget_previous_snapshot()?;
            return Ok(Some(kept));
        }
        Some(s) if s != held => eyre::bail!(
            "this home is stamped {stamp}, a home of the state shape of protocol {held}, and its snapshot names the \
             shape of protocol {s}: the two must agree before anything is converted"
        ),
        _ => {}
    }
    if let Some(top) = store.max_block_height().filter(|top| *top > snapshot.height) {
        eyre::bail!(
            "this home's snapshot is at height {} and its log holds blocks up to {top}, written under the rules of \
             protocol {stamp}: {halt}",
            snapshot.height
        );
    }
    let mut state = edet_state::shape::read(held, &snapshot.payload).map_err(|e| {
        eyre::eyre!("the snapshot at height {} does not read as the shape of protocol {held}: {e}", snapshot.height)
    })?;
    // The commit's audit on a cold cache, as the open runs: one verdict with
    // the definition, and a cut computed only where a hold is not a flow. What
    // it brings in step (the cover cache, the journals' tokens) is no part of
    // the encoding written below.
    edet_state::invariants::audit_with_cache(&mut state, &mut edet_state::invariants::AuditCache::default()).map_err(
        |v| {
            eyre::eyre!(
                "the state converted at height {} fails the audit, and nothing was written: {}",
                snapshot.height,
                v.0
            )
        },
    )?;
    if state.chain_id != genesis.chain_id || state.root_salt != genesis.root_salt {
        eyre::bail!(
            "the snapshot's chain ({}) and salt are not this home's genesis's ({}), and nothing was written",
            state.chain_id,
            genesis.chain_id
        );
    }
    Ok(Some(store.write_converted_snapshot(snapshot.height, &state, held)?))
}
