//! The edet-owned Malachite `Context` (`--features malachite`).
//!
//! Implements `malachitebft_core_types::Context` directly instead of
//! reusing `malachitebft_test::TestContext` — the scaffold `engine_malachite`
//! would compile against — because `TestContext`'s `Value`/`ProposalPart`
//! cannot carry an edet `Block` (the paper's §Implementation).
//! Types, Ed25519 signing,
//! proposer selection) and quorum equivalence (
//! `ValidatorSet::from_state`/`build`); `engine_malachite::run` is
//! now wired against these types — everything here is exercised by that
//! file's handlers, still only compile-checked and in-process-unit-tested
//! (`--features malachite`), never by a running networked node.
//!
//! Vendored trait shapes this was written against:
//! `~/.cargo/git/checkouts/malachite-*/code/crates/core-types/src/{context,
//! signing,certificate,proposal_part,vote,proposal,validator_set,height,
//! value}.rs` (the pinned commit).

use std::fmt;

use async_trait::async_trait;
use ed25519_dalek::{Signer, SigningKey, Verifier, VerifyingKey};
use malachitebft_core_types::{
    Context, LinearTimeouts, NilOrVal, Proposal as ProposalTrait, ProposalPart as ProposalPartTrait, Round,
    SignedExtension, SignedMessage, SigningScheme, Validator as ValidatorTrait, ValidatorProof,
    ValidatorSet as ValidatorSetTrait, Value as ValueTrait, Vote as VoteTrait, VoteExtensionScope, VoteType,
    VotingPower,
};
use malachitebft_signing::{
    Error as SigningError, Signer as ConsensusSigner, VerificationResult, Verifier as ConsensusVerifier,
};
use serde::{Deserialize, Serialize};

use edet_state::types::{Key, MemberId};
use edet_state::State;

use crate::block::{hex32, sha256, Block, CodecError};

// ---------------------------------------------------------------------------
// Height
// ---------------------------------------------------------------------------

/// Thin wrapper over `u64`, matching `Replica.height` (`replica.rs`) — the
/// height Malachite is about to decide is `replica.height + 1` .
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EdetHeight(pub u64);

impl EdetHeight {
    pub const fn new(height: u64) -> Self {
        Self(height)
    }

    pub const fn as_u64(&self) -> u64 {
        self.0
    }
}

impl fmt::Display for EdetHeight {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl malachitebft_core_types::Height for EdetHeight {
    const ZERO: Self = Self(0);
    const INITIAL: Self = Self(1);

    /// Saturating, because upstream does this arithmetic on heights a PEER
    /// names: value sync walks a response's certificates from its
    /// `start_height`, and computes its end, before checking either against
    /// what was requested (`sync/src/handle.rs`). A plain `+` panics under
    /// the release profile's `overflow-checks` at `u64::MAX`, and a panic in
    /// the sync actor is a node that never syncs again. Saturated, the walk
    /// finishes and the range check refuses the response.
    fn increment_by(&self, n: u64) -> Self {
        Self(self.0.saturating_add(n))
    }

    fn decrement_by(&self, n: u64) -> Option<Self> {
        self.0.checked_sub(n).map(Self)
    }

    fn as_u64(&self) -> u64 {
        self.0
    }
}

// ---------------------------------------------------------------------------
// Address
// ---------------------------------------------------------------------------

/// A validator's address IS its member id — never a hash of a signing key.
/// Members rotate keys (`Member.pending_rotation`), and a key-derived address
/// would silently orphan a validator's vote/proposal history across a
/// rotation: bind to a stable id, never to a mutable key hash. This is a
/// newtype over `MemberId` rather than a literal
/// `type Address = MemberId` only because Rust's orphan rules forbid
/// implementing a foreign trait (`Address`) for a foreign type alias (`u64`);
/// the bits carried are exactly the member id either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EdetAddress(pub MemberId);

impl fmt::Display for EdetAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl malachitebft_core_types::Address for EdetAddress {}

// ---------------------------------------------------------------------------
// Value / ValueId
// ---------------------------------------------------------------------------

/// The full SHA-256 block hash — not `engine_malachite::devnet_value`'s
/// truncated 8-byte id, which that file's own doc comment already flags as
/// "not collision-safe for production" .
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EdetValueId(pub [u8; 32]);

impl fmt::Display for EdetValueId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", hex32(&self.0))
    }
}

/// The value Malachite reaches consensus on: the block plus its id. `id` is
/// carried by votes (small, `Copy`); `block` is what a proposer streams and a
/// replica ultimately commits (`Replica::commit_block`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EdetValue {
    pub id: EdetValueId,
    pub block: Block,
}

impl EdetValue {
    /// Hash `block` (`Block::hash`, already the full-SHA-256 primitive used
    /// elsewhere in this crate) and pair it with itself.
    pub fn from_block(block: Block) -> Result<Self, CodecError> {
        let id = EdetValueId(block.hash()?);
        Ok(Self { id, block })
    }
}

// `Block`/`SignedTx` carry no `PartialEq`/`Ord` (they hold `Vec<u8>` signature
// material nobody has ever needed to compare or order); `EdetValue`'s
// identity for consensus purposes is exactly `id`, which is already a
// collision-resistant hash of `block`, so ordering/equality by `id` alone is
// sound and is what lets `EdetValue` satisfy `Value`'s `Ord` bound cheaply.
impl PartialEq for EdetValue {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl Eq for EdetValue {}
impl PartialOrd for EdetValue {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for EdetValue {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.id.cmp(&other.id)
    }
}

impl ValueTrait for EdetValue {
    type Id = EdetValueId;

    fn id(&self) -> EdetValueId {
        self.id
    }
}

// ---------------------------------------------------------------------------
// ProposalPart
// ---------------------------------------------------------------------------

/// A bytes-carrying proposal part — what `malachitebft_test::ProposalPart`
/// cannot express (its `Data` variant factors a bare `u64`). `Chunk` is
/// a slice of `Block::encode()`; a proposer streams `Init`, then `Chunk`s,
/// then `Fin` (the reassembly hash), per `GetValue`'s handler-completion plan
/// (not implemented by this file, which stops at the type).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EdetProposalPart {
    Init { height: EdetHeight, round: Round, pol_round: Round, proposer: EdetAddress },
    Chunk { seq: u32, bytes: Vec<u8> },
    Fin { block_hash: [u8; 32] },
}

impl ProposalPartTrait<EdetContext> for EdetProposalPart {
    fn is_first(&self) -> bool {
        matches!(self, Self::Init { .. })
    }

    fn is_last(&self) -> bool {
        matches!(self, Self::Fin { .. })
    }
}

// ---------------------------------------------------------------------------
// Vote
// ---------------------------------------------------------------------------

/// A prevote or precommit. `extension` is never populated in practice
/// (`Extension = ()`, no vote extensions in scope) and is excluded from
/// the signed/encoded payload (`#[serde(skip)]`) — `SignedMessage` itself
/// carries no `serde` impl at all (vendored `signed_message.rs`), so a field
/// of that type could not derive `Serialize` regardless.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EdetVote {
    pub vote_type: VoteType,
    pub height: EdetHeight,
    pub round: Round,
    pub value_id: NilOrVal<EdetValueId>,
    pub address: EdetAddress,
    #[serde(skip)]
    pub extension: Option<SignedExtension<EdetContext>>,
}

impl VoteTrait<EdetContext> for EdetVote {
    fn height(&self) -> EdetHeight {
        self.height
    }

    fn round(&self) -> Round {
        self.round
    }

    fn value(&self) -> &NilOrVal<EdetValueId> {
        &self.value_id
    }

    fn take_value(self) -> NilOrVal<EdetValueId> {
        self.value_id
    }

    fn vote_type(&self) -> VoteType {
        self.vote_type
    }

    fn validator_address(&self) -> &EdetAddress {
        &self.address
    }

    fn extension(&self) -> Option<&SignedExtension<EdetContext>> {
        self.extension.as_ref()
    }

    fn take_extension(&mut self) -> Option<SignedExtension<EdetContext>> {
        self.extension.take()
    }

    fn extend(self, extension: SignedExtension<EdetContext>) -> Self {
        Self { extension: Some(extension), ..self }
    }
}

// ---------------------------------------------------------------------------
// Proposal
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EdetProposal {
    pub height: EdetHeight,
    pub round: Round,
    pub value: EdetValue,
    pub pol_round: Round,
    pub address: EdetAddress,
}

impl ProposalTrait<EdetContext> for EdetProposal {
    fn height(&self) -> EdetHeight {
        self.height
    }

    fn round(&self) -> Round {
        self.round
    }

    fn value(&self) -> &EdetValue {
        &self.value
    }

    fn take_value(self) -> EdetValue {
        self.value
    }

    fn pol_round(&self) -> Round {
        self.pol_round
    }

    fn validator_address(&self) -> &EdetAddress {
        &self.address
    }
}

// ---------------------------------------------------------------------------
// Validator / ValidatorSet
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EdetValidator {
    pub address: EdetAddress,
    pub public_key: VerifyingKey,
    pub power: VotingPower,
}

impl ValidatorTrait<EdetContext> for EdetValidator {
    fn address(&self) -> &EdetAddress {
        &self.address
    }

    fn public_key(&self) -> &VerifyingKey {
        &self.public_key
    }

    fn voting_power(&self) -> VotingPower {
        self.power
    }
}

/// Built from `edet_state::State`: a power map joined against each validator's
/// CONSENSUS key as the ledger holds it. A member's economic keys
/// (`Member::keys`) are never read here: a validator's consensus key is not
/// its member key (`Tx::SetConsensusKey`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EdetValidatorSet {
    /// Sorted per the `ValidatorSet` trait's documented contract
    /// (`validator_set.rs`): power descending, then address ascending. This
    /// is the order `EdetContext::select_proposer` indexes into (round 0 by
    /// power-sized slot, a later round by position), and it coincides with plain ascending `MemberId` order whenever
    /// every validator has equal power — true of every dev-genesis cluster
    /// (`dev_genesis` seats every founder at power 1).
    validators: Vec<EdetValidator>,
}

impl EdetValidatorSet {
    /// # Panics
    /// If `validators` is empty — matches `malachitebft_test::ValidatorSet`'s
    /// documented precondition; an empty validator set cannot decide. Every
    /// path that can reach this from live state now goes through `build`,
    /// which refuses (`Err`, not a smaller `Self`) before ever calling this,
    /// so the panic is reachable only by a direct, non-empty-by-construction
    /// caller passing an empty `Vec` explicitly (there are none in this
    /// crate) — kept as a loud precondition rather than silently accepting
    /// `[]`, matching the upstream contract this type stands in for.
    pub fn new(mut validators: Vec<EdetValidator>) -> Self {
        assert!(!validators.is_empty(), "a validator set must not be empty");
        validators.sort_by(|a, b| b.power.cmp(&a.power).then_with(|| a.address.cmp(&b.address)));
        Self { validators }
    }

    /// The set `state` names: `state.validators`, each with its current
    /// consensus key. It is the set that decides the height after the block
    /// that left `state` (`Replica::live_validator_set`).
    pub fn from_state(state: &State) -> Result<Self, ValidatorSetError> {
        Self::build(state, &state.validators)
    }

    /// Joins an explicit power map against the consensus keys `state` holds.
    ///
    /// Used to `filter_map` away any entry whose member lookup or key
    /// parse failed, silently returning a SMALLER set — which silently
    /// LOWERS the quorum threshold (`ThresholdParams` is computed against
    /// whatever set this returns), a fail-open shape in a place that must
    /// fail closed. Now returns `Err` and constructs nothing instead: every
    /// caller either refuses to advance (`engine_malachite`'s handlers) or
    /// propagates the error, but none of them ever certifies against a
    /// quorum smaller than what governance actually configured.
    pub fn build(
        state: &State,
        validators: &std::collections::BTreeMap<MemberId, u64>,
    ) -> Result<Self, ValidatorSetError> {
        if validators.is_empty() {
            return Err(ValidatorSetError::Empty);
        }
        let mut built = Vec::with_capacity(validators.len());
        let mut total: u64 = 0;
        for (&id, &power) in validators {
            // The same ceiling the ledger enforces on a governed power
            // change (`edet_state::apply`, `k::MAX_VALIDATOR_POWER`), applied again
            // here because a validator set does not only ever arrive from
            // this node's own ledger — `EdetApp::start` builds one straight
            // out of a genesis file this node did not author. Checking the
            // per-validator bound AND the running total is what makes
            // `total_voting_power`'s `u64` sum unreachable rather than merely
            // saturating: the total is the number every quorum threshold is a
            // fraction of.
            if power > edet_kernel::constants::MAX_VALIDATOR_POWER {
                return Err(ValidatorSetError::PowerTooLarge(id));
            }
            total = total.checked_add(power).ok_or(ValidatorSetError::TotalPowerOverflow)?;
            // The key here is the CONSENSUS key: a validator signs votes with
            // a key that lives on its host, never with the member key that
            // signs its obligations. A validator holding none is refused by
            // the ledger in both directions (`ET-VAL-004`), so this fails
            // CLOSED rather than returning a smaller set: a shorter set is a
            // lower quorum.
            let key = state
                .members
                .get(&id)
                .ok_or(ValidatorSetError::MissingMember(id))?
                .consensus_key
                .ok_or(ValidatorSetError::MissingConsensusKey(id))?;
            let public_key = VerifyingKey::from_bytes(&key).map_err(|_| ValidatorSetError::UnparseableKey(id))?;
            built.push(EdetValidator { address: EdetAddress(id), public_key, power });
        }
        // `built` is non-empty (same length as `validators`, checked above)
        // and every entry succeeded, so `new`'s precondition holds.
        Ok(Self::new(built))
    }
}

/// Why `EdetValidatorSet::build` could not construct a set. Three
/// distinguishable causes, each meaningfully different to a caller deciding
/// what to do next:
/// - `Empty`: the power map itself had no entries. Should be unreachable
///   once every validator-removal site in `edet_state::apply` enforces
///   `MIN_VALIDATORS`, but `build` does not trust that invariant blindly —
///   it fails closed rather than assuming.
/// - `MissingConsensusKey`: it resolves to a member who runs no validator.
/// - `MissingMember`: an address in the power map does not resolve to a
///   member in `state.members`, or that member has no signing key at all.
///   Both mean the same thing to a verifier — there is no key to check a
///   signature against — so they share a variant.
/// - `UnparseableKey`: the member has a key, but its bytes are not a valid
///   Ed25519 public key.
/// - `PowerTooLarge` / `TotalPowerOverflow`: a validator's voting power
///   is past `k::MAX_VALIDATOR_POWER`, or the set's total does not fit the
///   `u64` `total_voting_power` sums into. Distinguished because they point
///   at different mistakes — one entry written wrong, versus a set that is
///   individually legal but collectively out of range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidatorSetError {
    Empty,
    MissingMember(MemberId),
    /// The member exists and has registered no consensus key. Distinguished
    /// from `MissingMember` because it is an operator's configuration error
    /// rather than a corrupt set, and because the ledger refuses to create it
    /// (`ET-VAL-004`) — reaching it means a genesis file that never passed
    /// `genesis_state`, or a state this build did not produce.
    MissingConsensusKey(MemberId),
    UnparseableKey(MemberId),
    PowerTooLarge(MemberId),
    TotalPowerOverflow,
}

impl fmt::Display for ValidatorSetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ValidatorSetError::Empty => write!(f, "validator power map is empty"),
            ValidatorSetError::MissingMember(id) => {
                write!(f, "validator {id} has no known member record or signing key")
            }
            ValidatorSetError::MissingConsensusKey(id) => {
                write!(
                    f,
                    "validator {id} has registered no consensus key, so no certificate can be verified against it"
                )
            }
            ValidatorSetError::UnparseableKey(id) => write!(f, "validator {id}'s signing key does not parse"),
            ValidatorSetError::PowerTooLarge(id) => write!(
                f,
                "validator {id}'s voting power is above the maximum {} — consensus sums the whole set into one u64",
                edet_kernel::constants::MAX_VALIDATOR_POWER
            ),
            ValidatorSetError::TotalPowerOverflow => {
                write!(f, "the validator set's total voting power does not fit a u64")
            }
        }
    }
}

impl std::error::Error for ValidatorSetError {}

impl ValidatorSetTrait<EdetContext> for EdetValidatorSet {
    fn count(&self) -> usize {
        self.validators.len()
    }

    /// Saturating, never a plain `sum()`. `VotingPower` is a `u64` and a
    /// wrapped total is a SAFETY break, not a crash: every quorum threshold
    /// (`ThresholdParams`) is a fraction of this number, so a total that
    /// wrapped to a small value makes quorum satisfiable by a fraction of the
    /// real power — a validator set that overflows would certify blocks a
    /// minority signed. Saturating fails the other way (an unreachable
    /// threshold, so nothing decides), which is the direction a consensus
    /// sum must fail in.
    ///
    /// `build` refuses such a set outright (`ValidatorSetError::PowerTooLarge`
    /// / `TotalPowerOverflow`), so on every set this crate constructs from a
    /// ledger or a genesis file the saturation is unreachable — it is the
    /// backstop for a set handed to `new` directly, not the primary gate.
    /// That ordering matters because saturation alone is not safe either:
    /// `ThresholdParam::is_met` multiplies the weight by 3 and panics on
    /// overflow (vendored `threshold.rs`), so a saturated total halts the
    /// node rather than certifying anything — loud, but still a halt. Not
    /// building the set is the only outcome that is neither a false quorum
    /// nor a crash.
    fn total_voting_power(&self) -> VotingPower {
        self.validators.iter().fold(0u64, |acc, v| acc.saturating_add(v.power))
    }

    fn get_by_address(&self, address: &EdetAddress) -> Option<&EdetValidator> {
        self.validators.iter().find(|v| &v.address == address)
    }

    fn get_by_index(&self, index: usize) -> Option<&EdetValidator> {
        self.validators.get(index)
    }
}

// ---------------------------------------------------------------------------
// Signing
// ---------------------------------------------------------------------------

/// Raw 64-byte Ed25519 signature bytes. A newtype (rather than
/// `ed25519_dalek::Signature` directly) because `SigningScheme::Signature`
/// requires `Ord`, which `ed25519_dalek::Signature` does not implement;
/// `[u8; 64]` does (array trait impls are generic over length). No `serde`
/// derive: serde's array impl only covers `[T; 0..=32]` — `engine_malachite`'s
/// `StoredCertificate` carries this as a plain `Vec<u8>` instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct EdetSignature(pub [u8; 64]);

#[derive(Debug)]
pub struct SignatureDecodeError(String);

impl fmt::Display for SignatureDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid signature: {}", self.0)
    }
}

/// Ed25519 over `ed25519-dalek`, the same crate (and, via `sign_bytes`'s
/// sha256(codec::encode(..)) convention, the same digest scheme) `SignedTx::verify`
/// already uses (`block.rs:80-91`) — a validator's consensus key and its
/// tx-signing key can be, but need not be, the same key material.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EdetSigningScheme;

impl SigningScheme for EdetSigningScheme {
    type DecodingError = SignatureDecodeError;
    type Signature = EdetSignature;
    type PublicKey = VerifyingKey;
    type PrivateKey = SigningKey;

    fn decode_signature(bytes: &[u8]) -> Result<EdetSignature, SignatureDecodeError> {
        let arr: [u8; 64] = bytes
            .try_into()
            .map_err(|_| SignatureDecodeError(format!("expected 64 bytes, got {}", bytes.len())))?;
        Ok(EdetSignature(arr))
    }

    fn encode_signature(signature: &EdetSignature) -> Vec<u8> {
        signature.0.to_vec()
    }

    fn decode_public_key(bytes: &[u8]) -> Result<VerifyingKey, SignatureDecodeError> {
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| SignatureDecodeError(format!("expected a 32-byte public key, got {}", bytes.len())))?;
        VerifyingKey::from_bytes(&arr).map_err(|e| SignatureDecodeError(format!("not an Ed25519 public key: {e}")))
    }

    fn encode_public_key(public_key: &VerifyingKey) -> Vec<u8> {
        public_key.to_bytes().to_vec()
    }
}

/// Per-message-type domain tags, mirroring `crate::block::TX_DOMAIN`'s
/// role for transactions: a `sha256(domain || ...)` prefix removes any
/// question of a signed payload of one kind being reinterpreted as another.
/// `EdetVote` and `EdetProposal` share no fields that would make a
/// cross-type collision easy to construct today, but tagging is a two-line
/// change that removes the question entirely rather than leaving it for an
/// auditor to (correctly) refuse to reason about. `VOTE_EXTENSION_DOMAIN`
/// covers `Extension = ()`, never exercised by a real consensus flow
/// (`ExtendVote`/`VerifyVoteExtension` are no-ops in `engine_malachite::run`)
/// but still tagged, over its whole scope, so every signing method goes
/// through the identical scheme.
///
/// The one preimage that is NOT a tagged digest is upstream's
/// Proof-of-Validator (`sign_validator_proof`), whose bytes the protocol fixes
/// ("PoV", then the length-prefixed key and peer id). It cannot collide with
/// anything below: every one of those is a 32-byte SHA-256 digest, and the
/// proof is only ever signed by a held key that IS the 32-byte key it names,
/// so its preimage is at least 43 bytes long.
pub(crate) const VOTE_DOMAIN: &[u8] = b"edet-vote-v1";
pub(crate) const PROPOSAL_DOMAIN: &[u8] = b"edet-proposal-v1";
pub(crate) const VOTE_EXTENSION_DOMAIN: &[u8] = b"edet-vote-ext-v2";

/// Digest a signable payload exactly like `crate::block::tx_digest`'s scheme:
/// SHA-256 over `domain || len(chain_id) as u64 LE || chain_id ||
/// codec::encode(value)`. The domain tag separates this message TYPE from
/// every other signable type in the system (including transactions —
/// `crate::block::TX_DOMAIN` is a distinct tag); the chain id stops a
/// signature produced for one edet network from verifying on another, the
/// same reason `tx_digest` binds to it. `expect` is safe here — every type
/// signed through this provider (`EdetVote`, `EdetProposal`,
/// `EdetProposalPart`) is a plain, finite data structure with a total
/// `Serialize` impl; the only way `edet_state::codec::encode` fails for such a type
/// is a writer I/O error, which cannot happen serializing into a `Vec`.
fn sign_bytes<T: Serialize>(domain: &[u8], chain_id: &str, value: &T) -> [u8; 32] {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(domain);
    bytes.extend_from_slice(&(chain_id.len() as u64).to_le_bytes());
    bytes.extend_from_slice(chain_id.as_bytes());
    let payload = edet_state::codec::encode(value).expect("engine_context signable types always encode");
    bytes.extend_from_slice(&payload);
    sha256(&bytes)
}

/// A validator's consensus-message signing key, together with the chain id
/// every message it signs or verifies is bound to. Holds the private
/// key in-process; the `Verifier` methods take the signer's
/// public key explicitly (from the `ValidatorSet`), so any node can verify
/// anyone else's messages without holding their key — but every node must
/// agree on `chain_id`, or two honest validators on the same genesis would
/// compute different digests for the identical message.
pub struct EdetSigningProvider {
    signing_key: SigningKey,
    chain_id: String,
    /// The keys a VALIDATOR holds and the ledger's word on which one counts at
    /// a height. `None` for a provider that only verifies, or a harness that
    /// signs with one key for ever.
    ring: Option<std::sync::Arc<KeyRing>>,
}

/// **Every consensus key this validator holds, and which one the ledger names
/// at each height.**
///
/// A rotation (`Tx::SetConsensusKey`) takes effect at the height after the
/// block that carried it, while the node is running. A node that signs with the
/// key it booted with goes on signing with a key the set no longer lists: every
/// vote it casts is dropped by every peer and by itself (upstream re-verifies
/// a node's own vote before counting it), and the validator is silent until an
/// operator restarts it on the new key at the right moment. So each vote and
/// proposal is signed with whichever held key the set live at ITS height names:
/// the switch happens at the height the ledger says, on no clock of the
/// operator's.
///
/// The keys are the home's `priv_validator_key.json`, which is also the
/// transport identity and so never changes under a running node, and a
/// staged `next_validator_key.json`, read again whenever the ledger names a
/// key this ring does not hold — an operator stages the new key with
/// `keygen`, signs the rotation, and restarts nothing.
///
/// A key the ledger names and this node does not hold is logged once and
/// the primary signs anyway: that vote verifies nowhere, which is the same
/// silence as refusing to sign, without handing upstream an error it would
/// treat as fatal.
pub struct KeyRing {
    own: MemberId,
    keys: std::sync::Mutex<Vec<SigningKey>>,
    staged: Option<std::path::PathBuf>,
    /// The ledger's consensus key for this validator at the height consensus
    /// decides next, with that height (`publish`): `None` before the first.
    named: std::sync::Mutex<Option<(u64, Option<Key>)>>,
    warned: std::sync::Mutex<Option<Key>>,
}

impl KeyRing {
    pub fn new(own: MemberId, keys: Vec<SigningKey>, staged: Option<std::path::PathBuf>) -> Self {
        KeyRing {
            own,
            keys: std::sync::Mutex::new(keys),
            staged,
            named: std::sync::Mutex::new(None),
            warned: std::sync::Mutex::new(None),
        }
    }

    /// **The key the ledger names for this validator at `height`, the height
    /// consensus decides next**: the key the set live there names for its
    /// address, which every peer verifies its votes against, `None` where the
    /// set names none (no power, or no set to be had). Published once the
    /// replica opens, before the engine can ask for a signature, and by every
    /// commit, under the lock that committed the block below it
    /// (`Running::on_decided`); every signature reads it here, never under
    /// that lock, which a copy of the whole ledger holds for as long as the
    /// copy takes. A height other than the one published names nothing: a key
    /// for it would be a guess.
    pub fn publish(&self, height: u64, key: Option<Key>) {
        *self.named.lock().unwrap_or_else(|e| e.into_inner()) = Some((height, key));
    }

    /// What `publish` last said for `height`, and nothing for another.
    fn named_at(&self, height: u64) -> Option<Key> {
        match *self.named.lock().unwrap_or_else(|e| e.into_inner()) {
            Some((h, key)) if h == height => key,
            _ => None,
        }
    }

    /// The public halves this ring holds now.
    pub fn publics(&self) -> Vec<Key> {
        self.keys
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|k| k.verifying_key().to_bytes())
            .collect()
    }

    fn find(&self, wanted: &Key) -> Option<SigningKey> {
        self.keys
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|k| k.verifying_key().to_bytes() == *wanted)
            .cloned()
    }

    /// Read the staged key file, if there is one this ring does not hold yet.
    /// Held to the same mode rule as the primary: a key another account could
    /// read is refused, loudly, never used.
    fn load_staged(&self) {
        let Some(path) = &self.staged else { return };
        if !path.exists() {
            return;
        }
        if let Err(e) = crate::engine_node::refuse_permissive_key_file(path) {
            say!("not loading the staged consensus key: {e}");
            return;
        }
        let parsed = std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|raw| {
            serde_json::from_str::<crate::engine_node::EdetPrivateKeyFile>(&raw).map_err(|e| e.to_string())
        });
        match parsed {
            Ok(file) => {
                let key = SigningKey::from_bytes(&file.secret);
                let mut keys = self.keys.lock().unwrap_or_else(|e| e.into_inner());
                if !keys.iter().any(|k| k.verifying_key() == key.verifying_key()) {
                    keys.push(key);
                }
            }
            Err(e) => say!("not loading the staged consensus key {}: {e}", path.display()),
        }
    }

    /// Sign an answer's digest (`crate::attest`), or a post to a peer's
    /// `/p2p/*` (`crate::serve::p2p_digest`), with the key the ledger names at
    /// consensus height `height`, or nothing where it names none this ring
    /// holds. Never the primary as a fallback, unlike a vote: an attestation
    /// under a key the set does not list is one no wallet can place, and a
    /// post under one is refused by every peer.
    pub fn attest(&self, height: u64, digest: &[u8; 32]) -> Option<(Key, [u8; 64])> {
        let k = self.key_at(height)?;
        Some((k.verifying_key().to_bytes(), k.sign(digest).to_bytes()))
    }

    /// **The same digest signed by every OTHER key this ring holds**
    /// (`crate::attest::PRIOR_HEADER`): after a rotation, the key it moved
    /// from, which a partner's record may still name. Empty where the ring
    /// holds one key, at most `attest::MAX_PRIOR`.
    pub fn attest_prior(&self, height: u64, digest: &[u8; 32]) -> Vec<(Key, [u8; 64])> {
        let named = self.key_at(height).map(|k| k.verifying_key().to_bytes());
        self.keys
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|k| Some(k.verifying_key().to_bytes()) != named)
            .take(crate::attest::MAX_PRIOR)
            .map(|k| (k.verifying_key().to_bytes(), k.sign(digest).to_bytes()))
            .collect()
    }

    /// **A viewer credential's bytes signed with the key the ledger names at
    /// `height`**, for the corridor service's reads of a partner
    /// (`crate::attest::ReadSigner`); `None` where it names none this ring
    /// holds, and for any message that is not a credential: a consensus key
    /// signs digests of 32 bytes for consensus and attestations, and a
    /// credential's text, opening with its domain tag, is never one of them.
    pub fn sign_read(&self, height: u64, message: &[u8]) -> Option<(Key, [u8; 64])> {
        let tag = crate::serve::VIEWER_DOMAIN.as_bytes();
        if message.len() <= tag.len() || !message.starts_with(tag) || message[tag.len()] != b'\n' {
            return None;
        }
        let k = self.key_at(height)?;
        Some((k.verifying_key().to_bytes(), k.sign(message).to_bytes()))
    }

    /// **The key the ledger names at `height`, where this ring holds it**
    /// (staged or loaded): what this node signs with there, asked without
    /// signing anything.
    pub fn key_named(&self, height: u64) -> Option<Key> {
        self.key_at(height).map(|k| k.verifying_key().to_bytes())
    }

    /// **Does this ring hold `key`?** The keys it has loaded, and nothing read
    /// from disk: this answers a credential's claim before its signature is
    /// checked, for whoever sent it, and a staged key the ledger names is
    /// loaded by the first attestation under it, which is how a wallet learns
    /// of the key it binds to.
    pub fn holds(&self, key: &Key) -> bool {
        self.keys
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|k| k.verifying_key().to_bytes() == *key)
    }

    /// The X25519 exchange for a submission sealed to `to`
    /// (`crate::serve::sealed`): a wallet seals what it submits to the
    /// consensus key that attested its last attested read from this node, a key
    /// this ring holds — the primary, or the staged one a rotation names, read
    /// on a miss like a signature's. The secret never leaves the ring; `None`
    /// where it holds no such key.
    pub fn agree(&self, to: &Key, epk: &[u8; 32]) -> Option<[u8; 32]> {
        let k = self.find(to).or_else(|| {
            self.load_staged();
            self.find(to)
        })?;
        crate::serve::sealed::agree(&k, epk)
    }

    /// The key to sign a message at `height` with, or `None` for the primary.
    fn key_at(&self, height: u64) -> Option<SigningKey> {
        let wanted = self.named_at(height)?;
        if let Some(k) = self.find(&wanted) {
            return Some(k);
        }
        self.load_staged();
        if let Some(k) = self.find(&wanted) {
            say!(
                "validator {}: signing from height {height} with the staged consensus key {}, which the ledger now \
                 names",
                self.own,
                hex32(&wanted)
            );
            return Some(k);
        }
        let mut warned = self.warned.lock().unwrap_or_else(|e| e.into_inner());
        if *warned != Some(wanted) {
            *warned = Some(wanted);
            say!(
                "validator {}: the ledger names consensus key {} at height {height} and this node holds no such key \
                 — its votes count nowhere until that key is staged as next_validator_key.json",
                self.own,
                hex32(&wanted)
            );
        }
        None
    }
}

impl EdetSigningProvider {
    pub fn new(signing_key: SigningKey, chain_id: String) -> Self {
        Self { signing_key, chain_id, ring: None }
    }

    /// A validator's signer: `signing_key` is the primary, `ring` decides per
    /// height.
    pub fn with_ring(signing_key: SigningKey, chain_id: String, ring: std::sync::Arc<KeyRing>) -> Self {
        Self { signing_key, chain_id, ring: Some(ring) }
    }

    /// Publish to the ring, where there is one, the key `set` names for the
    /// ring's validator at `height`, the set live there (`KeyRing::publish`).
    pub fn publish_named(&self, height: u64, set: &EdetValidatorSet) {
        if let Some(ring) = &self.ring {
            ring.publish(height, set.get_by_address(&EdetAddress(ring.own)).map(|v| v.public_key.to_bytes()));
        }
    }

    pub fn public_key(&self) -> VerifyingKey {
        self.signing_key.verifying_key()
    }

    /// The held key whose public half is `public`: the primary, or one the
    /// ring holds.
    fn held(&self, public: &[u8]) -> Option<SigningKey> {
        if self.signing_key.verifying_key().as_bytes().as_slice() == public {
            return Some(self.signing_key.clone());
        }
        let wanted: Key = public.try_into().ok()?;
        self.ring.as_ref().and_then(|r| r.find(&wanted))
    }

    /// Sign `digest` with the key the ledger names at `height`.
    fn sign_at(&self, height: u64, digest: &[u8; 32]) -> EdetSignature {
        match self.ring.as_ref().and_then(|r| r.key_at(height)) {
            Some(k) => EdetSignature(k.sign(digest).to_bytes()),
            None => EdetSignature(self.signing_key.sign(digest).to_bytes()),
        }
    }
}

/// Every method is `async` on the trait and synchronous in fact: Ed25519 over
/// a digest yields nothing, and the `Result` is always `Ok` — this provider
/// has no failure of its own to report, and a signature that does not verify
/// is `VerificationResult::Invalid`, never an error. A held key never declines,
/// so a vote and a proposal are always `Some`: upstream's abstention is for a
/// remote signer that may answer "not this one".
#[async_trait]
impl ConsensusSigner<EdetContext> for EdetSigningProvider {
    async fn sign_vote(&self, vote: EdetVote) -> Result<Option<SignedMessage<EdetContext, EdetVote>>, SigningError> {
        let digest = sign_bytes(VOTE_DOMAIN, &self.chain_id, &vote);
        let signature = self.sign_at(vote.height.as_u64(), &digest);
        Ok(Some(SignedMessage::new(vote, signature)))
    }

    async fn sign_proposal(
        &self,
        proposal: EdetProposal,
    ) -> Result<Option<SignedMessage<EdetContext, EdetProposal>>, SigningError> {
        let digest = sign_bytes(PROPOSAL_DOMAIN, &self.chain_id, &proposal);
        let signature = self.sign_at(proposal.height.as_u64(), &digest);
        Ok(Some(SignedMessage::new(proposal, signature)))
    }

    async fn sign_vote_extension(
        &self,
        scope: VoteExtensionScope<EdetContext>,
        extension: (),
    ) -> Result<SignedMessage<EdetContext, ()>, SigningError> {
        // `Extension = ()`: no vote extensions in scope. Signs its scope so
        // the trait is satisfiable; never exercised by a real consensus flow
        // (`ExtendVote`/`VerifyVoteExtension` are no-ops in
        // `engine_malachite::run`).
        let digest = sign_bytes(VOTE_EXTENSION_DOMAIN, &self.chain_id, &extension_preimage(&scope, &extension));
        let signature = self.sign_at(scope.height.as_u64(), &digest);
        Ok(SignedMessage::new(extension, signature))
    }

    /// Upstream's Proof-of-Validator: this node's consensus key vouching for
    /// its transport identity, over the preimage the protocol fixes. Signed by
    /// the held key that IS `public_key`, never by another: a proof over one
    /// key signed by a second verifies nowhere.
    async fn sign_validator_proof(
        &self,
        public_key: Vec<u8>,
        peer_id: Vec<u8>,
    ) -> Result<ValidatorProof<EdetContext>, SigningError> {
        let key = self.held(&public_key).ok_or_else(|| {
            SigningError::from_source(format!(
                "asked to vouch with a consensus key this node does not hold ({} bytes)",
                public_key.len()
            ))
        })?;
        let signature = EdetSignature(
            key.sign(&ValidatorProof::<EdetContext>::signing_bytes(&public_key, &peer_id))
                .to_bytes(),
        );
        Ok(ValidatorProof::new(public_key, peer_id, signature))
    }
}

#[async_trait]
impl ConsensusVerifier<EdetContext> for EdetSigningProvider {
    async fn verify_signed_vote(
        &self,
        vote: &EdetVote,
        signature: &EdetSignature,
        public_key: &VerifyingKey,
    ) -> Result<VerificationResult, SigningError> {
        Ok(VerificationResult::from_bool(verify_ed25519(
            sign_bytes(VOTE_DOMAIN, &self.chain_id, vote),
            signature,
            public_key,
        )))
    }

    async fn verify_signed_proposal(
        &self,
        proposal: &EdetProposal,
        signature: &EdetSignature,
        public_key: &VerifyingKey,
    ) -> Result<VerificationResult, SigningError> {
        Ok(VerificationResult::from_bool(verify_ed25519(
            sign_bytes(PROPOSAL_DOMAIN, &self.chain_id, proposal),
            signature,
            public_key,
        )))
    }

    async fn verify_signed_vote_extension(
        &self,
        scope: &VoteExtensionScope<EdetContext>,
        extension: &(),
        signature: &EdetSignature,
        public_key: &VerifyingKey,
    ) -> Result<VerificationResult, SigningError> {
        Ok(VerificationResult::from_bool(verify_ed25519(
            sign_bytes(VOTE_EXTENSION_DOMAIN, &self.chain_id, &extension_preimage(scope, extension)),
            signature,
            public_key,
        )))
    }

    async fn verify_validator_proof(
        &self,
        proof: &ValidatorProof<EdetContext>,
    ) -> Result<VerificationResult, SigningError> {
        let valid = EdetSigningScheme::decode_public_key(&proof.public_key)
            .ok()
            .and_then(|key| {
                let sig = ed25519_dalek::Signature::from_slice(&proof.signature.0).ok()?;
                Some(key.verify(&proof.preimage(), &sig).is_ok())
            })
            .unwrap_or(false);
        Ok(VerificationResult::from_bool(valid))
    }
}

/// What a vote extension's signature covers: the precommit it rides on, and
/// the extension. Every field is fixed-width or length-prefixed by the codec,
/// so no two scopes encode alike.
fn extension_preimage(
    scope: &VoteExtensionScope<EdetContext>,
    extension: &(),
) -> (EdetHeight, Round, EdetValueId, EdetAddress, ()) {
    (scope.height, scope.round, scope.value_id, scope.validator_address, *extension)
}

fn verify_ed25519(digest: [u8; 32], signature: &EdetSignature, public_key: &VerifyingKey) -> bool {
    let Ok(sig) = ed25519_dalek::Signature::from_slice(&signature.0) else { return false };
    public_key.verify(&digest, &sig).is_ok()
}

// ---------------------------------------------------------------------------
// Context
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct EdetContext {
    /// **Harness-only** (`EDET_WITHHOLD_PRECOMMITS`, refused at boot by a
    /// release build on a real chain): the validator whose precommits for a
    /// value are cast as nil instead. Its prevotes stand, so it joins a polka,
    /// and no precommit of its ever supports a value, which is a validator
    /// withholding the vote that would commit one (`tests/malachite_byzantine_vote.rs`).
    /// Asked of the votes this node builds as its own alone: a certificate is
    /// verified by rebuilding the votes of the validators that signed it, each
    /// under its own address, and those are never rewritten.
    withhold_precommits: Option<EdetAddress>,
}

impl EdetContext {
    /// This context with `address`'s precommits for a value cast as nil.
    pub fn withholding_precommits_of(address: EdetAddress) -> Self {
        EdetContext { withhold_precommits: Some(address) }
    }
}

impl Context for EdetContext {
    type Address = EdetAddress;
    type Height = EdetHeight;
    type ProposalPart = EdetProposalPart;
    type Proposal = EdetProposal;
    type Validator = EdetValidator;
    type ValidatorSet = EdetValidatorSet;
    type Value = EdetValue;
    type Vote = EdetVote;
    type Extension = ();
    type SigningScheme = EdetSigningScheme;
    type Timeouts = LinearTimeouts;

    /// **Round 0 is power-weighted, a later round moves to the next validator.**
    /// Walks the CometBFT-ordered list (`EdetValidatorSet::new` — power
    /// descending, then address ascending; every node builds and iterates that
    /// same order, so every node lands on the same proposer). Round 0 picks
    /// whichever validator's power-weighted "slot" contains `height % total`: a
    /// validator with power 1000 owns 1000 of the `total_voting_power()` slots
    /// and so proposes the first round of roughly 1000x as many heights as one
    /// with power 1 — quorum is power-weighted
    /// (`ThresholdParams`/`verify_commit_certificate`), and so are proposal
    /// rights, and therefore censorship resistance and ordering power. Round
    /// `r` is the validator `r` places after round 0's in that list, wrapping:
    /// the NEXT VALIDATOR BY POSITION, never the next slot.
    ///
    /// **Why a later round does not walk slots.** The slots of one validator
    /// are consecutive, and so were the rounds of one height under a rule that
    /// moved a slot a round: a validator that proposes nothing (stopped, cut
    /// off, slow) cost as many consecutive failed rounds as its power, each a
    /// propose timeout and a precommit timeout longer than the last, six
    /// minutes for twenty-three. Moving by position costs it exactly one round
    /// a height whatever its power, and names every validator within `count`
    /// rounds, so a height always reaches a live proposer within as many rounds
    /// as there are stopped validators in a row of the list.
    ///
    /// This is deliberately NOT CometBFT's incremental-priority algorithm
    /// (`accum += power` every round, highest-priority proposes, then
    /// `accum -= total`), which keeps per-validator priority state across
    /// heights and gives better short-run fairness (no validator can be
    /// unlucky for long). This scheme is stateless — a pure function of
    /// `(height, round, validator_set)` — which is what makes it trivial for
    /// every node to agree on without persisting or gossiping any selector
    /// state; long-run fairness is preserved by the power-weighted slot
    /// widths even though short-run luck is not smoothed.
    ///
    /// Reduces EXACTLY to `(height + round) % n` when every validator has
    /// power 1 (every dev-genesis cluster and every chain of power-1
    /// validators): `total == n`, round 0 names index `height % n`, and a later
    /// round the index after it — so such a chain proposes as it did under the
    /// rule this replaces. This is asserted directly in
    /// `select_proposer_is_round_robin_when_powers_are_uniform`, which is
    /// unchanged.
    fn select_proposer<'a>(
        &self,
        validator_set: &'a EdetValidatorSet,
        height: EdetHeight,
        round: Round,
    ) -> &'a EdetValidator {
        assert!(validator_set.count() > 0, "select_proposer requires a non-empty validator set");
        assert!(round.is_defined(), "select_proposer is only ever called with a concrete round");

        let total = validator_set.total_voting_power();
        // Guarded rather than panicking: `total == 0` can only happen if
        // every validator in the set carries power 0, which `edet_state::apply`'s
        // `MIN_VALIDATORS` floor and `ValidatorPower`'s `power > 0` gate are
        // meant to make unreachable in practice — but this function has no
        // way to enforce that invariant itself, and a stateless selector
        // dividing by zero is a worse failure than falling back to the first
        // validator in canonical order.
        if total == 0 {
            return validator_set.get_by_index(0).expect("count() > 0 was just asserted above");
        }
        let count = validator_set.count();
        // Round 0: the validator whose slot holds `height % total`.
        let mut pos = height.as_u64() % total;
        let mut first = None;
        for index in 0..count {
            let v = validator_set.get_by_index(index).expect("index < count() is always in range");
            if pos < v.power {
                first = Some(index);
                break;
            }
            pos -= v.power;
        }
        // `pos < total` by construction (it is the result of `% total`) and the
        // loop subtracts exactly `total` across all validators, so some
        // validator's slot always contains `pos`. Kept as a defined fallback
        // rather than a `panic!`/`unreachable!` so a bug here degrades to
        // "round 0 is the top validator" instead of aborting the process.
        let first = first.unwrap_or(0);
        // Round `r`: `r` validators on, wrapping. `round` is defined, so
        // non-negative; the remainder keeps the sum far from overflow.
        let later = (round.as_i64() as u64 % count as u64) as usize;
        validator_set
            .get_by_index((first + later) % count)
            .expect("the index is reduced modulo count()")
    }

    fn new_proposal(
        &self,
        height: EdetHeight,
        round: Round,
        value: EdetValue,
        pol_round: Round,
        address: EdetAddress,
    ) -> EdetProposal {
        EdetProposal { height, round, value, pol_round, address }
    }

    fn new_prevote(
        &self,
        height: EdetHeight,
        round: Round,
        value_id: NilOrVal<EdetValueId>,
        address: EdetAddress,
    ) -> EdetVote {
        EdetVote { vote_type: VoteType::Prevote, height, round, value_id, address, extension: None }
    }

    fn new_precommit(
        &self,
        height: EdetHeight,
        round: Round,
        value_id: NilOrVal<EdetValueId>,
        address: EdetAddress,
    ) -> EdetVote {
        let value_id = if self.withhold_precommits == Some(address) { NilOrVal::Nil } else { value_id };
        EdetVote { vote_type: VoteType::Precommit, height, round, value_id, address, extension: None }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use malachitebft_core_types::ThresholdParam;

    use crate::block::{dev_secret, pubkey_of, Block, SignedTx};

    /// Same founding `serve::dev_genesis` performs (that function lives behind
    /// the `serve` feature, which this test binary doesn't enable) — `n`
    /// founders, each a real BIP39-derived key, each a genesis validator at
    /// power 1.
    fn founded_state(n: u8) -> State {
        let mut st = State::default();
        for i in 0..n {
            let key = pubkey_of(&dev_secret(i));
            let id = st.add_seed_member(vec![key], 25_000.0).expect("genesis member");
            st.set_consensus_key(id, crate::block::pubkey_of(&crate::block::dev_consensus_secret(id as u8)))
                .expect("consensus key");
            st.set_genesis_validator(id, 1).expect("genesis validator");
        }
        st
    }

    fn sample_block(height: u64) -> Block {
        // The parent-state commitment is immaterial to these codec/context
        // round-trip fixtures — they assert on encoding, never on validity —
        // so a zero hash keeps them honest about what they cover.
        Block { height, time_secs: height * 30, app_hash: [0u8; 32], txs: Vec::<SignedTx>::new() }
    }

    // --- round-trip encode/decode -------------------------------------

    #[test]
    fn height_round_trips() {
        let h = EdetHeight::new(42);
        let bytes = edet_state::codec::encode(&h).unwrap();
        let back: EdetHeight = edet_state::codec::decode(&bytes).unwrap();
        assert_eq!(h, back);
        assert_eq!(back.as_u64(), 42);
    }

    #[test]
    fn address_round_trips() {
        let a = EdetAddress(7);
        let bytes = edet_state::codec::encode(&a).unwrap();
        let back: EdetAddress = edet_state::codec::decode(&bytes).unwrap();
        assert_eq!(a, back);
    }

    #[test]
    fn value_round_trips() {
        let block = sample_block(1);
        let value = EdetValue::from_block(block.clone()).unwrap();
        // id is the full block hash, not a truncated devnet id .
        assert_eq!(value.id.0, block.hash().unwrap());

        let bytes = edet_state::codec::encode(&value).unwrap();
        let back: EdetValue = edet_state::codec::decode(&bytes).unwrap();
        assert_eq!(value, back);
        assert_eq!(back.block.height, 1);
    }

    #[test]
    fn proposal_part_round_trips() {
        let parts = vec![
            EdetProposalPart::Init {
                height: EdetHeight::new(1),
                round: Round::new(0),
                pol_round: Round::Nil,
                proposer: EdetAddress(0),
            },
            EdetProposalPart::Chunk { seq: 0, bytes: vec![1, 2, 3, 4] },
            EdetProposalPart::Fin { block_hash: [9u8; 32] },
        ];
        for part in parts {
            assert!(matches!(part, EdetProposalPart::Init { .. }) == part.is_first());
            assert!(matches!(part, EdetProposalPart::Fin { .. }) == part.is_last());
            let bytes = edet_state::codec::encode(&part).unwrap();
            let back: EdetProposalPart = edet_state::codec::decode(&bytes).unwrap();
            assert_eq!(part, back);
        }
    }

    #[test]
    fn vote_round_trips() {
        let vote = EdetVote {
            vote_type: VoteType::Precommit,
            height: EdetHeight::new(3),
            round: Round::new(1),
            value_id: NilOrVal::Val(EdetValueId([5u8; 32])),
            address: EdetAddress(2),
            extension: None,
        };
        let bytes = edet_state::codec::encode(&vote).unwrap();
        let back: EdetVote = edet_state::codec::decode(&bytes).unwrap();
        assert_eq!(vote, back);
    }

    #[test]
    fn proposal_round_trips() {
        let value = EdetValue::from_block(sample_block(5)).unwrap();
        let proposal = EdetProposal {
            height: EdetHeight::new(5),
            round: Round::new(0),
            value,
            pol_round: Round::Nil,
            address: EdetAddress(3),
        };
        let bytes = edet_state::codec::encode(&proposal).unwrap();
        let back: EdetProposal = edet_state::codec::decode(&bytes).unwrap();
        assert_eq!(proposal, back);
    }

    // --- sign+verify round-trip, tamper rejected ----------------------

    #[test]
    fn vote_sign_verify_round_trips_and_rejects_tampering() {
        let secret = dev_secret(0);
        let signing_key = SigningKey::from_bytes(&secret);
        let public_key = signing_key.verifying_key();
        let provider = EdetSigningProvider::new(signing_key, crate::block::DEV_CHAIN_ID.to_string());

        let vote = EdetVote {
            vote_type: VoteType::Prevote,
            height: EdetHeight::new(1),
            round: Round::new(0),
            value_id: NilOrVal::Val(EdetValueId([1u8; 32])),
            address: EdetAddress(0),
            extension: None,
        };

        let signed = futures::executor::block_on(provider.sign_vote(vote.clone()))
            .unwrap()
            .expect("a held key never declines");
        assert!(futures::executor::block_on(provider.verify_signed_vote(&vote, &signed.signature, &public_key))
            .unwrap()
            .is_valid());

        // Tampered signature byte.
        let mut bad_sig = signed.signature;
        bad_sig.0[0] ^= 0xFF;
        assert!(!futures::executor::block_on(provider.verify_signed_vote(&vote, &bad_sig, &public_key))
            .unwrap()
            .is_valid());

        // Tampered message (different value id) under the original signature.
        let mut tampered_vote = vote;
        tampered_vote.value_id = NilOrVal::Val(EdetValueId([2u8; 32]));
        assert!(!futures::executor::block_on(provider.verify_signed_vote(
            &tampered_vote,
            &signed.signature,
            &public_key
        ))
        .unwrap()
        .is_valid());

        // Wrong public key.
        let other_public = SigningKey::from_bytes(&dev_secret(1)).verifying_key();
        assert!(!futures::executor::block_on(provider.verify_signed_vote(
            &signed.message,
            &signed.signature,
            &other_public
        ))
        .unwrap()
        .is_valid());
    }

    #[test]
    fn proposal_sign_verify_round_trips_and_rejects_tampering() {
        let signing_key = SigningKey::from_bytes(&dev_secret(2));
        let public_key = signing_key.verifying_key();
        let provider = EdetSigningProvider::new(signing_key, crate::block::DEV_CHAIN_ID.to_string());

        let value = EdetValue::from_block(sample_block(1)).unwrap();
        let proposal = EdetProposal {
            height: EdetHeight::new(1),
            round: Round::new(0),
            value,
            pol_round: Round::Nil,
            address: EdetAddress(2),
        };

        let signed = futures::executor::block_on(provider.sign_proposal(proposal.clone()))
            .unwrap()
            .expect("a held key never declines");
        assert!(futures::executor::block_on(provider.verify_signed_proposal(
            &proposal,
            &signed.signature,
            &public_key
        ))
        .unwrap()
        .is_valid());

        let mut bad_sig = signed.signature;
        bad_sig.0[10] ^= 0x01;
        assert!(!futures::executor::block_on(provider.verify_signed_proposal(&proposal, &bad_sig, &public_key))
            .unwrap()
            .is_valid());

        let mut tampered = proposal;
        tampered.round = Round::new(9);
        assert!(!futures::executor::block_on(provider.verify_signed_proposal(
            &tampered,
            &signed.signature,
            &public_key
        ))
        .unwrap()
        .is_valid());
    }

    /// The Proof-of-Validator: this node's consensus key vouching for its
    /// transport identity. It verifies; the same proof over another peer id
    /// does not; and a node asked to vouch with a key it does not hold
    /// refuses rather than signing with the one it has.
    #[test]
    fn a_validator_proof_binds_the_held_key_to_its_peer_id() {
        let signing_key = SigningKey::from_bytes(&dev_secret(3));
        let public = signing_key.verifying_key().to_bytes().to_vec();
        let provider = EdetSigningProvider::new(signing_key, crate::block::DEV_CHAIN_ID.to_string());

        let proof =
            futures::executor::block_on(provider.sign_validator_proof(public.clone(), vec![1, 2, 3])).expect("signs");
        assert!(futures::executor::block_on(provider.verify_validator_proof(&proof))
            .unwrap()
            .is_valid());

        let moved = ValidatorProof::<EdetContext>::new(public, vec![1, 2, 4], proof.signature);
        assert!(!futures::executor::block_on(provider.verify_validator_proof(&moved))
            .unwrap()
            .is_valid());

        let stranger = SigningKey::from_bytes(&dev_secret(4)).verifying_key().to_bytes().to_vec();
        assert!(futures::executor::block_on(provider.sign_validator_proof(stranger, vec![1, 2, 3])).is_err());
    }

    // --- domain separation -----------------------------------------

    /// A vote signed under chain id "a" must not verify under chain id "b" —
    /// the same key material, the same message, different networks.
    #[test]
    fn a_vote_signature_does_not_verify_under_a_different_chain_id() {
        let signing_key = SigningKey::from_bytes(&dev_secret(4));
        let public_key = signing_key.verifying_key();
        let provider_a = EdetSigningProvider::new(signing_key, "chain-a".to_string());
        let signing_key_b = SigningKey::from_bytes(&dev_secret(4));
        let provider_b = EdetSigningProvider::new(signing_key_b, "chain-b".to_string());

        let vote = EdetVote {
            vote_type: VoteType::Precommit,
            height: EdetHeight::new(1),
            round: Round::new(0),
            value_id: NilOrVal::Val(EdetValueId([1u8; 32])),
            address: EdetAddress(0),
            extension: None,
        };
        let signed = futures::executor::block_on(provider_a.sign_vote(vote.clone()))
            .unwrap()
            .expect("a held key never declines");
        assert!(
            futures::executor::block_on(provider_a.verify_signed_vote(&vote, &signed.signature, &public_key))
                .unwrap()
                .is_valid(),
            "verifies under its own chain"
        );
        assert!(
            !futures::executor::block_on(provider_b.verify_signed_vote(&vote, &signed.signature, &public_key))
                .unwrap()
                .is_valid(),
            "PROVEN: a signature from chain-a must not verify under chain-b, even with the identical key and message"
        );
    }

    /// A vote signature must not verify as a proposal signature (and vice
    /// versa) — the per-type domain tag, not merely the encoded layout,
    /// removes any cross-type reinterpretation question.
    #[test]
    fn a_vote_signature_does_not_verify_as_a_proposal_signature() {
        let signing_key = SigningKey::from_bytes(&dev_secret(5));
        let public_key = signing_key.verifying_key();
        let provider = EdetSigningProvider::new(signing_key, crate::block::DEV_CHAIN_ID.to_string());

        let vote = EdetVote {
            vote_type: VoteType::Prevote,
            height: EdetHeight::new(2),
            round: Round::new(0),
            value_id: NilOrVal::Val(EdetValueId([7u8; 32])),
            address: EdetAddress(1),
            extension: None,
        };
        let signed_vote = futures::executor::block_on(provider.sign_vote(vote))
            .unwrap()
            .expect("a held key never declines");

        let value = EdetValue::from_block(sample_block(2)).unwrap();
        let proposal = EdetProposal {
            height: EdetHeight::new(2),
            round: Round::new(0),
            value,
            pol_round: Round::Nil,
            address: EdetAddress(1),
        };
        assert!(
            !futures::executor::block_on(provider.verify_signed_proposal(
                &proposal,
                &signed_vote.signature,
                &public_key
            ))
            .unwrap()
            .is_valid(),
            "PROVEN: a vote's signature must not verify as a signature over a proposal"
        );
    }

    // --- proposer selection is the documented round-robin --------------

    /// The rule `select_proposer` is specified to implement: plain
    /// round-robin over the validator set, advancing with both height and
    /// round so a failed round rotates to a different proposer.
    fn round_robin(height: u64, round: u64, n: u64) -> u64 {
        (height + round) % n
    }

    #[test]
    fn select_proposer_is_round_robin_when_powers_are_uniform() {
        let n = 5u8;
        let state = founded_state(n);
        let vset = EdetValidatorSet::from_state(&state).expect("a founded genesis state always builds");
        assert_eq!(vset.count(), n as usize);

        let ctx = EdetContext::default();
        for height in 1..=20u64 {
            for round in 0..=4u32 {
                let expected = round_robin(height, round as u64, n as u64);
                let got = ctx.select_proposer(&vset, EdetHeight::new(height), Round::new(round));
                assert_eq!(
                    got.address.0, expected,
                    "height={height} round={round}: expected proposer {expected}, got {}",
                    got.address.0
                );
            }
        }
    }

    /// A validator set holding `powers`, validator `i` at address `i`, so that
    /// the canonical order (power descending, then address ascending) is the
    /// order the powers are given in when they descend.
    fn set_of(powers: &[u64]) -> EdetValidatorSet {
        let key = ed25519_dalek::VerifyingKey::from_bytes(&pubkey_of(&dev_secret(0))).expect("dev key parses");
        EdetValidatorSet::new(
            powers
                .iter()
                .enumerate()
                .map(|(i, &power)| EdetValidator { address: EdetAddress(i as u64), public_key: key, power })
                .collect(),
        )
    }

    /// The power sets the rule is held to: the unequal seven, a uniform four of
    /// a hundred, and one validator at the ceiling beside small ones.
    fn rule_sets() -> Vec<Vec<u64>> {
        vec![
            vec![30, 20, 15, 12, 10, 8, 5],
            vec![100; 4],
            vec![edet_kernel::constants::MAX_VALIDATOR_POWER, 3, 2, 1],
            vec![7, 7, 3],
            vec![1, 1, 1, 1, 1],
        ]
    }

    /// The index in canonical order of the validator `select_proposer` names.
    fn proposer_index(vset: &EdetValidatorSet, height: u64, round: u32) -> usize {
        let named = EdetContext::default().select_proposer(vset, EdetHeight::new(height), Round::new(round));
        (0..vset.count())
            .find(|&i| vset.get_by_index(i).expect("in range").address == named.address)
            .expect("the proposer is a member of the set")
    }

    /// **A later round moves to the next validator by position, never to the
    /// next slot**, so a validator that proposes nothing costs ONE round a
    /// height whatever its power. Over the unequal seven, a uniform four, a
    /// set with a validator at the ceiling, and heights that include the
    /// largest the counter holds: the rounds of one height name `count`
    /// distinct validators, round `r + 1` is the validator after round `r`'s
    /// in canonical order, and every validator is named within `count` rounds.
    ///
    /// Mutation that bites: the slot rule (`(height + round) % total` walked
    /// through the power-sized slots). A validator of power 30 is then named
    /// for thirty rounds running, and the first assertion names the round it
    /// repeats in.
    #[test]
    fn a_later_round_names_the_next_validator_by_position_whatever_its_power() {
        let heights = (0..130u64).chain([1_000_003, u64::MAX - 7, u64::MAX]);
        for powers in rule_sets() {
            let vset = set_of(&powers);
            let n = vset.count();
            for height in heights.clone() {
                let named: Vec<usize> = (0..n as u32).map(|r| proposer_index(&vset, height, r)).collect();
                let distinct: std::collections::BTreeSet<usize> = named.iter().copied().collect();
                assert_eq!(distinct.len(), n, "powers {powers:?} height {height}: rounds 0..{n} name {named:?}");
                for (r, window) in named.windows(2).enumerate() {
                    assert_eq!(
                        window[1],
                        (window[0] + 1) % n,
                        "powers {powers:?} height {height}: round {} follows round {r}'s validator by position",
                        r + 1
                    );
                }
                // The rotation is the validators' own: round `n` is round 0's again.
                assert_eq!(proposer_index(&vset, height, n as u32), named[0]);
            }
        }
    }

    /// **Round 0 is the weighted layout**: over a full cycle of `total`
    /// consecutive heights, from any start, each validator proposes exactly as
    /// many first rounds as its power, in one unbroken run.
    ///
    /// Mutation that bites: weigh round 0 by count (`height % count`), and the
    /// validator of power 30 proposes a seventh of the heights.
    #[test]
    fn round_zero_names_each_validator_as_many_heights_as_its_power_over_a_cycle() {
        for powers in rule_sets() {
            let vset = set_of(&powers);
            let total: u64 = powers.iter().sum();
            for start in [0u64, 1, 77, 123_456_789] {
                let mut counts = vec![0u64; vset.count()];
                let mut runs = 0usize;
                let mut previous = None;
                for height in start..start + total {
                    let who = proposer_index(&vset, height, 0);
                    counts[who] += 1;
                    if previous != Some(who) {
                        runs += 1;
                    }
                    previous = Some(who);
                }
                let by_power: Vec<u64> = (0..vset.count())
                    .map(|i| vset.get_by_index(i).expect("in range").power)
                    .collect();
                assert_eq!(counts, by_power, "powers {powers:?} from height {start}");
                // One run each, but for the one that straddles the cycle's ends.
                assert!(runs <= vset.count() + 1, "powers {powers:?} from {start}: {runs} runs");
            }
        }
    }

    #[test]
    fn select_proposer_is_deterministic() {
        let state = founded_state(4);
        let vset = EdetValidatorSet::from_state(&state).expect("a founded genesis state always builds");
        let ctx = EdetContext::default();
        let a = ctx.select_proposer(&vset, EdetHeight::new(10), Round::new(2));
        let b = ctx.select_proposer(&vset, EdetHeight::new(10), Round::new(2));
        assert_eq!(a.address, b.address);
    }

    /// **A harness-only context casts its validator's precommits for a value
    /// as nil, and rewrites nothing else.** The votes of the others, rebuilt
    /// to check a certificate, are as they were signed; its prevote stands;
    /// an honest context rewrites nothing.
    ///
    /// Mutation that bites: drop the address test from `new_precommit` (the
    /// others' precommits are cast nil too, and every certificate it checks
    /// fails); drop the rewrite (its precommit for a value stands).
    #[test]
    fn a_context_withholding_precommits_casts_its_own_for_a_value_nil_and_nobody_elses() {
        let (me, other) = (EdetAddress(2), EdetAddress(1));
        let (height, round) = (EdetHeight::new(1), Round::new(0));
        let value = NilOrVal::Val(EdetValueId([5; 32]));
        let ctx = EdetContext::withholding_precommits_of(me);
        assert_eq!(ctx.new_precommit(height, round, value, me).value_id, NilOrVal::Nil, "its own, for a value");
        assert_eq!(ctx.new_precommit(height, round, value, other).value_id, value, "another's is rebuilt as signed");
        assert_eq!(ctx.new_precommit(height, round, NilOrVal::Nil, me).value_id, NilOrVal::Nil, "nil stays nil");
        assert_eq!(ctx.new_prevote(height, round, value, me).value_id, value, "its prevote stands");
        assert_eq!(EdetContext::default().new_precommit(height, round, value, me).value_id, value, "an honest one");
    }

    // --- the paper's quorum IS Malachite's threshold -------------------

    /// The quorum the paper and this crate's own prose state throughout:
    /// strictly more than two thirds of total validator POWER.
    fn stated_quorum_power(total: u64) -> u64 {
        (2 * total) / 3 + 1
    }

    #[test]
    fn the_stated_quorum_matches_malachite_threshold_params() {
        // the equivalence note, as a test rather than prose. Everything edet
        // says about safety is stated in terms of ⌊2·total/3⌋+1, but nothing
        // in this crate computes that at runtime any more: certificates are
        // verified by Malachite's default `ThresholdParams`
        // (`ThresholdParam::TWO_F_PLUS_ONE`, used by
        // `VerifierExt::verify_commit_certificate`). If the two ever
        // disagreed, every claim edet makes about what a quorum means would
        // be about a threshold the engine does not enforce.
        let quorum = ThresholdParam::TWO_F_PLUS_ONE;
        for total in 1..=200u64 {
            assert_eq!(
                stated_quorum_power(total),
                quorum.min_expected(total),
                "min_expected diverges from the stated quorum at total={total}"
            );
            // And the two formulations of "is a quorum met" agree pointwise.
            let threshold = stated_quorum_power(total);
            for signed in 0..=total {
                assert_eq!(
                    signed >= threshold,
                    quorum.is_met(signed, total),
                    "quorum verdict diverges at signed={signed} total={total}"
                );
            }
        }
    }

    // --- from_state matches dev_genesis's 5 founding validators --------

    #[test]
    fn validator_set_from_state_matches_dev_genesis_founding() {
        let state = founded_state(5);
        let vset = EdetValidatorSet::from_state(&state).expect("a founded genesis state always builds");

        assert_eq!(vset.count(), 5);
        assert_eq!(vset.total_voting_power(), 5);

        for i in 0..5u64 {
            // The CONSENSUS key: a validator signs votes with a key that lives
            // on its host, never with the member key that signs its obligations.
            let expected_key = pubkey_of(&crate::block::dev_consensus_secret(i as u8));
            let v = vset
                .get_by_address(&EdetAddress(i))
                .unwrap_or_else(|| panic!("missing validator {i}"));
            assert_eq!(v.power, 1);
            assert_eq!(v.public_key.to_bytes(), expected_key);
        }
    }

    // --- the voting-power sum is a u64 and quorum is a fraction of it --

    /// The set the consensus half must never construct: two validators whose
    /// powers are individually representable but whose SUM wraps. A wrapped
    /// total is not a crash — it is a small number that every
    /// `ThresholdParams` fraction is then computed against, i.e. quorum met
    /// by a rounding error. `build` refuses it instead of returning a set.
    #[test]
    fn build_refuses_a_validator_set_whose_total_power_would_overflow_a_u64() {
        let state = founded_state(2);
        let overflowing: std::collections::BTreeMap<MemberId, u64> =
            [(0u64, u64::MAX), (1u64, 1u64)].into_iter().collect();
        let err =
            EdetValidatorSet::build(&state, &overflowing).expect_err("a set whose total wraps must never be built");
        // Caught at the per-validator ceiling first, which is the tighter of
        // the two gates — either refusal is correct, neither may construct.
        assert!(
            matches!(err, ValidatorSetError::PowerTooLarge(0) | ValidatorSetError::TotalPowerOverflow),
            "unexpected error: {err}"
        );
    }

    /// The per-validator ceiling is the ledger's own (`k::MAX_VALIDATOR_POWER`),
    /// not a second number this file invented: a genesis file this node did
    /// not author is held to exactly what a governed `ValidatorPower` change
    /// would be held to.
    #[test]
    fn build_refuses_a_validator_powered_above_the_ledgers_own_ceiling() {
        let state = founded_state(2);
        let too_big: std::collections::BTreeMap<MemberId, u64> =
            [(0u64, edet_kernel::constants::MAX_VALIDATOR_POWER + 1), (1u64, 1)]
                .into_iter()
                .collect();
        assert_eq!(
            EdetValidatorSet::build(&state, &too_big).expect_err("must refuse"),
            ValidatorSetError::PowerTooLarge(0)
        );

        // And exactly at the ceiling it builds — the bound is the ledger's,
        // applied identically, not one off it.
        let at_bound: std::collections::BTreeMap<MemberId, u64> =
            [(0u64, edet_kernel::constants::MAX_VALIDATOR_POWER), (1u64, 1)]
                .into_iter()
                .collect();
        let vset = EdetValidatorSet::build(&state, &at_bound).expect("builds");
        assert_eq!(vset.total_voting_power(), edet_kernel::constants::MAX_VALIDATOR_POWER + 1);
    }

    /// The backstop behind `build`: a set handed to `new` directly (no
    /// ledger, no genesis) still cannot produce a WRAPPED total. Wrapping
    /// here would report a total of 4 for a set holding `u64::MAX + 5` —
    /// below the power of its own second validator, so a single 5-power
    /// validator would satisfy every threshold computed against it.
    #[test]
    fn total_voting_power_saturates_rather_than_wrapping() {
        let key = ed25519_dalek::VerifyingKey::from_bytes(&pubkey_of(&dev_secret(0))).expect("dev key parses");
        let vset = EdetValidatorSet::new(vec![
            EdetValidator { address: EdetAddress(0), public_key: key, power: u64::MAX },
            EdetValidator { address: EdetAddress(1), public_key: key, power: 5 },
        ]);
        assert_eq!(vset.total_voting_power(), u64::MAX, "the sum must saturate, never wrap to 4");
    }

    #[test]
    fn signing_scheme_signature_decode_round_trips_and_rejects_bad_length() {
        let sig = EdetSignature([7u8; 64]);
        let encoded = EdetSigningScheme::encode_signature(&sig);
        let decoded = EdetSigningScheme::decode_signature(&encoded).unwrap();
        assert_eq!(sig, decoded);

        assert!(EdetSigningScheme::decode_signature(&[0u8; 10]).is_err());
    }
    /// **No domain tag in the tree is a prefix of another.** A tag opens (all
    /// but the decline's, which closes) the bytes it separates, so one that is
    /// a prefix of another lets a message of the longer kind read as the
    /// shorter. Every tag any key of this tree signs under or hashes with is
    /// listed here, upstream's `PoV` beside ours, and a second test reads the
    /// source for a tag that is not.
    ///
    /// Mutation that bites: give any tag a prefix of another's text (a
    /// `b"edet-vote"` for `VOTE_DOMAIN`, or `b"edet-p2p"` for `P2P_DOMAIN`);
    /// the pair is named.
    #[test]
    fn domain_tags_are_prefix_free() {
        let tags: [(&str, &[u8]); 21] = [
            ("transaction", crate::block::TX_DOMAIN),
            ("vote", VOTE_DOMAIN),
            ("proposal", PROPOSAL_DOMAIN),
            ("vote extension", VOTE_EXTENSION_DOMAIN),
            ("attestation", crate::attest::ATTEST_DOMAIN),
            ("validator set", crate::attest::VALSET_DOMAIN),
            ("recovery", crate::attest::RECOVERY_DOMAIN),
            ("consensus key", edet_state::possession::CONSENSUS_KEY_DOMAIN),
            ("p2p", crate::serve::p2p::P2P_DOMAIN),
            ("sealed", crate::serve::sealed::SEALED_DOMAIN),
            ("viewer", crate::serve::VIEWER_DOMAIN.as_bytes()),
            ("invitation", edet_view::pending::INVITE_DOMAIN.as_bytes()),
            ("decline", edet_view::pending::DECLINE_DOMAIN),
            ("address", edet_state::state::ADDRESS_DOMAIN),
            ("leaf salt", edet_state::root::SALT_DOMAIN),
            ("leaf", edet_state::root::LEAF_DOMAIN),
            ("section", edet_state::root::SECTION_DOMAIN),
            ("empty section", edet_state::root::EMPTY_DOMAIN),
            ("dev consensus key", crate::block::DEV_CONSENSUS_DOMAIN),
            ("pass", crate::pass::PASS_DOMAIN),
            // Upstream's Proof-of-Validator (`sign_validator_proof`): the
            // protocol fixes it.
            ("proof of validator", b"PoV"),
        ];
        for (i, (a_name, a)) in tags.iter().enumerate() {
            for (b_name, b) in &tags[i + 1..] {
                assert!(
                    !a.starts_with(b) && !b.starts_with(a),
                    "the {a_name} tag {:?} and the {b_name} tag {:?} are prefix-related",
                    String::from_utf8_lossy(a),
                    String::from_utf8_lossy(b)
                );
            }
        }
    }

    /// **A tag nobody listed is found.** Every `edet-…-vN` string in the Rust
    /// source is either in `domain_tags_are_prefix_free`'s list or named here
    /// as no tag, so a new domain cannot be added without joining the check
    /// above.
    ///
    /// Mutation that bites: add a new tag constant (a byte string of `edet-`,
    /// a name and a version) anywhere under `crates/*/src`; this names it.
    #[test]
    fn every_domain_tag_in_the_source_is_in_the_prefix_check() {
        let known: [&str; 19] = [
            "edet-tx-v1",
            "edet-vote-v1",
            "edet-proposal-v1",
            "edet-vote-ext-v2",
            "edet-attest-v1",
            "edet-valset-v1",
            "edet-recovery-v1",
            "edet-consensus-key-v1",
            "edet-p2p-v1",
            "edet-sealed-v1",
            "edet-view-v5",
            "edet-invite-v1",
            "edet-addr-v4",
            "edet-leaf-salt-v4",
            "edet-leaf-v3",
            "edet-section-v1",
            "edet-empty-section-v1",
            "edet-dev-consensus-v1",
            "edet-pass-v1",
        ];
        // A published value, never a preimage tag: the dev chain's root salt
        // (`State::DEV_ROOT_SALT`), which `edet-leaf-salt-v4` then hashes.
        let no_tag = ["edet-dev-root-salt-v1"];
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = vec![];
        let mut dirs: Vec<std::path::PathBuf> = std::fs::read_dir(&crates)
            .expect("the crates directory")
            .map(|e| e.expect("an entry").path().join("src"))
            .filter(|p| p.is_dir())
            .collect();
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).expect("a source directory") {
                let path = entry.expect("an entry").path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    files.push(path);
                }
            }
        }
        assert!(files.len() > 40, "the scan found the tree: {}", files.len());
        let mut unlisted = std::collections::BTreeSet::new();
        for file in files {
            let text = std::fs::read_to_string(&file).expect("a source file");
            let mut rest = text.as_str();
            while let Some(at) = rest.find("edet-") {
                let tail = &rest[at..];
                let len = tail
                    .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
                    .unwrap_or(tail.len());
                let word = tail[..len].trim_end_matches('-');
                let versioned = word
                    .rsplit_once("-v")
                    .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
                if versioned && !known.contains(&word) && !no_tag.contains(&word) {
                    unlisted.insert(format!("{word} ({})", file.display()));
                }
                rest = &tail[len.max(5)..];
            }
        }
        assert!(unlisted.is_empty(), "a domain tag is in the source and not in the prefix check: {unlisted:?}");
    }
}
