//! The undecided cache carried between validators: what backs a held value, and its export
//! and adoption.

use std::collections::{BTreeMap, BTreeSet};

use malachitebft_core_types::{
    CommitCertificate, CommitSignature, NilOrVal, PolkaCertificate, PolkaSignature, Round, ThresholdParams,
    ValidatorSet as _, VoteType,
};
use malachitebft_signing::VerifierExt;
use serde::{Deserialize, Serialize};

use crate::block::Block;
use crate::engine_context::{
    EdetAddress, EdetContext, EdetHeight, EdetSignature, EdetSigningProvider, EdetValidatorSet, EdetValue, EdetValueId,
};
use crate::replica::Replica;

use super::screen::{unheld_refusal, ScreenCtx};
use super::sync::next_validator_set;

// ---------------------------------------------------------------------------
// An undecided value carried between validators: export-undecided and
// adopt-undecided
// ---------------------------------------------------------------------------

/// The first bytes of a file `export-undecided` writes: its format and its
/// version.
const UNDECIDED_MAGIC: [u8; 8] = *b"EDETUND1";

/// **What `export-undecided` carries from a validator that holds a value to
/// one that does not**: for the height the exporting node is deciding, each
/// value it holds that more than two thirds of the power prevoted or
/// precommitted, as the block's bytes and the signed votes its consensus log
/// recorded.
///
/// Nothing in it is believed. `adopt-undecided` decodes each block, asks of it
/// every check a vote asks but its age (`unheld_refusal`) and verifies its
/// votes against the set its own ledger names for the height (`backing`), so a
/// file that is wrong, stale or hostile adopts nothing. The protocol is the
/// first field after the tag, read before anything a protocol shapes, as a
/// snapshot bundle's is.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct UndecidedFile {
    /// The protocol of the build that wrote it (`codec::PROTOCOL_VERSION`).
    pub protocol: u32,
    pub chain_id: String,
    /// The height the values are for: the exporting home's tip plus one.
    pub height: u64,
    pub values: Vec<HeldValue>,
}

/// One value and the votes behind it at one round.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct HeldValue {
    pub round: u32,
    /// The block as `Block::encode()` writes it; the value id is these bytes'
    /// SHA-256.
    pub block: Vec<u8>,
    /// Each prevote for the value at the round: the validator's address and
    /// its signature.
    pub prevotes: Vec<(u64, Vec<u8>)>,
    /// Each precommit for it at the round, the same way.
    pub precommits: Vec<(u64, Vec<u8>)>,
}

impl UndecidedFile {
    /// The file's bytes: the tag, then the envelope in the consensus encoding.
    pub fn encode(&self) -> eyre::Result<Vec<u8>> {
        let body = edet_state::codec::encode(self).map_err(|e| eyre::eyre!("encoding the undecided file: {e}"))?;
        Ok([&UNDECIDED_MAGIC[..], &body].concat())
    }

    /// The envelope off its bytes: the tag first, then the protocol, so a file
    /// of another protocol is refused by name before the rest is read.
    pub fn decode(bytes: &[u8]) -> eyre::Result<UndecidedFile> {
        let body = bytes
            .strip_prefix(&UNDECIDED_MAGIC[..])
            .ok_or_else(|| eyre::eyre!("not a file `export-undecided` wrote: it does not start with its tag"))?;
        let written: u32 = edet_state::codec::decode(body).map_err(|e| eyre::eyre!("not an undecided file: {e}"))?;
        let speaks = edet_state::codec::PROTOCOL_VERSION;
        if written != speaks {
            eyre::bail!(
                "the file was written under protocol {written} and this build speaks protocol {speaks}: export and \
                 adopt with builds of one protocol"
            );
        }
        edet_state::codec::decode(body).map_err(|e| eyre::eyre!("not an undecided file: {e}"))
    }
}

/// **What the votes behind one value show**, verified against the set that
/// decides its height (`backing`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backing {
    pub round: u32,
    /// More than two thirds of the power precommitted the value at `round`:
    /// decided. Otherwise more than two thirds prevoted it there: a polka.
    pub decided: bool,
    /// The power whose votes verified, and the set's.
    pub power: u64,
    pub total: u64,
}

impl Backing {
    /// The stronger of two readings of one value: a decision over a polka, a
    /// later round over an earlier one.
    fn beats(&self, other: &Backing) -> bool {
        (self.decided, self.round) > (other.decided, other.round)
    }

    /// What it says, in the words the commands print.
    pub fn said(&self) -> String {
        if self.decided {
            format!(
                "decided at round {}: validators holding {} of {} power precommitted it",
                self.round, self.power, self.total
            )
        } else {
            format!(
                "a polka at round {}: validators holding {} of {} power prevoted it",
                self.round, self.power, self.total
            )
        }
    }
}

/// The `(address, signature)` pairs a file carries, or which one is not a
/// signature.
fn file_signatures(votes: &[(u64, Vec<u8>)]) -> Result<Vec<(EdetAddress, EdetSignature)>, String> {
    votes
        .iter()
        .map(|(address, signature)| {
            let signature: [u8; 64] = signature
                .as_slice()
                .try_into()
                .map_err(|_| format!("validator {address}'s signature is {} bytes, not 64", signature.len()))?;
            Ok((EdetAddress(*address), EdetSignature(signature)))
        })
        .collect()
}

/// **The votes behind value `id` against `set`, the set that decides
/// `height`**: a commit certificate first (more than two thirds of the power
/// precommitting the value at the round), then a polka certificate (more than
/// two thirds prevoting it). Both are verified by the signing provider's own
/// certificate checks under the engine's thresholds (`ThresholdParams::
/// default()`, the bar `polka_in` reads the vote keeper by and
/// `certificate_verifies` holds a decision to): every signature over the vote
/// it claims on this chain, every signer in the set and counted once.
fn backing(
    set: &EdetValidatorSet,
    chain_id: &str,
    height: u64,
    id: EdetValueId,
    value: &HeldValue,
) -> Result<Backing, String> {
    // A verifier needs no key of its own (`certified_state`).
    let verifier = EdetSigningProvider::new(ed25519_dalek::SigningKey::from_bytes(&[0u8; 32]), chain_id.to_string());
    let (at, round, total) = (EdetHeight::new(height), Round::new(value.round), set.total_voting_power());
    let power = |signers: &[(EdetAddress, EdetSignature)]| -> u64 {
        signers.iter().filter_map(|(a, _)| set.get_by_address(a)).map(|v| v.power).sum()
    };
    let precommits = file_signatures(&value.precommits)?;
    if !precommits.is_empty() {
        let certificate = CommitCertificate {
            height: at,
            round,
            value_id: id,
            commit_signatures: precommits.iter().map(|&(a, s)| CommitSignature::new(a, s)).collect(),
        };
        let verified = futures::executor::block_on(verifier.verify_commit_certificate(
            &EdetContext::default(),
            &certificate,
            set,
            ThresholdParams::default(),
        ));
        if verified.is_ok() {
            return Ok(Backing { round: value.round, decided: true, power: power(&precommits), total });
        }
    }
    let prevotes = file_signatures(&value.prevotes)?;
    let certificate = PolkaCertificate {
        height: at,
        round,
        value_id: id,
        polka_signatures: prevotes.iter().map(|&(a, s)| PolkaSignature::new(a, s)).collect(),
    };
    futures::executor::block_on(verifier.verify_polka_certificate(
        &EdetContext::default(),
        &certificate,
        set,
        ThresholdParams::default(),
    ))
    .map_err(|e| {
        format!("its votes at round {} are no polka of the set this ledger names for height {height}: {e}", value.round)
    })?;
    Ok(Backing { round: value.round, decided: false, power: power(&prevotes), total })
}

/// **One value of a file judged**: its bytes the block's canonical encoding,
/// its value id their SHA-256, the block held to what a vote asks but its age
/// (`unheld_refusal`), and its votes to the set (`backing`), in that order.
fn judge_value(
    value: &HeldValue,
    height: u64,
    set: &EdetValidatorSet,
    ctx: ScreenCtx<'_>,
) -> Result<(Block, Backing), String> {
    let block = Block::decode(&value.block).map_err(|e| format!("its bytes do not decode as a block: {e}"))?;
    if block.encode().ok().as_deref() != Some(value.block.as_slice()) {
        return Err("its bytes are not the block's canonical encoding".into());
    }
    let id = EdetValueId(crate::block::sha256(&value.block));
    if let Some(why) = unheld_refusal(&block, height, ctx) {
        return Err(why);
    }
    Ok((block, backing(set, ctx.chain_id, height, id, value)?))
}

/// What `judge_all` keeps of a value: the entry, its block, what backs it.
type Judged = BTreeMap<EdetValueId, (HeldValue, Block, Backing)>;

/// Every value of a file judged (`judge_value`), the strongest backing kept for
/// each (`Backing::beats`), and why each value nothing backs was refused.
fn judge_all(values: &[HeldValue], height: u64, set: &EdetValidatorSet, ctx: ScreenCtx<'_>) -> (Judged, Vec<String>) {
    let mut best: Judged = BTreeMap::new();
    let mut why: BTreeMap<EdetValueId, Vec<String>> = BTreeMap::new();
    for value in values {
        let id = EdetValueId(crate::block::sha256(&value.block));
        match judge_value(value, height, set, ctx) {
            Ok((block, backing)) => {
                if best.get(&id).is_none_or(|(_, _, held)| backing.beats(held)) {
                    best.insert(id, (value.clone(), block, backing));
                }
            }
            Err(e) => why.entry(id).or_default().push(format!("round {}: {e}", value.round)),
        }
    }
    let refused = why
        .into_iter()
        .filter(|(id, _)| !best.contains_key(id))
        .map(|(id, reasons)| format!("value {id}: {}", reasons.join("; ")))
        .collect();
    (best, refused)
}

/// What a home's consensus log and undecided cache hold for the height its log
/// is at (`gather`).
#[derive(Default)]
struct Gathered {
    /// The height the consensus log is at: its sequence.
    height: u64,
    /// Why each entry of the log that did not read did not.
    unread: Vec<String>,
    /// Every block held for the height, by value id: the cache's and the log's.
    blocks: BTreeMap<EdetValueId, Block>,
    /// The signed prevotes and precommits, by round and value, one a validator.
    prevotes: BTreeMap<(u32, EdetValueId), BTreeMap<u64, [u8; 64]>>,
    precommits: BTreeMap<(u32, EdetValueId), BTreeMap<u64, [u8; 64]>>,
}

impl Gathered {
    fn hold(&mut self, block: Block) {
        if block.height == self.height {
            if let Ok(value) = EdetValue::from_block(block) {
                self.blocks.entry(value.id).or_insert(value.block);
            }
        }
    }

    /// Every value held with votes behind it, one entry a round, and a line for
    /// every value with votes and no block.
    fn candidates(&self) -> (Vec<HeldValue>, Vec<String>) {
        let mut rounds: BTreeMap<EdetValueId, BTreeSet<u32>> = BTreeMap::new();
        for &(round, id) in self.prevotes.keys().chain(self.precommits.keys()) {
            rounds.entry(id).or_default().insert(round);
        }
        let (mut values, mut missing) = (Vec::new(), Vec::new());
        for (id, rounds) in rounds {
            let Some(bytes) = self.blocks.get(&id).and_then(|b| b.encode().ok()) else {
                missing
                    .push(format!("value {id} has votes at round(s) {rounds:?} and this home holds no block for it"));
                continue;
            };
            for round in rounds {
                let at = |votes: &BTreeMap<(u32, EdetValueId), BTreeMap<u64, [u8; 64]>>| {
                    votes
                        .get(&(round, id))
                        .map(|by| by.iter().map(|(a, s)| (*a, s.to_vec())).collect())
                        .unwrap_or_default()
                };
                values.push(HeldValue {
                    round,
                    block: bytes.clone(),
                    prevotes: at(&self.prevotes),
                    precommits: at(&self.precommits),
                });
            }
        }
        (values, missing)
    }
}

/// **Read what a home holds for the height its consensus log is at**, beside a
/// node that may be running on it: a COPY of `wal/consensus.wal`, read with
/// upstream's own reader (`engine::wal::log_entries` and this crate's codec),
/// and `edet-store/undecided.bin`. Never the live log: upstream's `Log::open`
/// takes an exclusive lock and cuts a torn tail, under a running node its file
/// changing beneath it.
///
/// The log holds what the vote keeper took in, as upstream wrote it: every
/// prevote and precommit it verified against the set (`core-consensus`,
/// `handle/vote.rs`, after `verify_signed_vote`), every polka certificate it
/// verified (`handle/liveness.rs`), every proposal and proposed value, all for
/// the height the log's sequence names (it is reset as a height starts).
/// Nothing read here is believed: whoever uses it checks it against a ledger.
fn gather(home_dir: &std::path::Path) -> eyre::Result<Gathered> {
    let live = home_dir.join("wal").join("consensus.wal");
    if !live.is_file() {
        eyre::bail!("{} holds no consensus log", live.display());
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let scratch = std::env::temp_dir().join(format!("edet-consensus-log-{}-{nanos}", std::process::id()));
    std::fs::create_dir(&scratch)?;
    let read = read_log_copy(&live, &scratch.join("consensus.wal"));
    let _ = std::fs::remove_dir_all(&scratch);
    let mut gathered = read?;
    if let Some((height, blocks)) = crate::store::read_undecided(home_dir.join("edet-store")) {
        if height == gathered.height {
            blocks.into_iter().for_each(|b| gathered.hold(b));
        }
    }
    Ok(gathered)
}

/// `gather`'s reading of the log: `live` copied to `copy`, and the copy read.
fn read_log_copy(live: &std::path::Path, copy: &std::path::Path) -> eyre::Result<Gathered> {
    use malachitebft_app_channel::app::consensus::Input;
    std::fs::copy(live, copy).map_err(|e| eyre::eyre!("copying {}: {e}", live.display()))?;
    let mut log = malachitebft_app_channel::app::wal::Log::open(copy)
        .map_err(|e| eyre::eyre!("the copy of {} does not open as a consensus log: {e}", live.display()))?;
    let mut g = Gathered { height: log.sequence(), ..Gathered::default() };
    let codec = crate::engine_codec::EdetCodec;
    for entry in malachitebft_app_channel::app::engine::wal::log_entries::<EdetContext, _>(&mut log, &codec)? {
        match entry {
            Ok(Input::Vote(vote)) => {
                let v = &vote.message;
                let (NilOrVal::Val(id), Some(round)) = (v.value_id, v.round.as_u32()) else { continue };
                if v.height.as_u64() != g.height {
                    continue;
                }
                let into = match v.vote_type {
                    VoteType::Prevote => &mut g.prevotes,
                    VoteType::Precommit => &mut g.precommits,
                };
                into.entry((round, id))
                    .or_default()
                    .entry(v.address.0)
                    .or_insert(vote.signature.0);
            }
            Ok(Input::PolkaCertificate(c)) => {
                let Some(round) = c.round.as_u32().filter(|_| c.height.as_u64() == g.height) else { continue };
                for s in &c.polka_signatures {
                    g.prevotes
                        .entry((round, c.value_id))
                        .or_default()
                        .entry(s.address.0)
                        .or_insert(s.signature.0);
                }
            }
            Ok(Input::Proposal(p)) => g.hold(p.message.value.block.clone()),
            Ok(Input::ProposedValue(v, _)) => g.hold(v.value.block),
            Ok(_) => {}
            Err(e) => g.unread.push(e.to_string()),
        }
    }
    Ok(g)
}

/// **The ledger a home holds, read beside the node that may be running on
/// it**: its latest snapshot (the genesis where it holds none) and every block
/// above it the store holds, committed in turn on an in-memory replica
/// (`Replica::at`, `commit_block`), as a bundle's blocks are
/// (`certified_state`). Writes nothing (`Store::open_read_only` says what a
/// read beside a writer sees). Returns the genesis beside it.
pub(super) fn ledger_read_only(home_dir: &std::path::Path) -> eyre::Result<(crate::engine_node::EdetGenesis, Replica)> {
    let genesis = crate::engine_node::EdetApp::at(home_dir.to_path_buf(), None).load_genesis()?;
    let founded = crate::engine_node::genesis_state(&genesis)?;
    let mut store = crate::store::Store::open_read_only(home_dir.join("edet-store"))?;
    let mut replica = match store.read_snapshot()? {
        Some((height, state)) => {
            if state.chain_id != founded.chain_id || state.root_salt != founded.root_salt {
                eyre::bail!(
                    "this home's snapshot names chain \"{}\" and its genesis chain \"{}\" (or another salt)",
                    state.chain_id,
                    founded.chain_id
                );
            }
            Replica::at(state, height)
        }
        None => Replica::new(founded),
    };
    for height in replica.height + 1.. {
        let Some(block) = store.find_block(height)? else { break };
        replica.commit_block(&block).map_err(|e| {
            eyre::eyre!("the block this home holds at height {height} does not commit on the state below it: {e}")
        })?;
    }
    Ok((genesis, replica))
}

/// **A home stamped with the protocol this build speaks**, or the refusal
/// naming what it is stamped with: a store is read as the protocol its home is
/// stamped with (`engine_node::check_protocol_stamp`).
pub(super) fn refuse_another_stamp(home_dir: &std::path::Path, act: &str) -> eyre::Result<()> {
    let speaks = edet_state::codec::PROTOCOL_VERSION;
    match crate::engine_node::read_protocol_stamp(home_dir)? {
        Some(v) if v == speaks => Ok(()),
        Some(v) => eyre::bail!(
            "this home's blocks were written under protocol {v} and this build speaks protocol {speaks}: {act} with \
             a build of protocol {v}"
        ),
        None => eyre::bail!(
            "this home carries no protocol stamp, so the rules its blocks were written under are not on record, and \
             this build speaks protocol {speaks}"
        ),
    }
}

/// The wall clock, the one a vote's plausibility bound reads.
fn wall_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What `export-undecided` wrote (`export_undecided`).
pub struct UndecidedExported {
    pub height: u64,
    /// Each value carried, with what backs it.
    pub carried: Vec<(EdetValueId, Backing)>,
    /// Why each entry of the consensus log that did not read did not.
    pub unread: Vec<String>,
    /// Each value with votes that it did not carry, and why.
    pub left: Vec<String>,
}

/// **Write each value `home_dir` holds for the height its node is deciding that
/// more than two thirds of the power prevoted or precommitted**, with the
/// signed votes, to `out`: what `adopt-undecided` takes on a validator that
/// cannot take the height (`UndecidedFile`).
///
/// Read-only beside the running node, as `export-snapshot` is: the ledger
/// through `ledger_read_only`, the consensus log through a copy (`gather`).
/// Each value is judged here as the adopting node will judge it, against this
/// home's ledger (`judge_all`), so the file carries only what an adoption on a
/// ledger at this tip takes; the adopting node judges it again against its
/// own. Refused where the log and the ledger name different heights (the node
/// moved on while this read it) and where no value is backed.
pub fn export_undecided(home_dir: &std::path::Path, out: &std::path::Path) -> eyre::Result<UndecidedExported> {
    refuse_another_stamp(home_dir, "export it")?;
    let (genesis, replica) = ledger_read_only(home_dir)?;
    let gathered = gather(home_dir)?;
    let height = replica.height + 1;
    if gathered.height != height {
        eyre::bail!(
            "this home's consensus log is at height {} and its ledger has committed height {}: the node moved on \
             while this read it, or has not started the height yet; run it again",
            gathered.height,
            replica.height
        );
    }
    let set = next_validator_set(&replica)
        .ok_or_else(|| eyre::eyre!("the set this ledger names for height {height} will not build"))?;
    let (values, mut left) = gathered.candidates();
    let deterministic = |b: &Block| crate::block::deterministic_validity(b, &replica.state).is_ok();
    let ctx = ScreenCtx {
        chain_id: &replica.state.chain_id,
        at: replica.height,
        parent_time: replica.last_time_secs,
        now_secs: wall_secs(),
        live: false,
        recovery_day: genesis.recovery.as_ref().map(|r| r.day),
        expected_app_hash: replica.app_hash(),
        deterministic: &deterministic,
    };
    let (best, refused) = judge_all(&values, height, &set, ctx);
    left.extend(refused);
    if best.is_empty() {
        eyre::bail!(
            "no value this home holds for height {height} is backed by more than two thirds of the power in its \
             consensus log, so there is nothing to carry ({})",
            if left.is_empty() { "it records no vote for a value".to_string() } else { left.join("; ") }
        );
    }
    let file = UndecidedFile {
        protocol: edet_state::codec::PROTOCOL_VERSION,
        chain_id: replica.state.chain_id.clone(),
        height,
        values: best.values().map(|(value, _, _)| value.clone()).collect(),
    };
    std::fs::write(out, file.encode()?)?;
    Ok(UndecidedExported {
        height,
        carried: best.iter().map(|(id, (_, _, backing))| (*id, *backing)).collect(),
        unread: gathered.unread,
        left,
    })
}

/// What `adopt-undecided` did (`adopt_undecided`).
pub struct UndecidedAdopted {
    pub height: u64,
    /// The height the home had committed: the ledger every block was judged on.
    pub tip: u64,
    /// Each value adopted, with what backs it.
    pub adopted: Vec<(EdetValueId, Backing)>,
    /// Why each value of the file it did not adopt was refused.
    pub refused: Vec<String>,
    /// The blocks for the height this home's own cache held, kept beside them.
    pub kept: usize,
}

/// **Adopt into a stopped home the values `from` carries for the height it is
/// deciding**, or, without `from`, the values its own consensus log backs (a
/// node whose read of the vote keeper's polka timed out holds the votes itself):
/// each written to `edet-store/undecided.bin` beside the home's own blocks for
/// the height, where the node takes it back at its next start
/// (`reload_undecided`) and votes for it without asking its age.
///
/// Refused, in this order, each by its own message: a home a running node
/// holds (and the lock held from the store's open through the write, as
/// `upgrade_home` holds it); a home stamped with another protocol than this
/// build's, or a file written under one; a file for another chain than this
/// home's genesis; a height this home has committed, or one past the height it
/// is deciding (behind: sync first). Then each value: not its block's canonical
/// encoding, an amount that is not a number, a block this node's screen refuses
/// against its ledger with its age set aside (`unheld_refusal`), and votes that
/// are no polka (or decision) of the set this ledger names for the height
/// (`backing`). Only the values that pass are written; where none does,
/// nothing is.
pub fn adopt_undecided(home_dir: &std::path::Path, from: Option<&std::path::Path>) -> eyre::Result<UndecidedAdopted> {
    let store_dir = home_dir.join("edet-store");
    crate::store::refuse_if_held(&store_dir)?;
    refuse_another_stamp(home_dir, "adopt into it")?;
    let genesis = crate::engine_node::EdetApp::at(home_dir.to_path_buf(), None).load_genesis()?;
    let founded = crate::engine_node::genesis_state(&genesis)?;
    let file = match from {
        Some(path) => {
            UndecidedFile::decode(&std::fs::read(path)?).map_err(|e| eyre::eyre!("{}: {e}", path.display()))?
        }
        None => {
            let gathered = gather(home_dir)?;
            UndecidedFile {
                protocol: edet_state::codec::PROTOCOL_VERSION,
                chain_id: founded.chain_id.clone(),
                height: gathered.height,
                values: gathered.candidates().0,
            }
        }
    };
    if file.chain_id != founded.chain_id {
        eyre::bail!("the file is for chain \"{}\" and this home is chain \"{}\"", file.chain_id, founded.chain_id);
    }
    // Opened as a start opens it, which takes the store's lock and holds it
    // until the replica is dropped, after the write.
    let replica =
        Replica::open(&store_dir, founded, 0).map_err(|e| eyre::eyre!("this home's store does not open: {e}"))?;
    let (tip, height) = (replica.height, file.height);
    if height <= tip {
        eyre::bail!("the file is for height {height} and this home has committed height {tip}: already committed");
    }
    if height > tip + 1 {
        eyre::bail!(
            "the file is for height {height} and this home has committed height {tip}, so it is deciding height {}: \
             behind, sync it first",
            tip + 1
        );
    }
    let set = next_validator_set(&replica)
        .ok_or_else(|| eyre::eyre!("the set this ledger names for height {height} will not build"))?;
    let deterministic = |b: &Block| crate::block::deterministic_validity(b, &replica.state).is_ok();
    let ctx = ScreenCtx {
        chain_id: &replica.state.chain_id,
        at: tip,
        parent_time: replica.last_time_secs,
        now_secs: wall_secs(),
        live: false,
        recovery_day: genesis.recovery.as_ref().map(|r| r.day),
        expected_app_hash: replica.app_hash(),
        deterministic: &deterministic,
    };
    let (best, refused) = judge_all(&file.values, height, &set, ctx);
    if best.is_empty() {
        eyre::bail!(
            "nothing adopted for height {height}, and nothing written: {}",
            if refused.is_empty() { "the file carries no value".to_string() } else { refused.join("; ") }
        );
    }
    let mut blocks: Vec<Block> = match crate::store::read_undecided(&store_dir) {
        Some((h, own)) if h == height => own,
        _ => Vec::new(),
    };
    let kept = blocks.len();
    let held: BTreeSet<[u8; 32]> = blocks.iter().filter_map(|b| b.hash().ok()).collect();
    blocks.extend(
        best.iter()
            .filter(|(id, _)| !held.contains(&id.0))
            .map(|(_, (_, block, _))| block.clone()),
    );
    crate::store::write_undecided(&store_dir, height, &blocks)?;
    drop(replica);
    Ok(UndecidedAdopted {
        height,
        tip,
        adopted: best.iter().map(|(id, (_, _, backing))| (*id, *backing)).collect(),
        refused,
        kept,
    })
}
