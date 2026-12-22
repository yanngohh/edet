//! The application side of the engine channel: the loop that answers the engine's messages.

use std::collections::BTreeMap;
use std::ops::{ControlFlow, RangeInclusive};
use std::time::{Duration, Instant};

use bytes::Bytes;
use malachitebft_app_channel::app::consensus::VoteExtensionVerdicts;
use malachitebft_app_channel::app::engine::host::SyncedValueOutcome;
use malachitebft_app_channel::app::streaming::StreamMessage;
use malachitebft_app_channel::app::types::sync::RawDecidedValue;
use malachitebft_app_channel::app::types::{LocallyProposedValue, PeerId, ProposedValue};
use malachitebft_app_channel::{AppMsg, Channels, NetworkMsg, Reply};
use malachitebft_core_types::{
    CommitCertificate, ExtendedCommitCertificate, HeightParams, Round, Validity, VoteExtensions,
};

use crate::block::Block;
use crate::engine_context::{
    EdetAddress, EdetContext, EdetHeight, EdetProposalPart, EdetSigningProvider, EdetValidatorSet, EdetValue,
    EdetValueId,
};

use super::certificate::{commit_certified, decode_commit_certificate};
use super::screen::{reload_undecided, ScreenCtx};
use super::status::{persist_pending, write_status};
use super::streams::{
    conflicting_block, conflicting_stream_id_for, receive_part, stream_value, stream_value_as, PartStreams,
    PendingValue,
};
use super::sync::{
    height_params, next_validator_set, part_sources, polka_held, process_synced_value, promote_deferred,
    MAX_DECIDED_VALUES_PER_ANSWER,
};
use super::{parent_arrived_by_sync, propose_delay, EMPTY_BLOCK_INTERVAL, GET_VALUE_BATCH, POLKA_WAIT};

// ---------------------------------------------------------------------------
// The application side of the engine channel
// ---------------------------------------------------------------------------

/// What the loop holds between one message and the next: the node it drives,
/// the engine's channels, the arguments `run` was given, and what each message
/// reads and changes (the values held for the height, the proposal-part streams,
/// when this node last committed, and what `Decided` leaves for `Finalized`).
struct Running<T: FnMut() -> u64> {
    node: std::sync::Arc<crate::serve::Node>,
    channels: Channels<EdetContext>,
    time_source: T,
    own_address: EdetAddress,
    signing: EdetSigningProvider,
    status_path: Option<std::path::PathBuf>,
    configured_peers: Vec<PeerId>,
    halt_at: Option<u64>,
    conflicting_proposals: bool,
    polka_unread: bool,
    propose_unchecked: bool,
    pending: BTreeMap<EdetValueId, PendingValue>,
    assembling: PartStreams,
    empty_block_interval: Duration,
    last_block_at: Instant,
    /// The highest height whose value arrived through sync and was judged
    /// valid (`ProcessSyncedValue`): a node catching up proposes the height
    /// above one without the empty block's wait (`propose_delay`).
    synced_up_to: u64,
    next_start: Option<(EdetHeight, EdetValidatorSet)>,
}

/// One loop per validator. `time_source` supplies the proposer timestamp for
/// new blocks (consensus time; replicas apply whatever the decided block
/// carries). `own_address` is this validator's own `MemberId`-derived
/// address (used as the `proposer` field when this node builds a value in
/// `GetValue`). `signing` verifies commit certificates in `Decided`
/// — verification only ever checks a signature against the validator set's
/// OWN recorded public keys, never `signing`'s private key, so any
/// `EdetSigningProvider` instance (this validator's own consensus key, in a
/// real deployment reused from the same key handed to
/// `start_engine`/`spawn_consensus_actor`) works.
///
/// `conflicting_proposals` is the harness override `EDET_CONFLICTING_PROPOSALS`
/// (`engine_node::HARNESS_OVERRIDES`): a proposer that streams, beside the value
/// it proposes, a second one for the same round (`conflicting_block`).
/// `polka_unread` is `EDET_POLKA_UNREAD`: a validator that never reads a polka
/// off its vote keeper (`polka_held`), as when the read times out.
/// `propose_unchecked` is `EDET_PROPOSE_UNCHECKED`: a proposer that offers its
/// batch without the dry run (`replica::dry_run`), as a build without the
/// rule does.
///
/// Spawned by `engine_node::EdetApp::start`, which is what `edet-node
/// malachite` runs. Returns `Err` when the ledger refuses a decided block on
/// an invariant — the fail-stop — which the caller turns into a non-zero exit.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    node: std::sync::Arc<crate::serve::Node>,
    channels: Channels<EdetContext>,
    time_source: impl FnMut() -> u64,
    own_address: EdetAddress,
    signing: EdetSigningProvider,
    status_path: Option<std::path::PathBuf>,
    configured_peers: Vec<PeerId>,
    halt_at: Option<u64>,
    conflicting_proposals: bool,
    polka_unread: bool,
    propose_unchecked: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    // The engine drives the SAME shared `NodeCore` (replica + mempool) that
    // the IPC/read/submit layer locks — so the wallet reads Malachite-committed
    // state and client submissions (`serve::submit` → `core.mempool`) get
    // proposed by this node. Each arm locks briefly and drops the guard before
    // any `.await` (never holds the node lock across a network send).
    // Blocks proposed or received this height, by full block-hash value id.
    let pending: BTreeMap<EdetValueId, PendingValue> = BTreeMap::new();
    // In-flight proposal-part reassembly, by (publisher, stream id), from the
    // sources the ledger and the operator name (`part_sources`).
    let assembling = PartStreams::admitting(part_sources(&node.lock().replica, &configured_peers));
    // When this node last COMMITTED a block, for `EMPTY_BLOCK_INTERVAL`: the
    // chain's pace, not this proposer's. Timed from this node's own last
    // proposal, every validator waited out its own second while the others
    // proposed, and four validators committed four empty blocks a second
    // (`an_idle_chain_commits_about_one_empty_block_a_second`). Starts in the
    // past so the first proposal — the one that begins the epoch catch-up on
    // a fresh chain — is never delayed.
    let empty_block_interval = std::env::var("EDET_EMPTY_BLOCK_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map(Duration::from_millis)
        .unwrap_or(EMPTY_BLOCK_INTERVAL);
    let last_block_at = Instant::now() - empty_block_interval;
    // What `Decided` committed, for the `Finalized` that follows it.
    let next_start: Option<(EdetHeight, EdetValidatorSet)> = None;

    let mut running = Running {
        node,
        channels,
        time_source,
        own_address,
        signing,
        status_path,
        configured_peers,
        halt_at,
        conflicting_proposals,
        polka_unread,
        propose_unchecked,
        pending,
        assembling,
        empty_block_interval,
        last_block_at,
        synced_up_to: 0,
        next_start,
    };
    running.reload_undecided_cache();

    // Whether more peers hold the port than the set holds, looked at on a
    // timer: a validator whose places are full commits nothing.
    let _inbound_watch = crate::engine_halt::watch_inbound();

    loop {
        // **A block the validators certified and this node refused ends the
        // loop** (`engine_halt`): upstream blocks consensus until a restart
        // and says so in a log line, which is all that wakes this branch. The
        // replica halts first, so every read answers 503 until the process is
        // gone, and the error is the process's non-zero exit.
        let msg = tokio::select! {
            biased;
            refused = crate::engine_halt::diverged() => {
                let mut core = running.node.lock();
                let height = refused.height.unwrap_or(core.replica.height + 1);
                core.replica.halt_for_divergence(height, refused.line.clone());
                return Err(format!(
                    "the validators certified height {height} and this node refused the block ({}): its clock is \
                     behind the block's, or its ledger diverged",
                    refused.line
                )
                .into());
            }
            msg = running.channels.consensus.recv() => match msg {
                Some(msg) => msg,
                None => break,
            },
        };
        match msg {
            AppMsg::ConsensusReady { reply } => running.on_consensus_ready(reply),

            AppMsg::StartedRound { height, round, reply_value, .. } => {
                running.on_started_round(height, round, reply_value)
            }

            AppMsg::GetValue { height, round, reply, timeout, .. } => {
                running.on_get_value(height, round, reply, timeout).await?
            }

            AppMsg::ExtendVote { reply, .. } => running.on_extend_vote(reply),

            AppMsg::VerifyVoteExtensions { extensions, reply, .. } => {
                running.on_verify_vote_extensions(extensions, reply)
            }

            AppMsg::RestreamProposal { height, round, valid_round, address, value_id } => {
                running
                    .on_restream_proposal(height, round, valid_round, address, value_id)
                    .await?
            }

            AppMsg::GetHistoryMinHeight { reply } => running.on_get_history_min_height(reply),

            AppMsg::ReceivedProposalPart { from, published_by, part, reply } => {
                running.on_received_proposal_part(from, published_by, part, reply).await
            }

            AppMsg::Decided { certificate, reply, .. } => {
                if let ControlFlow::Break(done) = running.on_decided(certificate, reply) {
                    return done;
                }
            }

            AppMsg::Finalized { certificate, reply, .. } => running.on_finalized(certificate, reply),

            AppMsg::GetDecidedValues { range, reply } => running.on_get_decided_values(range, reply),

            AppMsg::ProcessSyncedValue { height, round, proposer, value_bytes, certificate_value_id, reply } => {
                running.on_process_synced_value(height, round, proposer, value_bytes, certificate_value_id, reply)
            }
        }
        running.node.publish_stream_sequences(running.assembling.sequences());
    }
    // **The engine's channel closed, and the three reasons it does are three
    // different ends** (`engine_halt`). Asked to stop: done. A safety hang:
    // the replica is halted already, and this hangs as upstream does, since
    // exiting would hand the restart to a supervisor. Anything else is an
    // actor that failed or terminated, which upstream stops the node for so
    // that an orchestrator restarts it; exiting 0 would tell it all was well.
    if crate::engine_halt::stopping() {
        return Ok(());
    }
    if let Some(reason) = crate::engine_halt::safety_failure() {
        running.node.lock().replica.halt_for_consensus_log(reason);
        std::future::pending::<()>().await;
    }
    Err("the consensus engine stopped: one of its actors failed or terminated (its reason is in this node's log)"
        .into())
}

impl<T: FnMut() -> u64> Running<T> {
    /// Takes back the values the last process held for the height being decided.
    fn reload_undecided_cache(&mut self) {
        // `pending` is otherwise in-memory only and lost on restart — a
        // restarted node could not restream or commit a value it had already
        // voted for, and fell back to sync every time. `node.cfg.data_dir` is
        // the SAME directory `Replica`'s own `Store` opens (`engine_node`),
        // so this reads whatever was last written there via `write_undecided`:
        // by the previous process, or by `adopt-undecided`. **Every block is
        // judged before it is held** (`reload_undecided`), since a value held is
        // voted for unasked; one that fails is dropped with a line naming it.
        // Only the height metadata is kept here — the
        // round/proposer/valid_round each block needs for `StartedRound`'s
        // reply are NOT recoverable from a bare `Block` (they were never part of
        // it), so a value reloaded this way is tagged `Round::Nil`/`own_address`
        // rather than its true origin. That is honestly imprecise, not unsound:
        // `verify_decided`/`GetDecidedValues` key `pending` by value id alone and
        // never look at this metadata, so a reloaded value is exactly as usable
        // for committing a certificate this node already has as one still held
        // from before the restart. Only `StartedRound`'s replay-into-consensus
        // path reads the metadata, and there a wrong round is never worse than
        // today's baseline (an empty reply) — the value simply will not match
        // the round consensus is currently on and sits unused until a real
        // proposal for it arrives some other way, same as it would if this
        // loaded nothing at all.
        if let Some(dir) = &self.node.cfg.data_dir {
            let (parent_time, chain_id, expected_app_hash, at) = {
                let core = self.node.lock();
                (
                    core.replica.last_time_secs,
                    core.replica.state.chain_id.clone(),
                    core.replica.app_hash(),
                    core.replica.height,
                )
            };
            let now_secs = (self.time_source)();
            let (kept, dropped) = reload_undecided(
                crate::store::read_undecided(dir),
                ScreenCtx {
                    chain_id: &chain_id,
                    at,
                    parent_time,
                    now_secs,
                    live: false,
                    recovery_day: self.node.cfg.recovered_from.as_ref().map(|r| r.day),
                    expected_app_hash,
                    deterministic: &|b: &Block| {
                        crate::block::deterministic_validity(b, &self.node.lock().replica.state).is_ok()
                    },
                },
            );
            for line in dropped {
                say!("{line}");
            }
            for value in kept {
                self.pending.insert(
                    value.id,
                    PendingValue {
                        round: Round::Nil,
                        valid_round: Round::Nil,
                        proposer: self.own_address,
                        block: value.block,
                    },
                );
            }
        }
    }

    /// `AppMsg::ConsensusReady`: the first height and its parameters, once there is a validator set to start on.
    fn on_consensus_ready(&self, reply: Reply<(EdetHeight, HeightParams<EdetContext>)>) {
        let core = self.node.lock();
        let start = EdetHeight::new(core.replica.height + 1);
        // `build` fails closed on a state it cannot resolve rather
        // than shrinking the set, and this handler must not turn that
        // into a process abort. Dropping `reply` leaves consensus unable
        // to start: a stall, logged by `next_validator_set`.
        match next_validator_set(&core.replica) {
            Some(vset) => {
                drop(core);
                let _ = reply.send((start, height_params(vset)));
            }
            None => {
                drop(core);
                say!("ConsensusReady: refusing to start consensus without a validator set");
            }
        }
    }

    /// `AppMsg::StartedRound`: screens what a parent's commit released, then answers with every value held for the height.
    fn on_started_round(
        &mut self,
        height: EdetHeight,
        round: Round,
        reply_value: Reply<Vec<ProposedValue<EdetContext>>>,
    ) {
        self.assembling.started(height.as_u64(), round);
        // A proposal that reassembled before this height's parent
        // committed was held back rather than voted on; the parent has
        // committed now (`Decided` commits before it starts the next
        // height), so it is screened in full here and handed over with
        // the rest below.
        if self.assembling.has_deferred(height.as_u64()) {
            let (parent_time, chain_id, expected_app_hash, at) = {
                let core = self.node.lock();
                (
                    core.replica.last_time_secs,
                    core.replica.state.chain_id.clone(),
                    core.replica.app_hash(),
                    core.replica.height,
                )
            };
            let now_secs = (self.time_source)();
            let kept = promote_deferred(
                &mut self.assembling,
                &mut self.pending,
                height.as_u64(),
                ScreenCtx {
                    chain_id: &chain_id,
                    at,
                    parent_time,
                    now_secs,
                    live: true,
                    recovery_day: self.node.cfg.recovered_from.as_ref().map(|r| r.day),
                    expected_app_hash,
                    deterministic: &|b: &Block| {
                        crate::block::deterministic_validity(b, &self.node.lock().replica.state).is_ok()
                    },
                },
            );
            if kept {
                persist_pending(&self.node, height.as_u64(), &self.pending);
            }
        }
        // Reply with every value this node already holds in
        // `pending` for THIS height — a fresh in-process round
        // change (the common case: a timeout advanced the round,
        // nothing crashed) or a value reloaded from `undecided.bin`
        // at startup (§ above `run`'s WAL-restore block). Filtered
        // by height, not round: `AppMsg::StartedRound`'s own
        // contract (`msgs.rs`, vendored) says only "reply with the
        // values you have, or an empty vector" — it does not require
        // an exact round match, and `on_proposed_value` (core-
        // consensus) itself queues a value whose round does not yet
        // match rather than discarding it, so handing back every
        // held value for the height is the more complete answer, not
        // an incorrect one.
        let values: Vec<ProposedValue<EdetContext>> = self
            .pending
            .iter()
            .filter(|(_, pv)| pv.block.height == height.as_u64())
            .map(|(id, pv)| ProposedValue {
                height,
                round: pv.round,
                valid_round: pv.valid_round,
                proposer: pv.proposer,
                value: EdetValue { id: *id, block: pv.block.clone() },
                // Only ever `Valid` reaches `pending` in the first
                // place (`screen`/`reassemble_proposal_part`,
                // `process_synced_value`, `GetValue`'s own build) —
                // an `Invalid` block is never inserted, so there is
                // nothing else this could honestly report.
                validity: Validity::Valid,
            })
            .collect();
        let _ = reply_value.send(values);
    }

    /// `AppMsg::GetValue`: builds a block, holds it, and streams it to the network.
    async fn on_get_value(
        &mut self,
        height: EdetHeight,
        round: Round,
        reply: Reply<LocallyProposedValue<EdetContext>>,
        timeout: Duration,
    ) -> Result<(), Box<dyn std::error::Error>> {
        // Lock only to snapshot the mempool, the last committed
        // timestamp, and the current app_hash; drop before streaming.
        let (txs, dry, last_time_secs, app_hash) = {
            let mut core = self.node.lock();
            // Bond-filtered: a transaction the gate would refuse once
            // the batch's earlier picks are charged costs block space
            // and buys nothing, since `apply` re-checks on commit.
            // Advisory and node-local — `screen` deliberately does not
            // consult it, so no vote ever turns on a headroom reading.
            let txs = core.proposable_batch(GET_VALUE_BATCH);
            // **The dry run's parent, under the lock that chose the batch**,
            // so both are of one: the copy of this generation a commit
            // published, shared, which the dry run copies again and brings
            // past the empty blocks since off the lock; a whole-ledger pass
            // here only where none is published (`NodeCore::dry_run_copy`);
            // and nothing for an empty batch, from which nothing can be left
            // out.
            let dry = (!txs.is_empty() && !self.propose_unchecked).then(|| core.dry_run_copy());
            (txs, dry, core.replica.last_time_secs, core.replica.app_hash())
        };
        // Pace an EMPTY block, and only an empty one — see
        // `EMPTY_BLOCK_INTERVAL`. The wait sits here, before the
        // block is built, so its timestamp is the one it is actually
        // proposed at. It also stalls this loop, which is why it is
        // bounded well inside the timeout consensus gave us: the
        // messages that queue behind it are the next height's, and
        // every Malachite timeout is longer than this wait. Not at a
        // height whose parent arrived through sync: what queues behind
        // the wait there is the next synced value.
        let parent_synced = parent_arrived_by_sync(self.synced_up_to, height.as_u64());
        let wait = propose_delay(
            !txs.is_empty(),
            parent_synced,
            self.last_block_at.elapsed(),
            timeout,
            self.empty_block_interval,
        );
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        // A proposer must never build a block it would itself
        // refuse in `screen` — clamp to `last_time_secs` so a node
        // whose own clock went backwards (a restart, a bad RTC)
        // proposes a valid (if slightly stale) timestamp instead of
        // one every honest validator, including this one on replay,
        // votes Invalid on. Never before this node's own clock
        // either, so a voter whose clock agrees with it within
        // `MAX_PAST_SKEW_SECS` finds it fresh, however long after its
        // parent it comes (`block::time_is_fresh`).
        let time_secs = (self.time_source)().max(last_time_secs);
        let txs = match dry {
            Some((source, deadline)) => self.dry_run(height.as_u64(), time_secs, txs, source, deadline).await,
            None => {
                if self.propose_unchecked && !txs.is_empty() {
                    say!(
                        "EDET_PROPOSE_UNCHECKED: height {height}'s batch of {} proposed without a dry run (a harness \
                         override)",
                        txs.len()
                    );
                }
                txs
            }
        };
        // App_hash is THIS node's own `Replica::app_hash()` — the
        // state it holds right now, before this height — never a
        // guess or a hash of the block this call is about to build.
        let block = Block { height: height.as_u64(), time_secs, app_hash, txs };
        let value = EdetValue::from_block(block.clone())
            .expect("Block always encodes: a finite in-memory struct serializing into a Vec cannot fail");
        self.pending.insert(
            value.id,
            PendingValue { round, valid_round: Round::Nil, proposer: self.own_address, block: block.clone() },
        );
        persist_pending(&self.node, height.as_u64(), &self.pending);

        let _ = reply.send(LocallyProposedValue::new(height, round, value.clone()));

        for msg in stream_value(self.own_address, height, round, Round::Nil, &block, value.id) {
            self.channels.network.send(NetworkMsg::PublishProposalPart(msg)).await?;
        }

        // **Harness-only** (`EDET_CONFLICTING_PROPOSALS`): a second
        // value for this round, valid on every count, in a stream of its
        // own. Consensus is told of the first alone, so only the first
        // has a signed `Proposal` behind it; what the second tests is
        // the application's side of a proposer that streams two.
        if self.conflicting_proposals {
            let other = EdetValue::from_block(conflicting_block(&block))
                .expect("Block always encodes: a finite in-memory struct serializing into a Vec cannot fail");
            // One write: a line another thread prints cannot land inside it.
            let line = format!(
                "EDET_CONFLICTING_PROPOSALS: streaming a second value for height {height} round {round}: {} \
                 beside {}\n",
                other.id, value.id
            );
            eprint!("{line}");
            let stream = conflicting_stream_id_for(height, round);
            for msg in stream_value_as(stream, self.own_address, height, round, Round::Nil, &other.block, other.id) {
                self.channels.network.send(NetworkMsg::PublishProposalPart(msg)).await?;
            }
        }
        Ok(())
    }

    /// **The proposer's dry run** (`replica::dry_run`): the batch as the commit
    /// would apply it at `time_secs`, on the copy taken with it, off the
    /// node's lock and on a blocking thread, so reads go on while it runs.
    /// The loop waits on it, as it waits on a commit; nothing commits
    /// meanwhile, since this loop is what commits, so a fresh copy the run
    /// asks for is of the same parent. What it found is settled under the lock
    /// (`NodeCore::settle_dry_run`); the copy it leaves is freed on another
    /// blocking thread, off the path to the proposal, and what that frees the
    /// trim thread hands back (`spawn_malloc_trim`).
    async fn dry_run(
        &self,
        height: u64,
        time_secs: u64,
        txs: Vec<crate::block::SignedTx>,
        source: crate::replica::ParentSource,
        deadline: crate::replica::Deadline,
    ) -> Vec<crate::block::SignedTx> {
        let node = self.node.clone();
        let batch = txs.clone();
        let ran = tokio::task::spawn_blocking(move || {
            // A shared parent is copied and replayed here, off the lock, for
            // the first pass and for each pass after an envelope is left out;
            // a parent copied under the lock is copied under it again for a
            // second pass.
            let (first, shared) = match source {
                crate::replica::ParentSource::Shared(shared) => (shared.parent(), Some(shared)),
                crate::replica::ParentSource::Copied(parent) => (*parent, None),
            };
            let again = || shared.as_ref().map_or_else(|| node.lock().replica.parent(), |s| s.parent());
            let (run, copy) = crate::replica::dry_run(first, again, time_secs, &batch, deadline);
            (run, batch, copy)
        })
        .await;
        match ran {
            Ok((run, batch, copy)) => {
                let kept = self.node.lock().settle_dry_run(height, batch, &run);
                drop(tokio::task::spawn_blocking(move || drop(copy)));
                kept
            }
            // Every panic on a copy is caught inside; this is a runtime
            // shutting down, and the batch goes as it would without the rule.
            Err(e) => {
                say!("proposer: height {height}: the dry run did not finish ({e}); the batch is proposed as it was");
                txs
            }
        }
    }

    /// `AppMsg::ExtendVote`: no extension is ever signed.
    fn on_extend_vote(&self, reply: Reply<Option<()>>) {
        // No vote extensions in scope (`Extension = ()`): every height
        // runs under `VoteExtensionPolicy::Disabled` (`height_params`),
        // the policy this message carries, under which `None` is the
        // one answer a precommit is signed with.
        let _ = reply.send(None);
    }

    /// `AppMsg::VerifyVoteExtensions`: nothing carries an extension, so nothing is refused.
    fn on_verify_vote_extensions(
        &self,
        extensions: Vec<(EdetAddress, ())>,
        reply: Reply<VoteExtensionVerdicts<EdetContext>>,
    ) {
        // Under `Disabled` upstream drops a precommit or a synced
        // certificate carrying an extension before it asks, so nothing
        // reaches here to judge; were it to, one verdict per extension,
        // in order, naming its validator, and `()` carries nothing to
        // refuse.
        let _ = reply.send(extensions.into_iter().map(|(address, ())| (address, Ok(()))).collect());
    }

    /// `AppMsg::RestreamProposal`: streams a held value again.
    async fn on_restream_proposal(
        &self,
        height: EdetHeight,
        round: Round,
        valid_round: Round,
        address: EdetAddress,
        value_id: EdetValueId,
    ) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(block) = self.pending.get(&value_id).map(|pv| pv.block.clone()) {
            for msg in stream_value(address, height, round, valid_round, &block, value_id) {
                self.channels.network.send(NetworkMsg::PublishProposalPart(msg)).await?;
            }
        }
        // Else: we no longer hold this value. `pending` is now
        // restored from `undecided.bin` at startup, so this is
        // narrow — it is still reachable for a
        // value from a height/round this node never actually saw
        // (joined mid-round; nothing was ever in `pending` to lose)
        // or one committed and cleared since. Documented limitation,
        // not a silent bug.
        Ok(())
    }

    /// `AppMsg::GetHistoryMinHeight`: the lowest height the store still holds.
    fn on_get_history_min_height(&self, reply: Reply<EdetHeight>) {
        // Read from the store rather than answered `1`: the WAL is
        // pruned below the last snapshot (`Store::prune_below`), so a
        // node that has been running long enough no longer holds its
        // early heights. Claiming to would turn every sync request for
        // one into a silent failure the peer cannot diagnose.
        let min = self.node.lock().replica.history_min_height();
        let _ = reply.send(EdetHeight::new(min));
    }

    /// `AppMsg::ReceivedProposalPart`: folds a part into its stream, asking the vote keeper first for a re-proposal of a value not held.
    async fn on_received_proposal_part(
        &mut self,
        from: PeerId,
        published_by: Option<PeerId>,
        part: StreamMessage<EdetProposalPart>,
        reply: Reply<Option<ProposedValue<EdetContext>>>,
    ) {
        // **A re-proposal of a value this node does not hold asks the
        // vote keeper whether a polka stands behind it** before the
        // part is folded in, since `screen` is not async and sets the
        // value's age aside only for a polka this node has found
        // (`PartStreams::polka_holds`). The lock is not held across
        // the wait.
        let at = self.node.lock().replica.height;
        let asked =
            published_by.and_then(|source| self.assembling.reproposal_closing(source, &part, at, &self.pending));
        if let Some((height, pol_round, id)) = asked {
            let held = if self.polka_unread {
                say!(
                    "polka for height {height} value {} not read: EDET_POLKA_UNREAD (a harness override)",
                    crate::block::hex32(&id.0)
                );
                false
            } else {
                polka_held(&self.channels.requests, height, pol_round, &id, POLKA_WAIT).await
            };
            if held {
                self.assembling.justify(height, pol_round, id);
            }
        }
        // Parent_time is this replica's own last-committed
        // timestamp (never a peer's claim); now_secs is this node's
        // own clock. `chain_id` is this replica's own state, the
        // same chain a signature must be bound to; `expected_app_hash`
        // is this replica's own `Replica::app_hash()`. All local
        // reads — no `.await` follows before they're consumed, so
        // nothing here holds the node lock across one.
        let (parent_time, chain_id, expected_app_hash, at) = {
            let core = self.node.lock();
            (
                core.replica.last_time_secs,
                core.replica.state.chain_id.clone(),
                core.replica.app_hash(),
                core.replica.height,
            )
        };
        let now_secs = (self.time_source)();
        let result = receive_part(
            &mut self.assembling,
            &mut self.pending,
            from,
            published_by,
            part,
            ScreenCtx {
                chain_id: &chain_id,
                at,
                parent_time,
                now_secs,
                live: true,
                recovery_day: self.node.cfg.recovered_from.as_ref().map(|r| r.day),
                expected_app_hash,
                deterministic: &|b: &Block| {
                    crate::block::deterministic_validity(b, &self.node.lock().replica.state).is_ok()
                },
            },
        );
        // Only a `Valid` result ever changed `pending`
        // (`reassemble_proposal_part` only inserts on that branch) —
        // skip the write otherwise, since it would just re-persist
        // whatever was already on disk.
        if let Some(pv) = &result {
            if pv.validity == Validity::Valid {
                persist_pending(&self.node, pv.height.as_u64(), &self.pending);
            }
        }
        let _ = reply.send(result);
    }

    /// `AppMsg::Decided`: commits the certified block; `Break` ends the loop, with the process's result.
    fn on_decided(
        &mut self,
        certificate: CommitCertificate<EdetContext>,
        reply: Reply<()>,
    ) -> ControlFlow<Result<(), Box<dyn std::error::Error>>> {
        // Committed here and acknowledged; consensus moves on at
        // `Finalized`, which follows it at once (no target time).
        let mut core = self.node.lock();
        // **Every failure here ends the loop** (`commit_certified` says
        // why no retry is safe). Returning exits `run`, which brings the
        // process down with the reason named rather than leaving a
        // validator that looks alive and commits nothing; a violated
        // invariant has also set `Replica::halted`, so until the process
        // is gone every read answers 503 with this height.
        let next_vs = match commit_certified(&mut core, &self.pending, &self.signing, &certificate) {
            Ok(set) => set,
            Err(why) => {
                say!(
                    "HALT: {why}. The WAL and the snapshot hold what reached the disk, and a restart \
                     resumes from there, replaying the consensus WAL rather than resetting it."
                );
                return ControlFlow::Break(Err(why.into()));
            }
        };
        // The key the set this commit left names for this validator at the
        // next height, which every signature reads without this lock
        // (`KeyRing::publish`), so no vote or attested read waits out a copy
        // of the ledger taken under it.
        self.signing.publish_named(core.replica.height + 1, &next_vs);
        self.last_block_at = Instant::now();
        self.pending.clear();
        // `pending` was not the only map this commit invalidates.
        // Reassembly buffers for the height just decided are dead, and
        // the only other thing that removes one is a transport `Fin` —
        // the one message a hostile sender withholds and a lost round
        // never produces.
        self.assembling.evict_decided(core.replica.height);
        // The set this commit left may name another validator.
        let sources = part_sources(&core.replica, &self.configured_peers);
        crate::engine_halt::listed(sources.iter().map(PeerId::to_string));
        self.assembling.admit(sources);
        // The persisted cache must not outlive what it caches, or a
        // restart would reload an already-decided height's blocks as if
        // they were still undecided.
        persist_pending(&self.node, core.replica.height, &self.pending);
        if let Some(path) = &self.status_path {
            // The cached root, not a fresh one.
            write_status(path, core.replica.height, core.replica.app_hash(), &core.replica.state.chain_id);
        }
        // **The halt height, for an upgrade.** This height is
        // committed and on disk; a snapshot is written at it, so the
        // build that starts next replays no block written under rules
        // it does not speak; and no further height is started, so
        // nothing is voted past it. A clean exit, since nothing is
        // wrong: the operator asked for exactly this.
        if self.halt_at.is_some_and(|h| core.replica.height >= h) {
            let height = core.replica.height;
            let snapshot = core.replica.snapshot_now().map_err(|e| e.to_string());
            drop(core);
            let _ = reply.send(());
            let line = match snapshot {
                Ok(_) => format!(
                    "HALT-AT: committed height {height} as asked and wrote a snapshot at it; this node \
                     starts no further height. Once every validator has stopped here, run `edet-node \
                     malachite upgrade --home DIR` with the new build on each home, then start them \
                     without --halt-at (doc/runbook.md, \"Coordinated protocol upgrade\").\n"
                ),
                Err(e) => format!(
                    "HALT-AT: committed height {height} as asked, but the snapshot at it failed: {e}. \
                     `upgrade` replays the log to this height instead, under the new build's rules.\n"
                ),
            };
            // One write: `eprintln!` with arguments writes the
            // unbuffered stderr a piece at a time, and where stdout
            // shares its file a log line the network threads print
            // as the peers close lands inside the sentence.
            let _ = std::io::Write::write_all(&mut std::io::stderr().lock(), line.as_bytes());
            crate::engine_halt::stop_on_purpose();
            return ControlFlow::Break(Ok(()));
        }
        self.next_start = Some((EdetHeight::new(core.replica.height + 1), next_vs));
        drop(core);
        let _ = reply.send(());
        ControlFlow::Continue(())
    }

    /// `AppMsg::Finalized`: starts the next height on the set the commit left.
    fn on_finalized(&mut self, certificate: CommitCertificate<EdetContext>, reply: Reply<HeightParams<EdetContext>>) {
        // The height this node committed at `Decided`, and the set that
        // commit left. The reply is that set's parameters, and consensus
        // starts the height after the finalized one on them. A `Finalized`
        // for any other height has no decision under it here, and is
        // answered with nothing: a stall that says why, never a height
        // started on a guessed set.
        match self.next_start.take() {
            Some((next, vset)) if next.as_u64() == certificate.height.as_u64() + 1 => {
                let _ = reply.send(height_params(vset));
            }
            other => say!(
                "Finalized at height {} with no commit of it behind it (next start {:?}): not starting a height",
                certificate.height,
                other.map(|(h, _)| h.as_u64())
            ),
        }
    }

    /// `AppMsg::GetDecidedValues`: the decided values of a peer's range, bounded.
    fn on_get_decided_values(
        &self,
        range: RangeInclusive<EdetHeight>,
        reply: Reply<Vec<RawDecidedValue<EdetContext>>>,
    ) {
        // **The range is a peer's.** Upstream's sync refuses one longer
        // than its batch, but the host contract leaves bounding it to
        // the application, so it is bounded here too: at most
        // `MAX_DECIDED_VALUES_PER_ANSWER` heights, and none this node
        // does not hold.
        let (first, last) = (range.start().as_u64(), range.end().as_u64());
        let last = last.min(first.saturating_add(MAX_DECIDED_VALUES_PER_ANSWER - 1));
        let mut values = Vec::new();
        for height in first..=last {
            let decided = self.node.lock().replica.decided_value_at(height).ok().flatten();
            let Some(value) = decided.and_then(|(block, cert_bytes)| {
                let value_bytes = block.encode().ok()?;
                let certificate = decode_commit_certificate(&cert_bytes).ok()?;
                Some(RawDecidedValue {
                    value_bytes: Bytes::from(value_bytes),
                    certificate: ExtendedCommitCertificate::from_commit_certificate_and_extensions(
                        certificate,
                        VoteExtensions::default(),
                    ),
                })
            }) else {
                break;
            };
            values.push(value);
        }
        let _ = reply.send(values);
    }

    /// `AppMsg::ProcessSyncedValue`: judges a synced block before it is held.
    fn on_process_synced_value(
        &mut self,
        height: EdetHeight,
        round: Round,
        proposer: EdetAddress,
        value_bytes: Bytes,
        certificate_value_id: EdetValueId,
        reply: Reply<SyncedValueOutcome<EdetContext>>,
    ) {
        let (parent_time, chain_id, expected_app_hash, at) = {
            let core = self.node.lock();
            (
                core.replica.last_time_secs,
                core.replica.state.chain_id.clone(),
                core.replica.app_hash(),
                core.replica.height,
            )
        };
        let now_secs = (self.time_source)();
        let result = process_synced_value(
            &mut self.pending,
            height,
            round,
            proposer,
            &value_bytes,
            certificate_value_id,
            ScreenCtx {
                chain_id: &chain_id,
                at,
                parent_time,
                now_secs,
                live: false,
                recovery_day: self.node.cfg.recovered_from.as_ref().map(|r| r.day),
                expected_app_hash,
                deterministic: &|b: &Block| {
                    crate::block::deterministic_validity(b, &self.node.lock().replica.state).is_ok()
                },
            },
        );
        // Same reasoning as `ReceivedProposalPart` — only a
        // `Valid` result touched `pending`.
        if let SyncedValueOutcome::Verdict(pv) = &result {
            if pv.validity == Validity::Valid {
                persist_pending(&self.node, pv.height.as_u64(), &self.pending);
                self.synced_up_to = self.synced_up_to.max(pv.height.as_u64());
            }
        }
        let _ = reply.send(result);
    }
}
