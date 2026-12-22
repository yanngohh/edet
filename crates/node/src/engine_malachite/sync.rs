//! Synced values, the deferred proposals a commit releases, the polka reading, and the
//! validator set live at a height.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use malachitebft_app_channel::app::engine::consensus::state_dump::types::VotePerRound;
use malachitebft_app_channel::app::engine::host::SyncedValueOutcome;
use malachitebft_app_channel::app::types::{PeerId, ProposedValue};
use malachitebft_app_channel::ConsensusRequest;
use malachitebft_core_types::{
    HeightParams, LinearTimeouts, NilOrVal, Round, ThresholdParam, ValidatorSet as _, Validity, VoteType,
};

use crate::block::Block;
use crate::engine_context::{EdetAddress, EdetContext, EdetHeight, EdetValidatorSet, EdetValue, EdetValueId};
use crate::replica::Replica;

use super::screen::{screen, ScreenCtx};
use super::streams::{PartStreams, PendingValue};

// ---------------------------------------------------------------------------
// ProcessSyncedValue — decode raw synced bytes into a ProposedValue
// ---------------------------------------------------------------------------

/// The sync path carries raw bytes directly (no chunking): decode, remember
/// the block by its value id (same `pending` map `GetValue`/
/// `ReceivedProposalPart` use), and construct the `ProposedValue` shape.
///
/// **Bytes that do not decode are the serving peer's fault**
/// (`SyncedValueOutcome::PeerFault`), which penalises that peer and asks
/// another for the height. The peer carries a real certificate (any
/// certificate is public), so nothing short of an answer re-requests it. So
/// are bytes the certificate does not cover: a value whose id is not the one
/// the certificate decides (`certificate_value_id`) is another block served
/// beside a real certificate, and is never judged.
///
/// Screened like a streamed proposal (`screen`): a block handed over by a
/// syncing peer is untrusted input too, and one carrying unsigned
/// transactions must not be adopted just because it arrived with a
/// certificate. Refusing a block the certificate decides halts THIS node
/// (`engine_halt`, `HaltCause::Diverged`), which is the correct fail-closed
/// answer — a network that decided a block this node considers
/// unauthenticated is not one to follow, nor one to stall beside in silence.
/// So its age is not asked (`ScreenCtx::live`): the freshness bound is a
/// judgement of when a block was proposed, which a decided block has
/// already passed, and a node syncing past a halt would refuse the block
/// that resumed it.
///
/// A block carrying an amount that is not a finite number is the serving
/// peer's fault too, and answered as one: a verdict on it is written to the
/// consensus log, which cannot read it back (`Tx::amounts_finite`), and no
/// honest set commits one (`block::deterministic_validity`).
pub(super) fn process_synced_value(
    pending: &mut BTreeMap<EdetValueId, PendingValue>,
    height: EdetHeight,
    round: Round,
    proposer: EdetAddress,
    value_bytes: &[u8],
    certificate_value_id: EdetValueId,
    ctx: ScreenCtx<'_>,
) -> SyncedValueOutcome<EdetContext> {
    let Some(value) = Block::decode(value_bytes).ok().and_then(|b| EdetValue::from_block(b).ok()) else {
        return SyncedValueOutcome::PeerFault;
    };
    if value.id != certificate_value_id {
        say!(
            "synced value refused: height {height}: its bytes are value {}, and the certificate served with them \
             decides {}",
            crate::block::hex32(&value.id.0),
            crate::block::hex32(&certificate_value_id.0)
        );
        return SyncedValueOutcome::PeerFault;
    }
    if !value.block.amounts_finite() {
        say!("synced value refused: height {height}: it carries an amount that is not a finite number");
        return SyncedValueOutcome::PeerFault;
    }
    // A synced value is decided, never live: the block that resumed a halt
    // reaches a node syncing past it hours or days old, and refused for its
    // age here it would halt every such node.
    let validity = screen(&value.block, height.as_u64(), ScreenCtx { live: false, ..ctx });
    if validity == Validity::Valid {
        pending.insert(value.id, PendingValue { round, valid_round: Round::Nil, proposer, block: value.block.clone() });
    }
    SyncedValueOutcome::Verdict(ProposedValue { height, round, valid_round: Round::Nil, proposer, value, validity })
}

/// **Judge the proposals held back for `height`, now that its parent has
/// committed**, and keep the ones that pass in `pending`, where `StartedRound`
/// hands them to consensus. `true` when any was kept.
///
/// Asked only where `ctx.at + 1 == height`, so every one of them gets the
/// whole screen — the app hash, the parent's time, the state-dependent rules
/// and its age by the clock now — exactly as a proposal that arrived after the
/// commit would have. One
/// that fails is dropped, not reported: this node then prevotes nil at the
/// propose timeout, as for a proposal it never received, and answers nothing
/// a quorum could decide over it.
pub(super) fn promote_deferred(
    streams: &mut PartStreams,
    pending: &mut BTreeMap<EdetValueId, PendingValue>,
    height: u64,
    ctx: ScreenCtx<'_>,
) -> bool {
    if ctx.at + 1 != height {
        return false;
    }
    let mut kept = false;
    for (id, pv) in streams.take_deferred(height) {
        match screen(&pv.block, height, ctx) {
            Validity::Valid => {
                pending.insert(id, pv);
                kept = true;
            }
            Validity::Invalid => say!(
                "held-back proposal refused: height {height} value {}: it does not follow the parent this node \
                 committed, or it is older than this node's clock allows (a line above says so)",
                crate::block::hex32(&id.0)
            ),
        }
    }
    kept
}

/// **Whether more than two thirds of the power prevoted `id` at `round`**, read
/// from the votes a keeper holds, which are the ones it verified itself (a
/// prevote it heard, or one inside a polka certificate it checked). The
/// threshold is the engine's own (`quorum`), applied to the weights the keeper
/// tallied against the set of the height.
pub(super) fn polka_in(
    votes: &BTreeMap<Round, VotePerRound<EdetContext>>,
    quorum: ThresholdParam,
    total_power: u64,
    round: Round,
    id: &EdetValueId,
) -> bool {
    votes
        .get(&round)
        .is_some_and(|held| quorum.is_met(held.votes().get_weight(VoteType::Prevote, &NilOrVal::Val(*id)), total_power))
}

/// **Ask this node's own vote keeper whether a polka stands for `id` at
/// `round` of `height`**, through the engine's state dump, the one place the
/// application can read it: neither the polka certificate a re-proposal
/// publishes ahead of its value nor the prevotes cross the application
/// channel, only the proposal's parts do.
///
/// Bounded (`wait`, `POLKA_WAIT` where it is asked) because the consensus
/// actor can be waiting on this loop while this loop waits on it; the bound
/// turns that into no answer. No answer is no polka, and the value is judged by
/// its age as ever; the next re-proposal of it asks again.
pub(super) async fn polka_held(
    requests: &tokio::sync::mpsc::Sender<ConsensusRequest<EdetContext>>,
    height: u64,
    round: Round,
    id: &EdetValueId,
    wait: Duration,
) -> bool {
    match tokio::time::timeout(wait, ConsensusRequest::dump_state(requests)).await {
        Ok(Ok(Some(dump))) => {
            dump.consensus.height.as_u64() == height
                && polka_in(
                    &dump.vote_keeper.votes,
                    dump.params.threshold_params.quorum,
                    dump.validator_set.total_voting_power(),
                    round,
                    id,
                )
        }
        _ => {
            say!(
                "polka for height {height} value {} not read: the vote keeper gave no answer within {wait:?}",
                crate::block::hex32(&id.0)
            );
            false
        }
    }
}

// ---------------------------------------------------------------------------
// Validator set live as of a given height
// ---------------------------------------------------------------------------

/// **The set that decides the height after the one `replica` last
/// committed**, read off the ledger as it stands (`Replica::live_validator_set`
/// says why nothing is kept beside it). Every caller asks at exactly that
/// height: consensus starts it (`ConsensusReady`, `Decided`), a certificate
/// deciding it is verified against it (`verify_decided`), and the key ring
/// signs its votes. `None` when the set will not build, which should be
/// unreachable (`MIN_VALIDATORS` holds on every removal path, `ET-VAL-004`
/// refuses power without a key) and is logged, because every caller answers
/// it by refusing to go on.
pub(super) fn next_validator_set(replica: &Replica) -> Option<EdetValidatorSet> {
    match EdetValidatorSet::from_state(&replica.state) {
        Ok(set) => Some(set),
        Err(e) => {
            say!(
                "the validator set for height {} will not build: {e} — refusing it rather than a smaller one",
                replica.height + 1
            );
            None
        }
    }
}

/// **Who may stream a proposal to this node**: the transport identity of every
/// consensus key the set live at the next height names (a validator's peer id
/// is its primary consensus key's, `EdetApp::get_keypair`), and every peer the
/// operator configured, which is how a validator that rotated its key is
/// still heard while it runs on the old one. The same set is who this node
/// expects at its consensus port (`engine_halt::listed`).
pub(crate) fn part_sources(replica: &Replica, configured: &[PeerId]) -> BTreeSet<PeerId> {
    let mut sources: BTreeSet<PeerId> = configured.iter().copied().collect();
    if let Some(set) = next_validator_set(replica) {
        for v in (0..set.count()).filter_map(|i| set.get_by_index(i)) {
            if let Ok(id) = crate::engine_node::peer_id_of_public(v.public_key.as_bytes()) {
                if let Ok(id) = PeerId::from_bytes(&id.to_bytes()) {
                    sources.insert(id);
                }
            }
        }
    }
    sources
}

/// What consensus runs a height with: the ledger's set, upstream's default
/// timeouts (which this chain never tuned), no target time (a height
/// finalizes as it decides), and no vote extensions.
pub(super) fn height_params(validator_set: EdetValidatorSet) -> HeightParams<EdetContext> {
    HeightParams::new(validator_set, LinearTimeouts::default(), None)
}

/// The most decided heights one sync answer carries — above any batch an
/// honest peer asks for, well below what would make answering a request a
/// lever.
pub(super) const MAX_DECIDED_VALUES_PER_ANSWER: u64 = 64;

/// The consensus key the ledger names for `own` at consensus height
/// `height`, which every peer verifies that validator's votes there against.
/// Answered for the next height only, the one consensus is deciding: a key
/// for any other height would be a guess, and `None` signs nothing an
/// attestation could be read by (`KeyRing::attest`). What a start publishes
/// to the key ring; each commit publishes the next from the set it leaves.
pub(crate) fn consensus_key_at(replica: &Replica, own: EdetAddress, height: u64) -> Option<edet_state::types::Key> {
    if height != replica.height + 1 {
        return None;
    }
    let set = next_validator_set(replica)?;
    set.get_by_address(&own).map(|v| v.public_key.to_bytes())
}
