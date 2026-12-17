//! Commit certificates: authenticated before anything is committed, and stored as bytes
//! beside the log.

use std::collections::BTreeMap;

use malachitebft_core_types::{CommitCertificate, CommitSignature, Round, ThresholdParams};
use malachitebft_signing::VerifierExt;
use serde::{Deserialize, Serialize};

use crate::block::Block;
#[cfg(test)]
use crate::engine_context::EdetValue;
use crate::engine_context::{
    EdetAddress, EdetContext, EdetHeight, EdetSignature, EdetSigningProvider, EdetValidatorSet, EdetValueId,
};
use crate::replica::Replica;

#[cfg(test)]
use super::snapshot::SnapshotBundle;
use super::streams::PendingValue;
use super::sync::next_validator_set;

// ---------------------------------------------------------------------------
// Decided — verify the certificate before ever committing
// ---------------------------------------------------------------------------

/// Verify `certificate` against the validator set live for the height it
/// decides, THEN (and only then) look up the matching block in `pending`.
/// `Decided` fires BEFORE this replica commits the height, so
/// `certificate.height` is `replica.height + 1` and `next_validator_set` is
/// exactly "the set live going into the height being decided"; a certificate
/// for any other height is refused here rather than read against it.
///
/// Pulled out of the `Decided` handler so it is unit-testable in-process
/// without an actor system (exercising the real engine needs a real cluster):
/// this function alone IS the acceptance criterion — a
/// certificate not signed by 2/3+ of the validator set's voting power, or
/// "signed" by keys that are not the validator set's registered keys (a
/// caller who can reach the node but holds no validator's private key),
/// must never yield `Some`, no matter what block happens to sit in
/// `pending`.
pub(super) fn verify_decided(
    replica: &Replica,
    pending: &BTreeMap<EdetValueId, PendingValue>,
    signing: &EdetSigningProvider,
    certificate: &CommitCertificate<EdetContext>,
) -> Option<Block> {
    if !certificate_verifies(replica, signing, certificate) {
        return None;
    }
    pending.get(&certificate.value_id).map(|pv| pv.block.clone())
}

/// The first half of `verify_decided`: the certificate decides the next
/// height and more than two thirds of the set live there signed it.
fn certificate_verifies(
    replica: &Replica,
    signing: &EdetSigningProvider,
    certificate: &CommitCertificate<EdetContext>,
) -> bool {
    if certificate.height.as_u64() != replica.height + 1 {
        return false;
    }
    let Some(validator_set) = next_validator_set(replica) else { return false };
    // `async` on the trait and pure computation in fact: driven to completion
    // here rather than awaited, because the caller holds the node lock and
    // a yield under it would be the deadlock the lock discipline forbids.
    futures::executor::block_on(signing.verify_commit_certificate(
        &EdetContext::default(),
        certificate,
        &validator_set,
        ThresholdParams::default(),
    ))
    .is_ok()
}

/// What a panic said, for the line that names the halt.
pub(crate) fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic that carried no message".into())
}

/// **Commit the block a certificate decides, or say why this node cannot**,
/// and on success hand back the set that decides the next height.
///
/// There is no third answer, and in particular no retry. Upstream's
/// `RestartHeight` resets the consensus WAL, and its own documentation says
/// what that costs: the node "may equivocate on proposals and votes for the
/// restarted height, potentially violating protocol safety". An honest node
/// that signs twice at a height is a Byzantine one as far as the quorum
/// arithmetic is concerned. And none of the reasons a commit fails is one a
/// retry repairs: a certificate this node's set does not verify, a decided
/// value it never held, a block its ledger refuses, or a disk that failed
/// after the block was written, when the replica has already moved on and
/// every retry of the height is a height gap. So every one of them stops the
/// node with its reason named (`a_certified_block_this_node_cannot_commit_stops_it`);
/// a restart replays the consensus WAL rather than resetting it, and the
/// replica resumes from what reached the disk.
///
/// **A decided value this node does not hold is named as that**, apart from
/// a certificate it cannot verify: upstream asks the application for no value
/// at a decision, and its only other answer, `Restart`, resets the consensus
/// log, so there is no asking sync for it here. A restart replays the same
/// decision from the log, so the line says what clears it.
///
/// **A transition that panics is this node's halt too**, not a lost task: a
/// release build keeps overflow checks on, and a panic that unwound out of
/// the loop left a half-applied ledger serving reads with no `HALT:` line
/// until the process ended. It is caught here, the replica halts
/// (`Replica::halt_for_panic`, every read 503) and the error names it.
pub(super) fn commit_certified(
    core: &mut crate::serve::NodeCore,
    pending: &BTreeMap<EdetValueId, PendingValue>,
    signing: &EdetSigningProvider,
    certificate: &CommitCertificate<EdetContext>,
) -> Result<EdetValidatorSet, String> {
    let height = certificate.height.as_u64();
    let Some(block) = verify_decided(&core.replica, pending, signing, certificate) else {
        if !certificate_verifies(&core.replica, signing, certificate) {
            return Err(format!(
                "consensus decided height {height} with a certificate this node cannot verify against the set its \
                 ledger names at height {}",
                core.replica.height + 1
            ));
        }
        let held = pending.values().filter(|pv| pv.block.height == height).count();
        return Err(format!(
            "consensus decided height {height} for value {}, which this node does not hold ({held} other value(s) \
             held for the height): its undecided cache (edet-store/undecided.bin) did not carry it. A restart \
             replays the same decision. Where this node's consensus log holds the block and the votes behind it, \
             `adopt-undecided --home DIR` takes it; else, once the set has committed past {height}, `log-aside` \
             moves wal/consensus.wal aside and the node takes the height by sync (doc/runbook.md, section 4)",
            crate::block::hex32(&certificate.value_id.0)
        ));
    };
    let committed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        core.commit_decided(&block, &encode_commit_certificate(certificate))
    }));
    match committed {
        Ok(result) => {
            result.map_err(|e| format!("the block certified at height {height} does not commit here: {e}"))?
        }
        Err(payload) => {
            let why = format!(
                "applying the block certified at height {height} panicked ({}): a transition did what no reading \
                 of the rules allows, and the ledger in memory is half-applied",
                panic_message(payload.as_ref())
            );
            core.replica.halt_for_panic(height, why.clone());
            return Err(why);
        }
    }
    next_validator_set(&core.replica)
        .ok_or_else(|| format!("committed height {height}, and the set that decides the next one will not build"))
}

// ---------------------------------------------------------------------------
// CommitCertificate <-> WAL bytes
// ---------------------------------------------------------------------------

/// A byte-portable mirror of `CommitCertificate<EdetContext>` for WAL
/// storage. `CommitCertificate<Ctx>` itself carries no `Serialize`/
/// `Deserialize` impl — only a handful of sibling types in the vendored
/// `certificate.rs` derive `serde` behind that crate's own feature, and
/// `CommitCertificate` is not one of them — and Rust's orphan rules forbid
/// implementing a foreign trait for a foreign generic type from this crate
/// regardless. So this is a small owned mirror edet can derive `Serialize`/
/// `Deserialize` on directly, matching `store`'s existing manual-frame
/// convention rather than reaching for a third crate. Signatures are carried
/// as plain `Vec<u8>` rather than `EdetSignature`'s `[u8; 64]` directly:
/// serde's built-in array impl only covers `[T; 0..=32]`, and a 64-byte array
/// needs either a hand-rolled `Visitor` or this — the simpler option, since
/// `EdetSignature`'s `[u8; 64] <-> Vec<u8>` conversion is already trivial.
#[derive(Serialize, Deserialize)]
struct StoredCertificate {
    height: EdetHeight,
    round: Round,
    value_id: EdetValueId,
    signatures: Vec<(EdetAddress, Vec<u8>)>,
}

/// Encode a certificate for `Store::append_certificate`. `store` itself
/// never sees a `CommitCertificate` — it only ever handles the opaque bytes
/// this produces, keeping the crate's default (non-`malachite`) build free
/// of any dependency on `malachitebft-core-types`.
pub(crate) fn encode_commit_certificate(cert: &CommitCertificate<EdetContext>) -> Vec<u8> {
    let stored = StoredCertificate {
        height: cert.height,
        round: cert.round,
        value_id: cert.value_id,
        signatures: cert
            .commit_signatures
            .iter()
            .map(|cs| (cs.address, cs.signature.0.to_vec()))
            .collect(),
    };
    edet_state::codec::encode(&stored)
        .expect("StoredCertificate is a plain, finite struct: encoding into a Vec cannot fail")
}

/// The inverse of `encode_commit_certificate`, for `GetDecidedValues`. Fails
/// (rather than panicking) on a malformed signature length — WAL bytes are
/// untrusted input from this function's point of view (corruption, a future
/// format change), never assumed well-formed.
pub(crate) fn decode_commit_certificate(
    bytes: &[u8],
) -> Result<CommitCertificate<EdetContext>, edet_state::codec::CodecError> {
    let stored: StoredCertificate = edet_state::codec::decode(bytes)?;
    let mut commit_signatures = Vec::with_capacity(stored.signatures.len());
    for (address, sig_bytes) in stored.signatures {
        let arr: [u8; 64] = sig_bytes
            .try_into()
            .map_err(|_| edet_state::codec::CodecError("stored signature is not 64 bytes".into()))?;
        commit_signatures.push(CommitSignature::new(address, EdetSignature(arr)));
    }
    Ok(CommitCertificate { height: stored.height, round: stored.round, value_id: stored.value_id, commit_signatures })
}

/// A commit certificate for `block` at round 0, every `(member, consensus
/// secret)` given precommitting it on `chain_id`, in the bytes the store
/// keeps: what a probe certifies a block with.
#[cfg(test)]
pub(crate) fn certify(chain_id: &str, block: &Block, signers: &[(u64, [u8; 32])]) -> Vec<u8> {
    use malachitebft_core_types::{Context as _, NilOrVal};
    use malachitebft_signing::Signer as _;
    let value = EdetValue::from_block(block.clone()).expect("a block encodes");
    let height = EdetHeight::new(block.height);
    let commit_signatures = signers
        .iter()
        .map(|&(member, secret)| {
            let address = EdetAddress(member);
            let vote = EdetContext::default().new_precommit(height, Round::new(0), NilOrVal::Val(value.id), address);
            let signing =
                EdetSigningProvider::new(ed25519_dalek::SigningKey::from_bytes(&secret), chain_id.to_string());
            let signed = futures::executor::block_on(signing.sign_vote(vote))
                .expect("a precommit signs")
                .expect("a held key never declines");
            CommitSignature::new(address, signed.signature)
        })
        .collect();
    encode_commit_certificate(&CommitCertificate {
        height,
        round: Round::new(0),
        value_id: value.id,
        commit_signatures,
    })
}

/// A certified bundle over `state` at `height`, built in memory: each
/// `(time, transactions)` a block on the replica in turn, certified by
/// `signers`, every transaction applied.
#[cfg(test)]
pub(crate) fn certified_bundle(
    state: edet_state::State,
    height: u64,
    blocks: Vec<(u64, Vec<crate::block::SignedTx>)>,
    signers: &[(u64, [u8; 32])],
) -> SnapshotBundle {
    let chain_id = state.chain_id.clone();
    let encoded = edet_state::codec::encode(&state).expect("a state encodes");
    let mut replica = Replica::at(state, height);
    let mut carried = Vec::new();
    for (time_secs, txs) in blocks {
        let block = Block { height: replica.height + 1, time_secs, app_hash: replica.app_hash(), txs };
        carried.push((block.encode().expect("a block encodes"), certify(&chain_id, &block, signers)));
        let outcomes = replica.commit_block(&block).expect("a fixture block commits");
        assert!(outcomes.iter().all(|o| o.is_ok()), "a fixture transaction applies: {outcomes:?}");
    }
    let head = height + carried.len() as u64;
    SnapshotBundle {
        protocol: edet_state::codec::PROTOCOL_VERSION,
        chain_id,
        height,
        head,
        state: encoded,
        blocks: carried,
    }
}
