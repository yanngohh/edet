//! Blocks: the unit of consensus. A block is an ordered batch of signed
//! transactions with the proposer's timestamp; applying the same block
//! stream to the same genesis yields bit-identical state on every replica.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use edet_state::types::Key;
use edet_state::{State, Tx};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SignedTx {
    pub tx: Tx,
    /// Client-chosen: makes an otherwise byte-identical transaction distinct
    /// from any other one, including a prior submission of the exact same
    /// `tx`. This is what the replay defence keys on — `tx` alone carries no
    /// uniqueness at all, so two submissions of the same content are
    /// indistinguishable without it. Picked by the signing client (a wallet
    /// generates it fresh per submission); never derived from `tx`, or two
    /// genuinely distinct intents to do the same thing would collide.
    pub nonce: [u8; 16],
    /// The last epoch this transaction may still be applied in (inclusive).
    /// Bounds how long the replay cache
    /// (`edet_state::State::applied_by_expiry`) has to remember this `nonce` — see `edet_kernel::constants::
    /// MAX_TX_LIFETIME_EPOCHS` for the ceiling `apply` enforces on this
    /// field, and `edet_state::apply`'s doc comment for why a rejected
    /// transaction is recorded here too, not just a successful one.
    pub not_after_epoch: u64,
    /// Keys whose signatures the driver verified over `tx`. By the time a
    /// block is applied they have been checked, and replay carries the
    /// verified claim.
    pub signers: Vec<Key>,
    /// Ed25519 signatures over `id(chain_id)`, aligned with `signers`.
    /// Verified at the ingress (`serve::driver::submit`), again before a vote
    /// (`engine_malachite::screen`) and at commit (`Block::verify_txs`), and
    /// carried in every block the store keeps, so a block served to a syncing
    /// peer verifies there too. `serde(default)` lets a JSON envelope omit the
    /// field — a `/tx/check` draft whose signers have not signed yet; the
    /// consensus encoding always carries it.
    #[serde(default)]
    pub signatures: Vec<Vec<u8>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Block {
    pub height: u64,
    /// Consensus time for the block (drives epochs).
    pub time_secs: u64,
    /// The state commitment (`state_hash`) of the state this replica held
    /// immediately BEFORE this block was applied — i.e. the hash left behind
    /// by the PARENT block, never a claim about what this block itself
    /// produces.
    ///
    /// "Before", not "after this block", is the only direction that can
    /// work, and it's worth spelling out why: a validator asked to vote on a
    /// proposal for height N does not yet have the state height N would
    /// produce — computing that requires actually applying the very
    /// transactions the vote is about, so a block can never verifiably
    /// commit to its own result before it exists (that would need a second
    /// round just to reveal the claim, the shape real two-phase designs use
    /// instead). What every honest validator DOES already hold,
    /// deterministically, the instant a proposal for height N arrives, is
    /// the state left behind by height N-1. So that's the only claim
    /// `screen` can check before a vote, and the only claim `commit_block`
    /// can check against nothing but its own locally-derived state — this is
    /// exactly the CometBFT `AppHash` convention, for the same reason.
    ///
    /// Two replicas that ever disagree about the value this field should
    /// hold have already diverged — silently, before this field existed
    /// (the finding). Checking it turns that into an immediate, loud vote
    /// refusal (`engine_malachite::screen`) and a commit-path halt
    /// (`Replica::commit_block`), instead of two
    /// nodes quietly signing certificates for each other's blocks while
    /// serving different balances to different users.
    pub app_hash: [u8; 32],
    pub txs: Vec<SignedTx>,
}

/// A proposer may be ahead of our own clock by this much before we refuse to
/// vote for its block. Bounds the OTHER direction from `time_is_monotonic`: monotonicity alone
/// stops a rewind, but nothing stops a proposer racing arbitrarily far AHEAD —
/// and `State::begin_block` derives the epoch to advance to from `time_secs`'
/// day: on a chain still climbing to its day an unbounded future timestamp is
/// an unbounded amount of epoch-closing work (see
/// `edet_kernel::constants::MAX_EPOCH_ADVANCE_PER_BLOCK`, the structural
/// backstop for when this rule is bypassed), and on one that has caught up it
/// is a halt as long as the timestamp is far, which every later block, held
/// monotonic, must then wait out. Ten minutes comfortably covers clock drift
/// between honest, NTP-synced validators while remaining useless as a lever
/// for meaningfully accelerating epoch advance.
///
/// **At most `EPOCH_OFFSET_SECS`**, and the build refuses otherwise: an epoch
/// begins that long after its day, so no time this admits ends a day before
/// the voter's midnight. A local policy, not consensus — lowering it re-dates
/// nothing; raising it past the offset reopens the early close. The bound
/// from below is `MAX_PAST_SKEW_SECS`: a live block is voted for within ten
/// minutes of the voter's clock either way.
pub const MAX_FUTURE_SKEW_SECS: u64 = 600;
const _: () = assert!(MAX_FUTURE_SKEW_SECS <= edet_kernel::constants::EPOCH_OFFSET_SECS);

/// **A live block may be dated at most this much before our clock** before we
/// refuse to vote for it: the bound from below, where `MAX_FUTURE_SKEW_SECS`
/// is the bound from above, and the same ten minutes, the drift between
/// honest validators' clocks the chain already assumes.
///
/// What it closes is the proposer's discretion over a HALT. A calendar day
/// with no block is no ledger day (`State::begin_block`), and monotonicity
/// alone admits any time from the parent's up, so the blocks resuming a
/// halted chain could be dated inside the halt, each a day after the last,
/// every one turning a paused day into one the ledger ran: rows falling due,
/// slices lent, votes lapsing. Every block an honest voter takes is dated
/// within this of its clock, so the chain's clock never trails the voters'
/// by more, and a resuming block reaches back into the day before only where
/// the chain resumes within this after a day begins: one day at most a halt,
/// since it is under a day (asserted below).
///
/// **A bound on the block's age, not on its gap from the parent.** Asked only
/// of a block long after its parent, it admits a chain of small steps, each a
/// few minutes after the last and all of them inside the halt: a validator's
/// power is that many consecutive heights of the rotation
/// (`EdetContext::select_proposer`), so a proposer with a large one walks the
/// clock through days of a halt alone, and a coalition with a veto (itself
/// and the honest power still away) through all of it, while honest proposers'
/// blocks wait.
///
/// **A vote, never the commit path and never sync**: `engine_malachite::screen`
/// asks it of a live proposal for the next height alone, and not of a value
/// this validator already holds, nor of one more than two thirds of the power
/// prevoted: the polka is this validator's own vote keeper's
/// (`engine_malachite::polka_held`), and more than a third of the honest power
/// found the value fresh when it was proposed. A validator away longer than
/// this therefore votes for the value the others locked, where a Byzantine
/// validator that helped lock it withholds its precommit. What the bound still
/// refuses is a new proposal dated beyond it and a re-proposal no polka stands
/// behind, named in the paper's §Security and `doc/runbook.md` ("Clocks").
pub const MAX_PAST_SKEW_SECS: u64 = 600;
const _: () = assert!(MAX_PAST_SKEW_SECS < edet_kernel::constants::EPOCH_SECS);

/// Deterministic half of the timestamp rule: time must never rewind.
///
/// Uses `>=`, not `>`: block time is whole seconds and a lively cluster can
/// decide more than one block in the same second, so strict inequality would
/// stall it the moment two blocks land in the same wall-clock second.
/// Non-decreasing is all that's needed to stop a rewind — the epoch
/// derivation in `State::begin_block` only ever cares about the floor
/// division, which a same-second block leaves unchanged. Safe to run on the
/// commit path: it is a pure function of the block stream, consulting
/// nothing local.
pub fn time_is_monotonic(block_time: u64, parent_time: u64) -> bool {
    block_time >= parent_time
}

/// Local half of the timestamp rule: the proposer must not be implausibly far
/// in OUR future. NOT safe on the commit path — see `Replica::commit_block`'s
/// doc comment for why consulting a local wall clock there would let two
/// nodes with different clocks reach different conclusions about the same
/// block and fork the ledger. Belongs only in a vote (a local decision):
/// the pre-vote screen (`engine_malachite::screen`).
///
/// Correct on the sync path too: a genuinely old (already-decided,
/// historical) block carries a small timestamp, so it always passes an upper
/// bound — only a timestamp actually ahead of the checking node's clock can
/// ever fail this. Its twin from below, `time_is_fresh`, is not.
pub fn time_is_plausible(block_time: u64, now_secs: u64) -> bool {
    block_time <= now_secs.saturating_add(MAX_FUTURE_SKEW_SECS)
}

/// Local half of the timestamp rule, from below: the proposer did not date
/// the block more than `MAX_PAST_SKEW_SECS` before OUR clock. A vote, like
/// `time_is_plausible`, and never the commit path, for the same reason.
///
/// **Never the sync path either**, unlike its twin: a decided block is as old
/// as it is, so every block a node takes by sync after an absence would fail
/// it, and a certified block a node refuses halts it (`engine_halt`,
/// `HaltCause::Diverged`). `engine_malachite::screen` asks it of a live
/// proposal for the next height alone.
pub fn time_is_fresh(block_time: u64, now_secs: u64) -> bool {
    block_time.saturating_add(MAX_PAST_SKEW_SECS) >= now_secs
}

#[derive(Debug)]
pub enum CodecError {
    Encode(String),
    Decode(String),
}

impl std::fmt::Display for CodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CodecError::Encode(e) => write!(f, "encode: {e}"),
            CodecError::Decode(e) => write!(f, "decode: {e}"),
        }
    }
}
impl std::error::Error for CodecError {}

/// Domain tag prefixed onto every transaction's signing payload. A
/// per-type tag removes any question of a signed payload of one kind being
/// reinterpreted as another — `EdetVote`/`EdetProposal`/`EdetProposalPart`
/// (`engine_context::sign_bytes`) each carry a DIFFERENT tag from this one
/// and from each other, so a signature over a transaction can never be
/// replayed as a signature over a consensus message, or vice versa, however
/// their consensus encodings happen to line up.
pub const TX_DOMAIN: &[u8] = b"edet-tx-v1";

/// The tag a dev validator's consensus secret is derived under (`dev_consensus_secret`).
pub const DEV_CONSENSUS_DOMAIN: &[u8] = b"edet-dev-consensus-v1";

/// The default dev/test chain id — mirrors `State::default()`'s own value
/// (`crates/state/src/state/mod.rs`) so a dev harness that has not loaded a real
/// genesis signs against the same chain a fresh `State::default()` actually
/// carries.
pub const DEV_CHAIN_ID: &str = "edet-dev";

/// The most transactions a block may carry, as a rule every node applies to
/// every block.
///
/// The proposer batches at this figure, and the batch alone bounds nothing: a
/// block of `MAX_BLOCK_BYTES` holds thousands of small transactions. A
/// Byzantine proposer, inside the `f` the design tolerates, hands every honest
/// validator a block whose application costs minutes: the bond gate runs a
/// `seed_reach` max-flow per signer before dispatch, so the cost is paid per
/// envelope whatever each envelope then does.
///
/// Equal to the proposer's own batch, so an honest node can never build a block
/// this refuses. Raising it is a decision about what one round may cost; the
/// two numbers move together or the second is dead.
pub const MAX_TXS_PER_BLOCK: usize = 512;

/// **The most bytes a block's canonical encoding may hold**, as a rule every
/// node applies to every block (`deterministic_validity`) and the budget the
/// proposer builds to (`serve::core::NodeCore::proposable_batch`), so an honest
/// node never builds a block this refuses.
///
/// A count alone bounds nothing a voter can carry: an envelope weighs what its
/// lists and its signers make it, so 512 of them weigh what their sender
/// chose. Measured: 512 sales of 32 signers each were 1,747,512 bytes in this
/// encoding and 5,777,069 in the JSON the gossiped `Proposal` carries, above
/// the 4 MiB a gossip message may be, so the proposal was never published;
/// 512 sales each naming a panel of 5,000 arbiters were about 20 MB, refused
/// at the 65th chunk by every honest voter. The proposer offered the same
/// batch at every turn, and no height decided again.
///
/// **Sized by the largest form the block travels in, not by its own.** The
/// `Proposal` gossip message embeds the block as JSON (`engine_codec`), where
/// a byte of a key, a nonce or a signature is up to four characters, a `u64`
/// up to twenty digits and every field carries its name. The heaviest
/// envelopes measured expand 3.90 times at most (`engine_malachite`'s
/// `a_worst_case_block_fits_every_cap_the_engine_carries_it_under`: every key
/// and signature byte 255, every integer at its widest), so no block at this
/// bound passes 2,047,570 bytes of `Proposal` against the 4 MiB gossip cap
/// (the heaviest built, 441 listings of 64, is 1,621,885), a sync answer for
/// it is about 2.1 MB against its 10 MiB cap, and it streams in eight
/// proposal chunks, the stream ceiling set from it. An honest full block of
/// 512 two-party sales is about 150 KB.
pub const MAX_BLOCK_BYTES: usize = 512 * 1024;

/// What a block's encoding spends beside its envelopes: the height, the time
/// and the transaction count (a `u64` each) and the app hash (a fixed array,
/// no prefix). A block's encoded length is this plus its envelopes'.
pub const BLOCK_HEADER_BYTES: usize = 8 + 8 + 32 + 8;

/// **The most bytes one envelope's canonical encoding may hold**, at the
/// ingress (`serve::core::NodeCore::submit`) and in every block
/// (`shape_validity`): one rule in both, or the proposer batches what the
/// ingress admitted and every voter refuses the block.
///
/// The transport admits a 64 KiB JSON body, and JSON is no upper bound on this
/// encoding: a small `u64` is one or two characters there and eight bytes
/// here, so a list of small ids grows about four times on the way in. No
/// honest envelope comes near it: thirty-two signers are about 3.4 KB, a
/// listing of sixty-four beneficiaries about 1 KB.
pub const MAX_TX_BYTES: usize = 16 * 1024;

/// **The most signers one envelope may claim**, in every block as at the
/// ingress (`serve::http::MAX_SIGNERS`, asserted equal in
/// `serve::core::NodeCore::submit`). A voter verifies one signature per
/// claimed signer, and a cap held only where a member submits leaves a
/// Byzantine proposer's own envelopes to name as many as fit.
pub const MAX_SIGNERS_PER_TX: usize = 32;

/// **The most signatures one block may carry**: four an envelope across a
/// full block of 512, where a two-party sale carries two. Every voter
/// verifies each before it votes (`engine_malachite::screen`), so this, and
/// not the bytes, is what a block costs a voter in curve operations: bounded
/// by bytes alone a block carried about 5,000 (a signer and its signature are
/// 104 bytes).
pub const MAX_SIGNATURES_PER_BLOCK: usize = 2048;

/// **The curve operations a voter spends on one envelope**: a signature for
/// each claimed signer, an attestation for each the corridor evidence it
/// carries holds and the proof of possession a consensus key's registration
/// carries (`Tx::curve_checks`), every one of them verified before the voter
/// votes or at the commit. This, and not the signatures alone, is what
/// `MAX_SIGNATURES_PER_BLOCK` bounds: a corridor crank signs nothing and
/// carries up to a recorded set's worth of attestations, and a bound that did
/// not count them would let a block be made of them.
pub fn signature_work(stx: &SignedTx) -> usize {
    stx.signatures.len() + stx.tx.curve_checks()
}

/// Why one envelope is refused wherever it is met, whatever the state: at the
/// ingress, in the proposer's batch and in a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvelopeRefusal {
    /// More claimed signers or signatures than `MAX_SIGNERS_PER_TX`.
    TooManySigners(usize),
    /// Its canonical encoding is above `MAX_TX_BYTES`, or does not encode.
    TooLarge(usize),
    /// It carries an `f64` that is not a finite number (`Tx::amounts_finite`).
    NotFinite,
}

impl std::fmt::Display for EnvelopeRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EnvelopeRefusal::TooManySigners(n) => {
                write!(f, "it claims {n} signers, above the {MAX_SIGNERS_PER_TX} one may name")
            }
            EnvelopeRefusal::TooLarge(n) => {
                write!(f, "its encoding is {n} bytes, above the {MAX_TX_BYTES} one may hold")
            }
            EnvelopeRefusal::NotFinite => write!(f, "it carries an amount that is not a finite number"),
        }
    }
}

/// **The rules about one envelope that read nothing but the envelope**, and
/// its canonical length when it passes them, which is what a block's byte
/// bound sums.
pub fn envelope_bytes(stx: &SignedTx) -> Result<usize, EnvelopeRefusal> {
    let claimed = stx.signers.len().max(stx.signatures.len());
    if claimed > MAX_SIGNERS_PER_TX {
        return Err(EnvelopeRefusal::TooManySigners(claimed));
    }
    if !stx.tx.amounts_finite() {
        return Err(EnvelopeRefusal::NotFinite);
    }
    let bytes = edet_state::codec::encode(stx).map_or(usize::MAX, |b| b.len());
    if bytes > MAX_TX_BYTES {
        return Err(EnvelopeRefusal::TooLarge(bytes));
    }
    Ok(bytes)
}

/// Why a block is refused by the rules every node can check deterministically,
/// before applying a single transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockRefusal {
    /// More transactions than `MAX_TXS_PER_BLOCK`.
    TooManyTxs(usize),
    /// The canonical encoding passes `MAX_BLOCK_BYTES` at the envelope with
    /// this index.
    TooManyBytes(usize),
    /// The signatures pass `MAX_SIGNATURES_PER_BLOCK` at the envelope with
    /// this index.
    TooManySignatures(usize),
    /// The envelope at this index breaks a rule about one envelope
    /// (`envelope_bytes`).
    Envelope(usize, EnvelopeRefusal),
    /// An envelope at this index carries no signature the transition requires,
    /// so it is CERTAIN to fail at dispatch — and to fail refunded, unbilled
    /// and re-appliable (`edet_state::authorises`).
    Unauthorised(usize),
}

impl std::fmt::Display for BlockRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BlockRefusal::TooManyTxs(n) => {
                write!(f, "block carries {n} transactions, above the {MAX_TXS_PER_BLOCK} a block may hold")
            }
            BlockRefusal::TooManyBytes(i) => {
                write!(f, "block's encoding passes the {MAX_BLOCK_BYTES} bytes a block may hold at transaction {i}")
            }
            BlockRefusal::TooManySignatures(i) => {
                write!(f, "block's signatures pass the {MAX_SIGNATURES_PER_BLOCK} a block may carry at transaction {i}")
            }
            BlockRefusal::Envelope(i, why) => write!(f, "transaction {i} is refused wherever it is met: {why}"),
            BlockRefusal::Unauthorised(i) => {
                write!(f, "transaction {i} is signed by nobody the transition requires, so it can only fail")
            }
        }
    }
}

/// **The block-validity rules that read nothing but the block**: the count,
/// the bytes, the signatures and every rule about one envelope. Asked before
/// anything else a voter does with a block, before any signature is verified,
/// at every height (`engine_malachite::screen`), and as the first half of
/// `deterministic_validity`.
pub fn shape_validity(block: &Block) -> Result<(), BlockRefusal> {
    if block.txs.len() > MAX_TXS_PER_BLOCK {
        return Err(BlockRefusal::TooManyTxs(block.txs.len()));
    }
    let mut bytes = BLOCK_HEADER_BYTES;
    let mut signatures = 0;
    for (i, stx) in block.txs.iter().enumerate() {
        bytes += envelope_bytes(stx).map_err(|why| BlockRefusal::Envelope(i, why))?;
        if bytes > MAX_BLOCK_BYTES {
            return Err(BlockRefusal::TooManyBytes(i));
        }
        signatures += signature_work(stx);
        if signatures > MAX_SIGNATURES_PER_BLOCK {
            return Err(BlockRefusal::TooManySignatures(i));
        }
    }
    Ok(())
}

/// **The block-validity rules that are a pure function of committed state**,
/// in one place because they are applied in three (the pre-vote screen, the
/// sync path, and the commit path) and three copies of a validity rule is a
/// fork waiting for a disagreement.
///
/// Every rule keeps the work a block can force onto every honest validator
/// bounded by something somebody paid for. The shape rules bound the batch and
/// what one envelope and one block may weigh (`shape_validity`); the
/// authorisation rule removes the envelopes that pay NOTHING — an envelope
/// refused with `ET-MEM-NOT_SIGNER` has its bond refunded and its id forgotten,
/// which is right (otherwise stripping a co-signature would be a free way to
/// kill somebody else's transaction for ever) and leaves a transaction that
/// costs its sender nothing and every validator a max-flow per signer.
///
/// Safe as a validity rule because every voter runs it against the same parent
/// state: the screen already refuses a block whose `app_hash` does not match
/// the state this node holds.
pub fn deterministic_validity(block: &Block, state: &State) -> Result<(), BlockRefusal> {
    shape_validity(block)?;
    for (i, stx) in block.txs.iter().enumerate() {
        if !edet_state::authorises(state, &stx.tx, &stx.signers) {
            return Err(BlockRefusal::Unauthorised(i));
        }
    }
    Ok(())
}

/// Deterministic nonce for callers that only need "distinct from the last
/// one" — test fixtures, demos, the CLI's `seed-tx` helper — never for a
/// nonce whose UNPREDICTABILITY matters (a real wallet must draw its nonce
/// from a CSPRNG, not this). The input's little-endian bytes, zero-padded to
/// 16; exists purely so callers that need uniqueness, not secrecy, have
/// something other than randomness to reach for (the test-determinism rule:
/// no `#[cfg(test)]` code in this codebase may depend on an RNG for
/// correctness).
pub fn counter_nonce(n: u64) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&n.to_le_bytes());
    out
}

/// The signing payload for a transaction envelope: SHA-256 over
/// `TX_DOMAIN || len(chain_id) as u64 LE || chain_id || codec::encode(tx, nonce,
/// not_after_epoch)`. The chain id binds a signature to ONE network
/// — the dev/testnet genesis derives every founder's key from published entropy
/// (`dev_secret`), so without this a transaction signed against a testnet
/// would be byte-identical to (and valid on) any other edet chain sharing
/// that founder's identity. The length prefix on `chain_id` is not optional:
/// without it, `chain_id = "ab"` followed by one payload can collide with
/// `chain_id = "a"` followed by a different payload that happens to start
/// with `"b"` — the consensus encoding is not self-delimiting against a
/// raw byte concatenation, so the length has to be carried explicitly.
/// **The wallet computes this itself** (`ui/wallet/src/lib/txdigest.ts`), and the two
/// implementations are cross-pinned by generated vectors (`just
/// tx-digest-check`, from `examples/tx_digest_fixture.rs`).
///
/// A wallet that fetched it from its node over `/tx/digest` would be signing
/// on the node's word: the app embeds no node, it reads one the member CHOOSES,
/// and a node reached through the client's `custom` entry can answer with the
/// digest of a different envelope and collect a valid signature over it. The
/// route exists for the e2e harnesses in `ui/wallet/scripts/`, which hold no member's
/// secret; no wallet may sign what it returns.
///
/// Verification (`SignedTx::verify`) recomputes it from the submitted
/// envelope, so a signature over any other bytes is refused at submit.
pub fn tx_digest(chain_id: &str, tx: &Tx, nonce: &[u8; 16], not_after_epoch: u64) -> Result<[u8; 32], CodecError> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(TX_DOMAIN);
    bytes.extend_from_slice(&(chain_id.len() as u64).to_le_bytes());
    bytes.extend_from_slice(chain_id.as_bytes());
    let payload =
        edet_state::codec::encode(&(tx, nonce, not_after_epoch)).map_err(|e| CodecError::Encode(e.to_string()))?;
    bytes.extend_from_slice(&payload);
    Ok(sha256(&bytes))
}

/// True for the transactions deliberately designed to be permissionless
/// cranks: anyone may submit them with no signer at all, and `SignedTx::verify`
/// passes an empty signer/signature pair trivially for exactly this reason.
/// Every other transaction kind MUST name and prove at least one signer — a
/// non-crank transaction with an empty signer set carries no accountability
/// whatsoever. Enforced by `SignedTx::is_authenticated` (and so by
/// `Block::verify_txs`) as well as at the ingress (`serve::driver::submit`);
/// this itself stays a pure classification.
pub fn is_permissionless(tx: &Tx) -> bool {
    // One list, owned by the ledger: the transitions that may arrive unsigned
    // are exactly the ones whose refusal records nothing (`apply` forgets a
    // refused crank's id). Two lists drifted once — `RotateFinalize` was
    // admitted here without a signer and kept its replay id there on every
    // refusal, a keyless durable write anyone could repeat.
    edet_state::bond::is_permissionless(tx)
}

impl SignedTx {
    /// Content hash, for mempool dedup and gossip. Distinct from `id`: this
    /// covers the WHOLE wire envelope (including `signers`/`signatures`), so
    /// it changes if the signature set changes — exactly what mempool dedup
    /// wants (don't re-gossip bytes we've already seen). `id` covers only
    /// what the signer actually signed over (`tx`, `nonce`, `not_after_epoch`
    /// under the chain id) and is what the replay cache keys on — the same
    /// signed intent submitted twice must produce the same `id` regardless of
    /// how its signature bytes happen to be encoded (Ed25519 signing is not
    /// generally deterministic byte-for-byte across implementations), and
    /// must NOT change if the same intent is later assembled with signatures
    /// collected in a different order.
    pub fn hash(&self) -> Result<[u8; 32], CodecError> {
        let bytes = edet_state::codec::encode(self).map_err(|e| CodecError::Encode(e.to_string()))?;
        Ok(sha256(&bytes))
    }

    /// **The envelope's content hash with its `(signer, signature)` pairs in
    /// signer order**: what the mempool dedups on. `hash` covers the order the
    /// pairs were assembled in, and the order is nobody's signed intent, so a
    /// co-signer holding every signature could queue, gossip and propose one
    /// envelope once per permutation of its signers. `hash` itself stays the
    /// key `/tx/outcome` answers under (it is what `/tx` hands back); this is
    /// the same bytes with the pairs sorted, and equals `hash` for an envelope
    /// whose pairs already are, and for one whose lists disagree in length
    /// (which `verify` refuses).
    pub fn canonical_hash(&self) -> Result<[u8; 32], CodecError> {
        if self.signers.len() != self.signatures.len() || self.signers.windows(2).all(|w| w[0] <= w[1]) {
            return self.hash();
        }
        let mut pairs: Vec<(Key, Vec<u8>)> =
            self.signers.iter().copied().zip(self.signatures.iter().cloned()).collect();
        pairs.sort();
        let (signers, signatures) = pairs.into_iter().unzip();
        SignedTx { tx: self.tx.clone(), nonce: self.nonce, not_after_epoch: self.not_after_epoch, signers, signatures }
            .hash()
    }

    /// The envelope id: the exact digest this transaction's signatures cover
    /// (`tx_digest`). This IS the `tx_id` passed to `edet_state::apply` — the
    /// replay cache is keyed on it, not on `hash()` (see that method's doc
    /// comment for why the two must differ).
    pub fn id(&self, chain_id: &str) -> Result<[u8; 32], CodecError> {
        tx_digest(chain_id, &self.tx, &self.nonce, self.not_after_epoch)
    }

    /// The full authentication rule for a transaction arriving from anywhere
    /// untrusted — a client submission OR a peer validator's proposed block:
    /// every claimed signer really signed it (`verify`), AND the signer set is
    /// non-empty unless this is a permissionless crank.
    ///
    /// `verify` alone is deliberately weaker: it passes an empty signer list
    /// trivially, because there is nothing to check. That makes the empty-signer rule
    /// live only at the ingress (`serve::driver::submit`) while the consensus
    /// gate (`Block::verify_txs`) was blind to it — one rule in two places
    /// with two different strengths. This is the single rule both use.
    pub fn is_authenticated(&self, chain_id: &str) -> bool {
        if self.signers.is_empty() && !is_permissionless(&self.tx) {
            return false;
        }
        self.verify(chain_id)
    }

    /// Verify every claimed signer actually signed this transaction
    /// envelope's digest (`id`, bound to `chain_id`): `signatures[i]`
    /// must be a valid Ed25519 signature by `signers[i]`. An empty signer
    /// list verifies trivially — see `is_authenticated`, which is what
    /// untrusted input must be held to.
    pub fn verify(&self, chain_id: &str) -> bool {
        use ed25519_dalek::{Signature, Verifier, VerifyingKey};
        if self.signers.len() != self.signatures.len() {
            return false;
        }
        let Ok(digest) = self.id(chain_id) else { return false };
        self.signers.iter().zip(&self.signatures).all(|(key, sig)| {
            #[cfg(test)]
            VERIFIED.with(|n| n.set(n.get() + 1));
            let Ok(vk) = VerifyingKey::from_bytes(key) else { return false };
            let Ok(sig) = Signature::from_slice(sig) else { return false };
            vk.verify(&digest, &sig).is_ok()
        })
    }
}

#[cfg(test)]
thread_local! {
    /// Signatures `SignedTx::verify` has checked on this thread: what a probe
    /// reads to say a refusal came before any curve operation.
    pub(crate) static VERIFIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Dev-cluster founder entropy: `[i+1; 16]`, the published harness
/// convention behind each founder's BIP39 recovery phrase.
pub fn dev_entropy(i: u8) -> [u8; 16] {
    [i.wrapping_add(1); 16]
}

/// Founder `i`'s 12-word recovery phrase. Printed by the dev launchers so
/// a first-run user restores a founder exactly like any real identity —
/// there is no in-app impersonation path.
pub fn dev_phrase(i: u8) -> String {
    bip39::Mnemonic::from_entropy(&dev_entropy(i))
        .expect("16-byte entropy is valid")
        .to_string()
}

/// Founder `i`'s Ed25519 secret: the first 32 bytes of the BIP39 seed of
/// their dev phrase (empty passphrase) — the same derivation the client's
/// restore-from-phrase flow performs.
pub fn dev_secret(i: u8) -> [u8; 32] {
    let mnemonic = bip39::Mnemonic::from_entropy(&dev_entropy(i)).expect("16-byte entropy is valid");
    let seed = mnemonic.to_seed("");
    let mut out = [0u8; 32];
    out.copy_from_slice(&seed[..32]);
    out
}

/// Dev validator `i`'s CONSENSUS secret — the key its engine signs votes with,
/// and never the key its member row signs obligations with.
///
/// Not a BIP39 phrase, deliberately: a consensus key is never restored into a
/// wallet, and giving it one would invite exactly the mistake the separation
/// exists to prevent. Derived from its own domain string so it can never
/// collide with a `dev_secret`, and published on the same terms — `is_dev_key`
/// refuses both on any chain that is not the dev chain.
pub fn dev_consensus_secret(i: u8) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(DEV_CONSENSUS_DOMAIN);
    h.update([i]);
    h.finalize().into()
}

/// Public key for a 32-byte Ed25519 secret.
pub fn pubkey_of(secret: &[u8; 32]) -> Key {
    use ed25519_dalek::SigningKey;
    SigningKey::from_bytes(secret).verifying_key().to_bytes()
}

/// Sign a transaction with the given secrets (test/dev helper): produces a
/// full envelope (`nonce`, `not_after_epoch`, `signers`, `signatures`) that
/// `verify` accepts under `chain_id`.
pub fn sign_tx(
    chain_id: &str,
    tx: Tx,
    nonce: [u8; 16],
    not_after_epoch: u64,
    secrets: &[[u8; 32]],
) -> Result<SignedTx, CodecError> {
    use ed25519_dalek::{Signer, SigningKey};
    let digest = tx_digest(chain_id, &tx, &nonce, not_after_epoch)?;
    let mut signers = Vec::with_capacity(secrets.len());
    let mut signatures = Vec::with_capacity(secrets.len());
    for secret in secrets {
        let sk = SigningKey::from_bytes(secret);
        signers.push(sk.verifying_key().to_bytes());
        signatures.push(sk.sign(&digest).to_bytes().to_vec());
    }
    Ok(SignedTx { tx, nonce, not_after_epoch, signers, signatures })
}

impl Block {
    /// True iff every transaction in the block is authenticated to the same
    /// standard the ingress applies (`SignedTx::is_authenticated`: real
    /// signatures from every claimed signer, and no empty signer set outside
    /// the permissionless cranks).
    ///
    /// A validator must check this on any block it did not build itself —
    /// blocks it builds come from `mempool`, already ingress-verified — BEFORE
    /// VOTING FOR IT, not merely before committing it. Consensus agrees on
    /// ORDER, not on the authenticity of what's inside, so a validator that
    /// votes for a block its own commit path will refuse ends up signing a
    /// quorum certificate for a value that never becomes the ledger — see
    /// `engine_malachite::screen` for what that costs. The engine screens at
    /// exactly that point (`engine_malachite::reassemble_proposal_part`), and
    /// the commit path (`Replica::commit_block`) re-checks as the backstop.
    pub fn verify_txs(&self, chain_id: &str) -> bool {
        self.txs.iter().all(|stx| stx.is_authenticated(chain_id))
    }

    /// Every `f64` in every transaction is a finite number
    /// (`Tx::amounts_finite`): what the engine's JSON codec can write and read
    /// back.
    pub fn amounts_finite(&self) -> bool {
        self.txs.iter().all(|stx| stx.tx.amounts_finite())
    }

    pub fn encode(&self) -> Result<Vec<u8>, CodecError> {
        edet_state::codec::encode(self).map_err(|e| CodecError::Encode(e.to_string()))
    }

    pub fn decode(bytes: &[u8]) -> Result<Block, CodecError> {
        edet_state::codec::decode(bytes).map_err(|e| CodecError::Decode(e.to_string()))
    }

    pub fn hash(&self) -> Result<[u8; 32], CodecError> {
        Ok(sha256(&self.encode()?))
    }
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().into()
}

/// The state commitment: the Merkle state root
/// (`edet_state::root::state_root`, spec in
/// the paper's §Implementation). Every replica at the same height
/// must produce the same value, and it is what a signed commit certifies.
///
/// It is not `sha256(codec::encode(state))`. That answers the agreement
/// question and nothing else. The root answers the same question at the same
/// cost per block, and additionally supports proving ONE record to somebody
/// holding neither the ledger nor any secret — which is what makes it worth
/// anchoring publicly, and why it is the same 32 bytes in the same
/// place rather than a second commitment alongside: two roots, one certified
/// by the validators and one published, would be two things that can
/// disagree.
pub fn state_hash(state: &edet_state::State) -> Result<[u8; 32], CodecError> {
    edet_state::root::state_root(state).map_err(|e| CodecError::Encode(e.0))
}

pub fn hex32(h: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in h {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}

pub fn unhex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod permissionless_tests {
    use super::*;
    use edet_state::types::{Party, ProposalKind};

    /// **One list.** The transitions the ingress admits without a signer and
    /// the transitions whose refusal the ledger forgets are the same function,
    /// so the two cannot drift apart — `RotateFinalize` was on one list and
    /// not the other, and a keyless refusal was a durable write.
    #[test]
    fn the_ingress_and_the_ledger_agree_on_which_transitions_arrive_unsigned() {
        let every = vec![
            Tx::RegisterGuardians { member: 0, guardians: vec![], threshold: 1, veto_window_epochs: 1 },
            Tx::RotateRequest { member: 0, new_keys: vec![] },
            Tx::RotateVeto { member: 0 },
            Tx::RotateFinalize { member: 0 },
            Tx::SetConsensusKey { member: 0, key: None, proof: [0u8; 64] },
            Tx::DeclareSeed { member: 0, seed: 1.0 },
            Tx::Exit { member: 0 },
            Tx::Stay { member: 0 },
            Tx::ListBeneficiaries { supporter: 0, entries: vec![] },
            Tx::Sale {
                seller: Party::Member(0),
                buyer: Party::Member(1),
                amount: 1.0,
                maturity_epochs: 1,
                arb: None,
                offline: None,
            },
            Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Member(0),
                amount: 1.0,
                maturity_epochs: 1,
                arb: None,
                offline: None,
            },
            Tx::repayment(0, 1, 1.0),
            Tx::Extend { contract: 0, new_maturity_epoch: 1 },
            Tx::MarkExpired { contract: 0 },
            Tx::ArbAttest { contract: 0, arbiter: 0, amount: 1.0 },
            Tx::Propose { author: 0, kind: ProposalKind::Suspend { member: 1 } },
            Tx::Assent { member: 0, proposal: 0 },
            Tx::ForfeitBonds { member: 0 },
        ];
        let mut cranks = 0;
        for tx in every {
            assert_eq!(is_permissionless(&tx), edet_state::bond::is_permissionless(&tx), "{tx:?}");
            cranks += usize::from(is_permissionless(&tx));
        }
        assert_eq!(cranks, 3, "MarkExpired, ForfeitBonds and RotateFinalize, and nothing else");
    }
}

#[cfg(test)]
mod boundary_tests {
    use super::*;
    use edet_kernel::constants::{epoch_at, EPOCH_SECS};

    /// **No block an honest voter admits ends a day before that voter's
    /// midnight**, over every second of the day's last stretch and the
    /// fastest time the screen admits at each, not over one round instant.
    /// `epoch_at` is monotone, so the fastest admissible time is the worst
    /// case; one second past it is refused.
    #[test]
    fn no_admissible_block_time_closes_a_day_before_the_voters_midnight() {
        let day = 20_000;
        let midnight = (day + 1) * EPOCH_SECS;
        for honest in midnight - MAX_FUTURE_SKEW_SECS - 120..midnight {
            let fastest = honest + MAX_FUTURE_SKEW_SECS;
            assert!(time_is_plausible(fastest, honest));
            assert!(!time_is_plausible(fastest + 1, honest));
            assert_eq!(epoch_at(fastest), day, "a voter at {honest} admitted a block that closed day {day}");
        }
        assert_eq!(epoch_at(midnight + edet_kernel::constants::EPOCH_OFFSET_SECS), day + 1, "and the day does end");
    }

    /// **No block an honest voter admits is dated more than a day back**, so
    /// the block resuming a halt turns at most one paused day into a run one,
    /// and only where the chain resumes inside the window after a day begins:
    /// over every second from a day's first to past the window, the oldest
    /// time the screen admits falls on the day before exactly while inside
    /// it, never two days back, and one second older is refused.
    #[test]
    fn the_oldest_admissible_block_time_reaches_back_a_day_only_inside_the_window() {
        let day = 20_000;
        let start = edet_kernel::constants::epoch_start(day);
        for honest in start..start + MAX_PAST_SKEW_SECS + 120 {
            let oldest = honest - MAX_PAST_SKEW_SECS;
            assert!(time_is_fresh(oldest, honest));
            assert!(!time_is_fresh(oldest - 1, honest));
            let back = day - epoch_at(oldest);
            let inside = honest < start + MAX_PAST_SKEW_SECS;
            assert_eq!(back, u64::from(inside), "a voter at {honest} admitted {oldest}, {back} day(s) back");
        }
    }
}

#[cfg(test)]
mod shape_tests {
    use super::*;
    use edet_state::types::Party;

    /// An envelope of `signers` claimed signers whose signature bytes look like
    /// signatures: the shape rules read no signature, and the bytes they weigh
    /// are what matters.
    pub(crate) fn weighed(n: u64, signers: usize) -> SignedTx {
        let keys: Vec<Key> = (0..signers)
            .map(|i| sha256(&[n.to_le_bytes(), (i as u64).to_le_bytes()].concat()))
            .collect();
        let signatures = keys.iter().map(|k| [sha256(k), sha256(&sha256(k))].concat()).collect();
        SignedTx {
            tx: Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Member(0),
                amount: 40.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            nonce: counter_nonce(n),
            not_after_epoch: 30,
            signers: keys,
            signatures,
        }
    }

    /// A guardian listing naming `ids` ids, which weighs eight bytes an id.
    pub(crate) fn listing(ids: usize) -> Tx {
        Tx::RegisterGuardians {
            member: 0,
            guardians: (0..ids as u64).map(|i| 1 + i % 4).collect(),
            threshold: 2,
            veto_window_epochs: edet_kernel::constants::VETO_WINDOW_EPOCHS,
        }
    }

    fn block_of(txs: Vec<SignedTx>) -> Block {
        Block { height: 1, time_secs: 1, app_hash: [0; 32], txs }
    }

    /// **A block is bounded in bytes, and one envelope in its own**, over the
    /// whole run up to the bound and one past it, not at one size. 512 sales of
    /// 32 signers were 1,747,512 bytes, a block the proposer re-offered at
    /// every turn and no voter could take.
    ///
    /// Mutation that bites: drop the `bytes > MAX_BLOCK_BYTES` refusal from
    /// `shape_validity`, or the `MAX_TX_BYTES` one from `envelope_bytes`.
    #[test]
    fn a_block_is_bounded_in_bytes_and_one_envelope_in_its_own() {
        // A two-party sale is 294 bytes, so an honest full block of them is
        // about 150 KB; and the arithmetic the proposer's budget sums is the
        // encoding's.
        assert_eq!(envelope_bytes(&weighed(0, 2)), Ok(294));
        let few = block_of((0..3).map(|n| weighed(n, 2 + n as usize)).collect());
        let summed: usize = few.txs.iter().map(|t| envelope_bytes(t).unwrap()).sum();
        assert_eq!(few.encode().unwrap().len(), BLOCK_HEADER_BYTES + summed);

        // A listing of a thousand ids and four signers, about 8.4 KB an
        // envelope: the block takes them to its bound and refuses the next
        // one, at the index that passed it.
        let mut txs = Vec::new();
        let mut bytes = BLOCK_HEADER_BYTES;
        for n in 0.. {
            let tx = SignedTx { tx: listing(1_000), ..weighed(n, 4) };
            let size = envelope_bytes(&tx).expect("a thousand ids fit one envelope");
            if bytes + size > MAX_BLOCK_BYTES {
                txs.push(tx);
                break;
            }
            bytes += size;
            txs.push(tx);
            assert_eq!(shape_validity(&block_of(txs.clone())), Ok(()), "{} envelopes, {bytes} bytes", txs.len());
        }
        let over = txs.len() - 1;
        assert!(over < MAX_TXS_PER_BLOCK, "the bytes bind before the count: {over}");
        let block = block_of(txs);
        assert!(block.encode().unwrap().len() > MAX_BLOCK_BYTES);
        assert_eq!(shape_validity(&block), Err(BlockRefusal::TooManyBytes(over)));
        assert_eq!(
            deterministic_validity(&block, &State::default()),
            Err(BlockRefusal::TooManyBytes(over)),
            "and the commit path refuses what the screen refuses"
        );

        // One listing of 3,000 ids weighs 24 KB: refused alone and in a block.
        let heavy = SignedTx { tx: listing(3_000), ..weighed(9, 1) };
        let size = edet_state::codec::encode(&heavy).unwrap().len();
        assert_eq!(envelope_bytes(&heavy), Err(EnvelopeRefusal::TooLarge(size)));
        assert_eq!(
            shape_validity(&block_of(vec![weighed(1, 2), heavy])),
            Err(BlockRefusal::Envelope(1, EnvelopeRefusal::TooLarge(size)))
        );
        let light = SignedTx { tx: listing(1_000), ..weighed(9, 1) };
        assert!(envelope_bytes(&light).is_ok(), "a thousand ids is a heavy listing, and still one envelope");
    }

    /// **Every `f64` a transaction carries is asked, and only those**: each
    /// field that can hold an amount, a share, a ceiling or a dial's value is
    /// refused at NaN and at either infinity, alone in an envelope and in a
    /// block, and passes at a finite value. The JSON the engine logs values
    /// in writes such a number as `null` and cannot read it back.
    ///
    /// Mutation that bites: answer `true` for any one arm of
    /// `Tx::amounts_finite`.
    #[test]
    fn every_amount_a_transaction_carries_is_asked_to_be_finite() {
        use edet_state::types::{ArbTermsWire, ParamKey, ProposalKind};
        let carrying = |x: f64| -> Vec<Tx> {
            let sale = |amount, award_cap| Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Member(0),
                amount,
                maturity_epochs: 30,
                arb: Some(ArbTermsWire { arbiters: [2, 3].into(), quorum: 2, window_epochs: 30, award_cap }),
                offline: None,
            };
            vec![
                Tx::ListBeneficiaries { supporter: 0, entries: vec![(1, 0.5), (2, x)] },
                sale(x, 1.0),
                sale(1.0, x),
                Tx::DeclareSeed { member: 0, seed: x },
                Tx::ArbAttest { contract: 0, arbiter: 1, amount: x },
                Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::SeatFraction, value: x } },
                Tx::Propose { author: 0, kind: ProposalKind::SeedAmendment { amount: x } },
            ]
        };
        for (i, tx) in carrying(1.0).into_iter().enumerate() {
            assert!(tx.amounts_finite(), "field {i} at a finite value");
        }
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for (i, tx) in carrying(bad).into_iter().enumerate() {
                assert!(!tx.amounts_finite(), "field {i} at {bad}");
                let stx = SignedTx { tx, ..weighed(i as u64, 1) };
                assert_eq!(envelope_bytes(&stx), Err(EnvelopeRefusal::NotFinite));
                assert_eq!(
                    shape_validity(&block_of(vec![weighed(0, 2), stx])),
                    Err(BlockRefusal::Envelope(1, EnvelopeRefusal::NotFinite))
                );
            }
        }
    }

    /// **The signatures a block makes every voter verify are bounded where the
    /// voter verifies them**: thirty-two signers an envelope, and 2,048
    /// signatures a block, in every block as at the ingress. The ingress cap
    /// alone left a Byzantine proposer's own envelopes free to claim as many
    /// signers as fit, and the bytes alone let a block carry about 5,000
    /// signatures, every one verified before a vote.
    ///
    /// Mutation that bites: drop the signer cap from `envelope_bytes`, or the
    /// signature count from `shape_validity`.
    #[test]
    fn the_signatures_a_block_costs_a_voter_are_bounded_where_the_voter_checks_them() {
        assert_eq!(envelope_bytes(&weighed(0, MAX_SIGNERS_PER_TX)).map(|_| ()), Ok(()));
        let crowded = weighed(0, MAX_SIGNERS_PER_TX + 1);
        assert_eq!(envelope_bytes(&crowded), Err(EnvelopeRefusal::TooManySigners(MAX_SIGNERS_PER_TX + 1)));
        let unpaired = SignedTx { signatures: vec![vec![1; 64]; MAX_SIGNERS_PER_TX + 1], ..weighed(1, 2) };
        assert_eq!(envelope_bytes(&unpaired), Err(EnvelopeRefusal::TooManySigners(MAX_SIGNERS_PER_TX + 1)));
        assert_eq!(
            shape_validity(&block_of(vec![weighed(1, 2), crowded])),
            Err(BlockRefusal::Envelope(1, EnvelopeRefusal::TooManySigners(MAX_SIGNERS_PER_TX + 1)))
        );

        let full = MAX_SIGNATURES_PER_BLOCK / MAX_SIGNERS_PER_TX;
        let at_budget: Vec<SignedTx> = (0..full as u64).map(|n| weighed(n, MAX_SIGNERS_PER_TX)).collect();
        assert_eq!(shape_validity(&block_of(at_budget.clone())), Ok(()), "{full} envelopes of 32 signers");
        let mut over = at_budget;
        over.push(weighed(full as u64, 1));
        assert!(block_of(over.clone()).encode().unwrap().len() < MAX_BLOCK_BYTES, "inside the bytes");
        assert_eq!(shape_validity(&block_of(over.clone())), Err(BlockRefusal::TooManySignatures(full)));
        assert_eq!(
            deterministic_validity(&block_of(over), &State::default()),
            Err(BlockRefusal::TooManySignatures(full))
        );
    }

    /// A consensus key's registration carries a proof of possession, a curve
    /// operation for every node that applies it: **it counts with the
    /// signatures** against the block's budget. A retirement carries none.
    ///
    /// Mutation that bites: drop the `SetConsensusKey` arm of
    /// `Tx::curve_checks`; the registration weighs its signature alone.
    #[test]
    fn a_consensus_keys_proof_counts_against_the_blocks_signature_budget() {
        let registration = |key: Option<[u8; 32]>| SignedTx {
            tx: Tx::SetConsensusKey { member: 0, key, proof: [1u8; 64] },
            nonce: counter_nonce(0),
            not_after_epoch: 100,
            signers: vec![[1u8; 32]],
            signatures: vec![vec![0u8; 64]],
        };
        assert_eq!(signature_work(&registration(Some([2u8; 32]))), 2, "the member's signature and the key's proof");
        assert_eq!(signature_work(&registration(None)), 1, "a retirement proves nothing");
    }

    /// A corridor crank signs nothing and carries its evidence's attestations,
    /// each a curve operation for every voter: **they count with the
    /// signatures** against the block's budget, so a block of cranks that
    /// carry more than the budget is refused as a block of signers is.
    ///
    /// Mutation that bites: count only `stx.signatures` in `signature_work`;
    /// the block of cranks passes.
    #[test]
    fn the_attestations_of_a_corridor_crank_count_against_the_blocks_signature_budget() {
        use edet_state::types::Evidence;
        let attested = |n: u64, attestations: usize| SignedTx {
            tx: Tx::CorridorSettle {
                partner: "edet-peer".into(),
                evidence: Evidence {
                    path: format!("/corridor/edet-dev/mirrors?from={n}&limit=1"),
                    body: vec![0; 64],
                    nonce: [0; 16],
                    attestations: (0..attestations).map(|i| ([i as u8; 32], 1, [1u8; 64])).collect(),
                },
            },
            nonce: counter_nonce(n),
            not_after_epoch: 100,
            signers: Vec::new(),
            signatures: Vec::new(),
        };
        let heavy = attested(0, 96);
        assert_eq!(signature_work(&heavy), 96, "no signer, ninety-six attestations");
        let full = MAX_SIGNATURES_PER_BLOCK / 96;
        let at_budget: Vec<SignedTx> = (0..full as u64).map(|n| attested(n, 96)).collect();
        assert_eq!(shape_validity(&block_of(at_budget.clone())), Ok(()), "{full} cranks of 96 attestations");
        let mut over = at_budget;
        over.push(attested(full as u64, 96));
        assert!(block_of(over.clone()).encode().unwrap().len() < MAX_BLOCK_BYTES, "inside the bytes");
        assert_eq!(shape_validity(&block_of(over)), Err(BlockRefusal::TooManySignatures(full)));
        // Signers and attestations are one budget.
        let mut mixed: Vec<SignedTx> = (0..full as u64).map(|n| attested(n, 96)).collect();
        let left = MAX_SIGNATURES_PER_BLOCK - full * 96;
        mixed.push(weighed(7, left));
        assert_eq!(shape_validity(&block_of(mixed.clone())), Ok(()), "{left} signers fill the rest exactly");
        mixed.push(weighed(8, 1));
        assert_eq!(shape_validity(&block_of(mixed)), Err(BlockRefusal::TooManySignatures(full + 1)));
    }
}

#[cfg(all(test, feature = "serve"))]
mod admission_tests {
    use super::*;
    use crate::serve::{dev_genesis, NodeCore};
    use edet_state::types::Party;

    fn sale(n: u64, not_after_epoch: u64) -> SignedTx {
        let tx = Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 40.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        };
        sign_tx(DEV_CHAIN_ID, tx, counter_nonce(n), not_after_epoch, &[dev_secret(0), dev_secret(1)]).expect("sign")
    }

    /// **What a block may never carry never enters a mempool**: an envelope
    /// above the bytes one may weigh, and a window past the longest `apply`
    /// admits, refused at the ingress beside the same envelopes inside both
    /// bounds. A listing of 3,000 ids is 24 KB in the consensus encoding and
    /// 9 KB of JSON, inside the transport's 64 KiB; a window of `u64::MAX` was
    /// queued and offered at every turn, since only a CLOSED window is evicted.
    ///
    /// Mutation that bites: drop either half of the refusal at the top of
    /// `NodeCore::submit`; the heavy listing or the far window is queued.
    #[test]
    fn an_envelope_no_block_may_carry_is_refused_at_the_ingress() {
        let mut core = NodeCore::new(0, dev_genesis(5));
        let epoch = core.replica.state.epoch;
        let longest = epoch + edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS;
        let signed = |tx: Tx, n: u64| sign_tx(DEV_CHAIN_ID, tx, counter_nonce(n), longest, &[dev_secret(0)]).unwrap();

        // Each named as what refused it (`serve::refusal`).
        use crate::serve::refusal::ET_ING_TOO_LARGE;
        use edet_state::errors::{ET_CTR_BAD_AMOUNT, ET_TX_WINDOW_TOO_LONG};
        let heavy = signed(shape_tests::listing(3_000), 1);
        assert!(envelope_bytes(&heavy).is_err());
        assert_eq!(core.submit(heavy), Err(ET_ING_TOO_LARGE), "an envelope above the bytes one may weigh is refused");
        assert_eq!(core.submit(signed(shape_tests::listing(4), 2)), Ok(()), "the same listing of four ids is queued");

        assert_eq!(core.submit(sale(3, u64::MAX)), Err(ET_TX_WINDOW_TOO_LONG), "a window that never closes is refused");
        assert_eq!(core.submit(sale(4, longest + 1)), Err(ET_TX_WINDOW_TOO_LONG), "and one a day past the longest");
        assert_eq!(core.submit(sale(5, longest)), Ok(()), "the longest window is queued");
        assert_eq!(core.mempool.len(), 2);

        // An amount that is not a number: JSON cannot carry one in, but an
        // embedder submitting in process can.
        let seed = |x: f64, n| signed(Tx::DeclareSeed { member: 0, seed: x }, n);
        assert_eq!(core.submit(seed(f64::NAN, 6)), Err(ET_CTR_BAD_AMOUNT), "a seed of NaN is refused");
        assert_eq!(core.submit(seed(f64::INFINITY, 7)), Err(ET_CTR_BAD_AMOUNT), "and of infinity");
        assert_eq!(core.submit(seed(1_000.0, 8)), Ok(()), "a lowered seed is queued");
    }

    /// Queue 512 envelopes shaped by `shape` from as many parties (the share
    /// one signer holds is not what this measures), then propose and commit
    /// batches until the queue is empty: how many blocks it took, each held to
    /// what every voter holds a block to.
    fn drain(core: &mut NodeCore, shape: impl Fn(u64) -> SignedTx) -> u64 {
        for n in 0..MAX_TXS_PER_BLOCK as u64 {
            let mut tx = shape(n);
            tx.signers[..2].copy_from_slice(&[pubkey_of(&dev_secret(0)), pubkey_of(&dev_secret(1))]);
            assert!(core.mempool.push_as(tx, n.to_le_bytes().to_vec()));
        }
        let mut blocks = 0;
        let mut proposed = 0;
        while !core.mempool.is_empty() {
            let batch = core.proposable_batch(MAX_TXS_PER_BLOCK);
            assert!(!batch.is_empty(), "block {blocks}: a queue of good envelopes yields a batch");
            let block = Block { height: blocks + 1, time_secs: 1, app_hash: [0; 32], txs: batch };
            assert_eq!(deterministic_validity(&block, &core.replica.state), Ok(()), "block {blocks}");
            proposed += block.txs.len();
            core.mempool.remove_committed(&block);
            blocks += 1;
        }
        assert_eq!(proposed, MAX_TXS_PER_BLOCK, "every envelope reached a block");
        blocks
    }

    /// **The proposer's batch is bounded as every voter bounds a block, and a
    /// flood drains block by block**, the probe of members posting 512 sales
    /// of 32 signers, and 512 naming a panel of 1,900 arbiters each: the batch
    /// was the 512 (1,747,512 bytes; 7,965,744), which every voter refuses and
    /// the proposer offered again at every turn, so no height decided again.
    /// Each batch now holds what the voter's validity rule takes, and the
    /// floods drain in the blocks their signatures (2,048 a block) and their
    /// bytes (512 KiB) need.
    ///
    /// Mutation that bites: drop the `MAX_BLOCK_BYTES` budget from
    /// `proposable_batch`, and the panels' first batch passes it; drop the
    /// signature budget, and the signers' first batch passes theirs.
    #[test]
    fn a_flood_of_heavy_envelopes_is_proposed_in_blocks_every_voter_takes() {
        let mut core = NodeCore::new(0, dev_genesis(5));
        let signers = drain(&mut core, |n| shape_tests::weighed(n, MAX_SIGNERS_PER_TX));
        assert_eq!(
            signers as usize,
            MAX_TXS_PER_BLOCK * MAX_SIGNERS_PER_TX / MAX_SIGNATURES_PER_BLOCK,
            "32 signers an envelope drain at the signature budget"
        );
        let panel = |n| {
            let mut tx = shape_tests::weighed(n, 2);
            if let Tx::Sale { arb, .. } = &mut tx.tx {
                *arb = Some(edet_state::types::ArbTermsWire {
                    arbiters: (0..1_900).collect(),
                    quorum: 1,
                    window_epochs: 30,
                    award_cap: 1.0,
                });
            }
            tx
        };
        let size = envelope_bytes(&panel(0)).unwrap();
        let panels = drain(&mut core, panel);
        let per_block = (MAX_BLOCK_BYTES - BLOCK_HEADER_BYTES) / size;
        assert_eq!(panels, MAX_TXS_PER_BLOCK.div_ceil(per_block) as u64, "{size} bytes an envelope drain at the bytes");
    }
}
