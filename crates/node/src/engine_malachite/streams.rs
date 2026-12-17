//! The proposal's stream: a block chunked out for gossip, and the parts of a peer's
//! proposal reassembled within the bounds one peer cannot outgrow.

use std::collections::{BTreeMap, BTreeSet};

use bytes::Bytes;
use malachitebft_app_channel::app::streaming::{StreamContent, StreamId, StreamMessage};
use malachitebft_app_channel::app::types::{PeerId, ProposedValue};
use malachitebft_core_types::{Round, Validity};

use crate::block::Block;
use crate::engine_context::{EdetAddress, EdetContext, EdetHeight, EdetProposalPart, EdetValue, EdetValueId};

use super::screen::{screen, screen_past_its_age, ScreenCtx};
use super::{
    MAX_CHUNKS_PER_STREAM, MAX_DEFERRED_PER_PEER, MAX_DEFER_AHEAD, MAX_PARTS_PER_STREAM, MAX_PENDING_PER_SOURCE,
    MAX_SOURCE_BYTES, MAX_STREAMS_PER_PEER, MAX_STREAM_BYTES, POLKA_ASKS_PER_SOURCE, PROPOSAL_CHUNK_BYTES,
    SCREENED_BLOCKS_PER_SOURCE, STRANGERS_NAMED,
};

// ---------------------------------------------------------------------------
// GetValue — build a block, chunk-stream it
// ---------------------------------------------------------------------------

/// A stable per-(height, round) stream identifier, mirroring the vendored
/// channel example's convention (`examples/channel/src/state.rs:365-370`).
pub(super) fn stream_id_for(height: EdetHeight, round: Round) -> StreamId {
    let mut bytes = Vec::with_capacity(16);
    bytes.extend_from_slice(&height.as_u64().to_be_bytes());
    bytes.extend_from_slice(&round.as_i64().to_be_bytes());
    StreamId::new(Bytes::from(bytes))
}

/// The stream id of the SECOND value a harness proposer streams for a round
/// (`EDET_CONFLICTING_PROPOSALS`): the round's own id with a byte appended, so
/// the two streams assemble apart at every receiver, keyed as they are by
/// (publisher, stream id).
pub(super) fn conflicting_stream_id_for(height: EdetHeight, round: Round) -> StreamId {
    let mut bytes = stream_id_for(height, round).to_bytes().to_vec();
    bytes.push(1);
    StreamId::new(Bytes::from(bytes))
}

/// Break `block` into a bounded chunk stream: `Init`, `Chunk×N`, the
/// business-level `Fin{block_hash}`, then the transport-level
/// `StreamContent::Fin` envelope that closes the stream — mirrors the
/// vendored channel example's `State::stream_proposal`
/// (`examples/channel/src/state.rs:339-363`), adapted to edet's bytes-
/// carrying `Init`/`Chunk`/`Fin` shape instead of the toy context's
/// factored-`u64` parts. Shared by `GetValue` (a freshly built value) and
/// `RestreamProposal` (re-publishing one this node already holds in
/// `pending`).
pub(super) fn stream_value(
    proposer: EdetAddress,
    height: EdetHeight,
    round: Round,
    pol_round: Round,
    block: &Block,
    block_id: EdetValueId,
) -> Vec<StreamMessage<EdetProposalPart>> {
    stream_value_as(stream_id_for(height, round), proposer, height, round, pol_round, block, block_id)
}

/// The second value a harness proposer streams for a round: the block's own
/// transactions, dated a second later. It passes every check a block faces
/// (`block::shape_validity`, `block::deterministic_validity`, the clock bounds
/// and the parent's commitment), so what separates it from the first is its id
/// and nothing a voter could refuse it for.
pub(super) fn conflicting_block(block: &Block) -> Block {
    Block { time_secs: block.time_secs.saturating_add(1), ..block.clone() }
}

/// `stream_value` under a stream id the caller names.
pub(super) fn stream_value_as(
    stream_id: StreamId,
    proposer: EdetAddress,
    height: EdetHeight,
    round: Round,
    pol_round: Round,
    block: &Block,
    block_id: EdetValueId,
) -> Vec<StreamMessage<EdetProposalPart>> {
    let mut msgs = Vec::new();
    let mut seq: u64 = 0;

    msgs.push(StreamMessage::new(
        stream_id.clone(),
        seq,
        StreamContent::Data(EdetProposalPart::Init { height, round, pol_round, proposer }),
    ));
    seq += 1;

    let bytes = block
        .encode()
        .expect("Block always encodes: a finite in-memory struct serializing into a Vec cannot fail");
    for (chunk_seq, chunk) in bytes.chunks(PROPOSAL_CHUNK_BYTES).enumerate() {
        msgs.push(StreamMessage::new(
            stream_id.clone(),
            seq,
            StreamContent::Data(EdetProposalPart::Chunk { seq: chunk_seq as u32, bytes: chunk.to_vec() }),
        ));
        seq += 1;
    }

    msgs.push(StreamMessage::new(
        stream_id.clone(),
        seq,
        StreamContent::Data(EdetProposalPart::Fin { block_hash: block_id.0 }),
    ));
    seq += 1;

    msgs.push(StreamMessage::new(stream_id, seq, StreamContent::Fin));
    msgs
}

/// Reassembly state for one in-flight stream, held under a `(peer, stream_id)`
/// key in `PartStreams`. `chunks` is keyed by each `Chunk`'s OWN `seq` field
/// (not the transport `StreamMessage::sequence`), so concatenation
/// (`Assembly::chunks.into_values()`, `BTreeMap` iterates in ascending key
/// order) is correct however the underlying chunks arrived.
#[derive(Default)]
struct Assembly {
    height: Option<EdetHeight>,
    round: Option<Round>,
    pol_round: Option<Round>,
    proposer: Option<EdetAddress>,
    chunks: BTreeMap<u32, Vec<u8>>,
    block_hash: Option<[u8; 32]>,
    /// Transport sequence numbers already folded into this stream — the
    /// vendored `PartStreamsMap::seen_sequences`, restored. Without it a peer
    /// can re-send the same slot indefinitely with one byte changed, and each
    /// re-send is a fresh gossipsub message that reaches this handler.
    seen_sequences: BTreeSet<u64>,
    /// Running total of `chunks`' payload bytes, so the caps are checked
    /// against what is actually retained rather than the chunk COUNT alone.
    bytes: usize,
}

/// The bounded, peer-segregated reassembly buffer — this file's equivalent of
/// the vendored channel example's `PartStreamsMap`
/// (`test/app/src/streaming.rs`), whose two defining properties the original
/// port dropped: it keys on `(peer_id, stream_id)`, and it refuses a
/// transport sequence it has already seen.
///
/// Peer segregation is what makes the buffer's contents attributable at all.
/// `stream_id_for` is a pure function of `(height, round)`, so any mesh peer
/// can compute the exact stream id an honest proposer will use; with one
/// shared entry per stream id, injecting a colliding `Chunk` seq with garbage
/// meant the honest proposer's bytes were overwritten (last writer wins) and
/// the reassembly failed its `Fin` hash check on every honest node — the
/// round stalls, repeatably, for as long as the attacker keeps sending. That
/// is per-round censorship by any peer, not just a validator. Segregated by
/// peer, an injected chunk lands in the INJECTOR's own entry and the honest
/// stream reassembles untouched.
///
/// **The key is the part's PUBLISHER, never the peer that delivered it**
/// (`receive_part`): gossipsub's `message.source` under
/// `MessageAuthenticity::Signed` with `ValidationMode::Strict`, the
/// authenticated originating peer, so a Byzantine peer cannot file its parts
/// under someone else's identity, and the parts of one proposal group together
/// whichever peers relay them.
///
/// **But a source is only whoever signed the message**, and anyone can mint a
/// key: a peer relays messages signed by as many identities as it likes. So a
/// part is admitted only from a SOURCE this node knows (`admit`): a peer id of
/// a consensus key the ledger's set names, or one the operator configured,
/// which covers a validator that rotated its key and still runs on its old
/// transport identity. Each gets its own allowance; a stranger gets nothing.
///
/// Safety was never the issue and is unchanged: a node still needs the
/// proposer's signed `Proposal` for the value to be voted on, and the `Fin`
/// hash check still means mixed or tampered bytes produce `None` rather than
/// a wrong value. What this closes is liveness — memory, and the stall.
#[derive(Default)]
pub(super) struct PartStreams {
    streams: BTreeMap<(PeerId, StreamId), Assembly>,
    /// Completed proposals for a height whose PARENT this node has not
    /// committed, held until it has (`screen`, `promote_deferred`).
    pub(super) deferred: BTreeMap<EdetValueId, Deferred>,
    /// Who may stream a proposal to this node (`admit`).
    sources: BTreeSet<PeerId>,
    /// Completed proposals each source added to `pending` since the last
    /// commit (`MAX_PENDING_PER_SOURCE`).
    completed: BTreeMap<PeerId, usize>,
    /// Bytes each source has had screened, by height
    /// (`SCREENED_BLOCKS_PER_SOURCE`).
    screened: BTreeMap<(PeerId, u64), usize>,
    /// Readings of the vote keeper each source has bought, by height
    /// (`POLKA_ASKS_PER_SOURCE`).
    pub(super) asked: BTreeMap<(PeerId, u64), usize>,
    /// The height consensus is deciding and the rounds it has started there.
    rounds: Option<(u64, usize)>,
    /// Polkas this node's vote keeper held when it was asked, by (height,
    /// round, value id) (`justify`): facts about the keeper, so one asked for
    /// by a stream that turns out to be forged is no more than a true line.
    justified: BTreeSet<(u64, Round, EdetValueId)>,
    /// Refused strangers named in the log so far, and the parts refused
    /// beyond them.
    strangers: BTreeSet<PeerId>,
    stranger_parts: u64,
    /// Parts refused for naming no publisher (`receive_part`).
    anonymous_parts: u64,
}

/// A reassembled proposal held back until this node can judge it.
pub(super) struct Deferred {
    from: PeerId,
    value: PendingValue,
    bytes: usize,
}

/// **A part the buffer refuses is said, never swallowed.** A refusal is the
/// difference between a round that decides and one that prevotes Nil at the
/// propose timeout, and a node that refuses silently stalls with a log that
/// reads healthy: every line in it is a vote, and the one thing it does not
/// say is why this node had no value to vote for. Two words per refusal —
/// which stream and which bound — is what turns "node 1 prevoted Nil for
/// three rounds" into a cause.
pub(super) fn refused(key: &(PeerId, StreamId), sequence: u64, why: &str) {
    say!("proposal part refused: peer {} stream {:?} sequence {sequence}: {why}", key.0, key.1);
}

impl PartStreams {
    /// A buffer admitting `sources`.
    pub(super) fn admitting(sources: BTreeSet<PeerId>) -> Self {
        PartStreams { sources, ..Default::default() }
    }

    /// Who may stream to this node now, and nothing kept from anyone else.
    pub(super) fn admit(&mut self, sources: BTreeSet<PeerId>) {
        self.streams.retain(|(peer, _), _| sources.contains(peer));
        self.deferred.retain(|_, d| sources.contains(&d.from));
        self.sources = sources;
    }

    /// Whether `key`'s source may stream to this node; a refusal is logged,
    /// by name for the first `STRANGERS_NAMED` strangers and as a count after.
    fn admitted(&mut self, key: &(PeerId, StreamId), sequence: u64) -> bool {
        if self.sources.contains(&key.0) {
            return true;
        }
        if self.strangers.len() < STRANGERS_NAMED && self.strangers.insert(key.0) {
            refused(key, sequence, "not a validator's peer id nor a configured peer; its further parts are not logged");
        } else {
            self.stranger_parts += 1;
            if self.stranger_parts.is_power_of_two() {
                say!("proposal parts refused from unknown sources: {} more", self.stranger_parts);
            }
        }
        false
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.streams.len()
    }

    /// The transport sequence numbers every assembly holds, together: what
    /// `Assembly::seen_sequences` keeps for as long as its stream is in flight.
    pub(super) fn sequences(&self) -> usize {
        self.streams.values().map(|a| a.seen_sequences.len()).sum()
    }

    #[cfg(test)]
    pub(super) fn buffered_bytes(&self) -> usize {
        self.streams.values().map(|a| a.bytes).sum::<usize>() + self.deferred.values().map(|d| d.bytes).sum::<usize>()
    }

    /// What one source holds: its streams and its held-back proposals.
    pub(super) fn source_bytes(&self, peer: &PeerId) -> usize {
        self.streams
            .iter()
            .filter(|((p, _), _)| p == peer)
            .map(|(_, a)| a.bytes)
            .sum::<usize>()
            + self
                .deferred
                .values()
                .filter(|d| &d.from == peer)
                .map(|d| d.bytes)
                .sum::<usize>()
    }

    /// Count a completed proposal from `peer` into `pending`, or refuse it at
    /// the source's cap. `already` is a value `pending` holds, which costs
    /// nothing.
    fn complete(&mut self, key: &(PeerId, StreamId), sequence: u64, already: bool) -> bool {
        if already {
            return true;
        }
        let n = self.completed.entry(key.0).or_default();
        if *n >= MAX_PENDING_PER_SOURCE {
            refused(key, sequence, &format!("{n} proposals from this source already await the next commit"));
            return false;
        }
        *n += 1;
        true
    }

    /// Consensus started `round` at `height`: every source may have one more
    /// block screened there.
    pub(super) fn started(&mut self, height: u64, round: Round) {
        self.rounds = Some((height, usize::try_from(round.as_i64()).map_or(0, |r| r + 1)));
    }

    /// Record that this node's vote keeper holds a polka for `id` at `round` of
    /// `height`.
    pub(super) fn justify(&mut self, height: u64, round: Round, id: EdetValueId) {
        self.justified.insert((height, round, id));
    }

    /// Whether a polka for `id` at `round` of `height` was found in the vote
    /// keeper.
    pub(super) fn polka_holds(&self, height: u64, round: Round, id: &EdetValueId) -> bool {
        self.justified.contains(&(height, round, *id))
    }

    /// **The re-proposal `part` closes, when this node has reason to ask whether
    /// a polka stands behind it**: the transport `Fin` of a stream that named a
    /// round of the polka (`pol_round` defined and before its own round) for the
    /// height this node is deciding, for a value it does not already hold
    /// (`pending` holds the ones it voted for, which are never asked their age).
    /// The height, the round of the polka and the value id the stream claims,
    /// or `None`: the rare stream that needs the answer is the one that asks,
    /// and a part that completes nothing costs the keeper nothing. A source
    /// buys a bounded number of readings a height (`POLKA_ASKS_PER_SOURCE`),
    /// since a stream a few bytes long is enough to ask for one.
    pub(super) fn reproposal_closing(
        &mut self,
        source: PeerId,
        part: &StreamMessage<EdetProposalPart>,
        at: u64,
        pending: &BTreeMap<EdetValueId, PendingValue>,
    ) -> Option<(u64, Round, EdetValueId)> {
        if !matches!(part.content, StreamContent::Fin) {
            return None;
        }
        let key = (source, part.stream_id.clone());
        let a = self.streams.get(&key)?;
        let (height, round, pol_round, hash) = (a.height?.as_u64(), a.round?, a.pol_round?, a.block_hash?);
        let id = EdetValueId(hash);
        let held = pending.get(&id).is_some_and(|pv| pv.block.height == height);
        if height != at + 1 || !pol_round.is_defined() || pol_round >= round || held {
            return None;
        }
        let rounds = self.rounds.filter(|&(h, _)| h == height).map_or(0, |(_, r)| r);
        let spent = self.asked.entry((source, height)).or_default();
        if *spent >= POLKA_ASKS_PER_SOURCE + rounds {
            refused(
                &key,
                part.sequence,
                &format!("{spent} readings of the vote keeper already bought at height {height}"),
            );
            return None;
        }
        *spent += 1;
        Some((height, pol_round, id))
    }

    /// Count `bytes` a completed stream asks this node to screen at `height`,
    /// or refuse it at the source's allowance
    /// (`SCREENED_BLOCKS_PER_SOURCE`). Asked before a signature is verified.
    fn screen_allowed(&mut self, key: &(PeerId, StreamId), sequence: u64, height: u64, bytes: usize) -> bool {
        let rounds = self.rounds.filter(|&(h, _)| h == height).map_or(0, |(_, r)| r);
        let allowance = (SCREENED_BLOCKS_PER_SOURCE + rounds) * crate::block::MAX_BLOCK_BYTES;
        let spent = self.screened.entry((key.0, height)).or_default();
        if *spent + bytes > allowance {
            refused(
                key,
                sequence,
                &format!("{spent} bytes from this source already screened at height {height}, of {allowance}"),
            );
            return false;
        }
        *spent += bytes;
        true
    }

    /// Hold a reassembled proposal until its parent commits. Bounded like the
    /// streams it came from: per peer, and by the same byte ceiling, refusing
    /// rather than evicting so a flooding peer fills only its own allowance.
    fn defer(&mut self, key: &(PeerId, StreamId), sequence: u64, id: EdetValueId, value: PendingValue, bytes: usize) {
        if self.deferred.contains_key(&id) {
            return;
        }
        let held = self.deferred.values().filter(|d| d.from == key.0).count();
        if held >= MAX_DEFERRED_PER_PEER {
            refused(key, sequence, &format!("{held} proposals already held back from this peer"));
            return;
        }
        if self.source_bytes(&key.0) + bytes > MAX_SOURCE_BYTES {
            refused(key, sequence, &format!("holding back {bytes} more bytes would exceed this source's allowance"));
            return;
        }
        self.deferred.insert(id, Deferred { from: key.0, value, bytes });
    }

    /// Whether any proposal is held back for `height`.
    pub(super) fn has_deferred(&self, height: u64) -> bool {
        self.deferred.values().any(|d| d.value.block.height == height)
    }

    /// Every proposal held back for `height`, removed.
    pub(super) fn take_deferred(&mut self, height: u64) -> Vec<(EdetValueId, PendingValue)> {
        let ids: Vec<EdetValueId> = self
            .deferred
            .iter()
            .filter(|(_, d)| d.value.block.height == height)
            .map(|(id, _)| *id)
            .collect();
        ids.into_iter()
            .filter_map(|id| self.deferred.remove(&id).map(|d| (id, d.value)))
            .collect()
    }

    /// The entry this part belongs to, or `None` when a bound refuses it:
    /// the caps (for a stream not already in flight) or the sequence dedup.
    ///
    /// A full allowance refuses NEW streams rather than evicting an existing
    /// one to make room. Eviction would be the wrong direction: a peer that
    /// can force an eviction can flush every honest stream on demand, which is
    /// the censorship this segregation exists to stop. Refusing means a
    /// flooding source fills its OWN allowance and nobody else's.
    fn accept(&mut self, key: &(PeerId, StreamId), sequence: u64) -> Option<&mut Assembly> {
        if !self.streams.contains_key(key) {
            let held = self.streams.keys().filter(|(peer, _)| *peer == key.0).count();
            if held >= MAX_STREAMS_PER_PEER {
                refused(key, sequence, &format!("{held} streams in flight from this peer"));
                return None;
            }
            self.streams.insert(key.clone(), Assembly::default());
        }
        let assembly = self.streams.get_mut(key)?;
        // An honest stream folds in its `Init`, at most `MAX_CHUNKS_PER_STREAM`
        // chunks and its `Fin` (the transport `Fin` closes it and is never
        // kept), so a sequence past those is refused before it is kept: a
        // source cannot grow the set past the parts a proposal has.
        if assembly.seen_sequences.len() >= MAX_PARTS_PER_STREAM {
            refused(key, sequence, &format!("{MAX_PARTS_PER_STREAM} parts already folded in"));
            return None;
        }
        if !assembly.seen_sequences.insert(sequence) {
            refused(key, sequence, "transport sequence already folded in");
            return None;
        }
        Some(assembly)
    }

    fn remove(&mut self, key: &(PeerId, StreamId)) -> Option<Assembly> {
        self.streams.remove(key)
    }

    /// Drop every stream a commit made irrelevant. Called from `Decided`,
    /// which must not clear `pending` and leave this map untouched, or the
    /// only thing that ever shrank it was a transport `Fin`, i.e. the one
    /// message a hostile sender withholds and a lost/aborted honest round
    /// never produces.
    ///
    /// A stream survives only if it has NAMED a height above the one just
    /// decided. Anything at or below it is for a height already settled, and
    /// anything that has not named a height by the time a commit lands is
    /// unattributable — either garbage, or an honest stream whose `Init` was
    /// lost, and the cost of being wrong about the second is one restream
    /// (the `Fin` hash check turns a partial reassembly into `None`, never a
    /// wrong value).
    pub(super) fn evict_decided(&mut self, committed: u64) {
        self.streams.retain(|_, a| a.height.is_some_and(|h| h.as_u64() > committed));
        self.deferred.retain(|_, d| d.value.block.height > committed);
        self.completed.clear();
        self.screened.retain(|&(_, h), _| h > committed);
        self.justified.retain(|&(h, _, _)| h > committed);
        self.asked.retain(|&(_, h), _| h > committed);
    }
}

/// Everything `run`'s `pending` map needs to hold onto per undecided
/// value — the `Block` itself (what `verify_decided`/`GetDecidedValues` care
/// about, keyed by value id regardless of round) PLUS the round metadata
/// (`AppMsg::StartedRound`'s `ProposedValue::{round,valid_round,proposer}`)
/// that only matters for replaying the value back into consensus. Without the persisted cache
/// `pending` held a bare `Block`; that was enough for the value-id lookups
/// but threw away exactly what `StartedRound` needs to answer honestly, so
/// this widens the map's value type instead of adding a second map to keep
/// in sync — one insert, one clear, one source of truth.
///
/// `round`/`valid_round`/`proposer` are set from whichever of the two ways a
/// block enters `pending`: this node's own `GetValue` (proposer =
/// `own_address`, `valid_round = Round::Nil` — a fresh proposal, no prior
/// polka) or a peer's stream/sync value (round/valid_round/proposer exactly
/// as the proposer signed them, threaded through unchanged).
#[derive(Clone)]
pub(super) struct PendingValue {
    pub(super) round: Round,
    pub(super) valid_round: Round,
    pub(super) proposer: EdetAddress,
    pub(super) block: Block,
}

/// **A part is its PUBLISHER's, whichever peer delivered it**
/// (`AppMsg::ReceivedProposalPart`): `published_by` is the source gossipsub
/// signed the message with, and `from` the neighbour whose connection carried
/// this copy. The two differ once a part is relayed, and every node relays
/// what it receives, so keyed on `from` the parts of one proposal would split
/// between the peers that happened to deliver them first, a stranger's parts
/// relayed by a validator would be admitted on that validator's allowance,
/// and a validator's parts relayed first by a stranger would be refused
/// (gossipsub delivers a message once, so the validator's own copy never
/// comes). The
/// publisher is the one identity a part carries that nobody else can claim,
/// and `PartStreams` admits only the ones the ledger and the operator name, so
/// an allowance per publisher is one per party. A part naming no publisher is
/// refused: neither transport this node runs delivers one (gossipsub signs
/// every message, the broadcast names its sender), and it could be filed
/// under nobody.
pub(super) fn receive_part(
    streams: &mut PartStreams,
    pending: &mut BTreeMap<EdetValueId, PendingValue>,
    from: PeerId,
    published_by: Option<PeerId>,
    part: StreamMessage<EdetProposalPart>,
    ctx: ScreenCtx<'_>,
) -> Option<ProposedValue<EdetContext>> {
    let Some(source) = published_by else {
        streams.anonymous_parts += 1;
        if streams.anonymous_parts.is_power_of_two() {
            say!(
                "proposal part refused: peer {from} delivered one naming no publisher, and a part is admitted from \
                 a known publisher only ({} so far)",
                streams.anonymous_parts
            );
        }
        return None;
    };
    reassemble_proposal_part(streams, pending, source, part, ctx)
}

/// Fold one received `StreamMessage` into `streams`, completing and removing
/// that stream's entry (and recording the reassembled block into `pending`)
/// only on the transport-level `StreamContent::Fin` envelope that closes the
/// stream. Returns `Some` only when the reassembled bytes decode AND their
/// hash matches the `Fin{block_hash}` part the proposer signed — this hash
/// check is what makes the whole scheme safe even though it does NOT guard
/// against out-of-order delivery: an incomplete or wrongly-ordered
/// reassembly will either fail to decode or produce the wrong hash, never a
/// silently-accepted wrong value — it only ever produces a spurious `None`
/// (the caller must re-request/resend), never a false `Some`. Verifying that
/// property against a REAL reordering transport is exactly the job.
///
/// Segregated by the part's publisher (`source`, see `receive_part`) and
/// bounded on every axis — see `PartStreams`, which is where all of that
/// lives. Everything a part can do to this node's memory is decided by
/// `PartStreams::accept` before a single byte is retained; this function only
/// ever folds a part the buffer has already agreed to hold.
pub(super) fn reassemble_proposal_part(
    streams: &mut PartStreams,
    pending: &mut BTreeMap<EdetValueId, PendingValue>,
    source: PeerId,
    part: StreamMessage<EdetProposalPart>,
    ctx: ScreenCtx<'_>,
) -> Option<ProposedValue<EdetContext>> {
    let StreamMessage { stream_id, sequence, content } = part;
    let key = (source, stream_id);
    if !streams.admitted(&key, sequence) {
        return None;
    }
    match content {
        StreamContent::Data(EdetProposalPart::Init { height, round, pol_round, proposer }) => {
            // **A stream names a height this node could vote on, or none.**
            // One naming a far height outlived every commit (a stream is
            // evicted once a commit passes the height it names), so it held
            // its source's slots for ever.
            let h = height.as_u64();
            if h <= ctx.at || h > ctx.at + 1 + MAX_DEFER_AHEAD {
                refused(&key, sequence, &format!("names height {h}, this node is deciding {}", ctx.at + 1));
                return None;
            }
            let a = streams.accept(&key, sequence)?;
            a.height = Some(height);
            a.round = Some(round);
            a.pol_round = Some(pol_round);
            a.proposer = Some(proposer);
            None
        }
        StreamContent::Data(EdetProposalPart::Chunk { seq, bytes }) => {
            // Checked against the WHOLE buffer before the entry is even
            // reached, so one oversized chunk cannot be admitted by a stream
            // that happens to be under its own ceiling.
            if bytes.len() > MAX_STREAM_BYTES || streams.source_bytes(&source) + bytes.len() > MAX_SOURCE_BYTES {
                refused(&key, sequence, &format!("{} bytes would exceed this source's allowance", bytes.len()));
                return None;
            }
            let a = streams.accept(&key, sequence)?;
            if a.chunks.len() >= MAX_CHUNKS_PER_STREAM || a.bytes + bytes.len() > MAX_STREAM_BYTES {
                refused(&key, sequence, &format!("stream holds {} chunks, {} bytes", a.chunks.len(), a.bytes));
                return None;
            }
            // First writer wins per chunk `seq`, so a peer cannot rewrite a
            // slot it already filled: the retained bytes only ever grow by
            // what `a.bytes` was just checked against, and there is no
            // sequence of parts that makes the accounting drift from the
            // map. (Between peers the question does not arise — a peer only
            // ever writes into its own entry.)
            if a.chunks.contains_key(&seq) {
                return None;
            }
            a.bytes += bytes.len();
            a.chunks.insert(seq, bytes);
            None
        }
        StreamContent::Data(EdetProposalPart::Fin { block_hash }) => {
            streams.accept(&key, sequence)?.block_hash = Some(block_hash);
            None
        }
        StreamContent::Fin => {
            let Some(assembly) = streams.remove(&key) else {
                refused(&key, sequence, "closed a stream this node never opened");
                return None;
            };
            let (Some(height), Some(round), Some(pol_round), Some(proposer), Some(block_hash)) =
                (assembly.height, assembly.round, assembly.pol_round, assembly.proposer, assembly.block_hash)
            else {
                refused(
                    &key,
                    sequence,
                    &format!(
                        "closed with {} chunk(s), init {}, fin {}",
                        assembly.chunks.len(),
                        assembly.height.is_some(),
                        assembly.block_hash.is_some()
                    ),
                );
                return None;
            };
            let chunks = assembly.chunks.len();
            let bytes: Vec<u8> = assembly.chunks.into_values().flatten().collect();
            // Hash the RAW reassembled bytes, not `Block::hash()` on the
            // decoded result: `edet_state::codec::decode` tolerates trailing
            // garbage in its input (it does not require the whole buffer to
            // be consumed), so re-encoding a successfully-decoded block and
            // hashing THAT would silently absorb any tampering appended
            // after a valid encoding — the hash must cover exactly what was
            // transmitted, not a cleaned-up re-derivation of it.
            if crate::block::sha256(&bytes) != block_hash {
                // Reassembled bytes that do not match what the proposer signed
                // are never trusted — and a mismatch at height `h` with `n`
                // chunks is what a lost chunk looks like from here.
                refused(
                    &key,
                    sequence,
                    &format!("height {height} round {round}: {chunks} chunk(s) do not hash to the Fin"),
                );
                return None;
            }
            let Ok(block) = Block::decode(&bytes) else {
                refused(&key, sequence, &format!("height {height} round {round}: the bytes do not decode"));
                return None;
            };
            // **The value is the canonical encoding, or it is nothing.** The
            // decoder stops where a block ends and ignores what follows, so a
            // proposer could stream a valid block with bytes appended, hash
            // the whole, and have THAT hash decided — a value id no other
            // path can reproduce: value sync, `GetDecidedValues`, the undecided
            // reload and `RestreamProposal` all re-encode the block, and the
            // re-encoding hashes to something else. A node catching up would
            // then hold a certificate for an id it cannot derive from the
            // block that certificate decided. Refusing any byte string that is
            // not exactly the block's own encoding makes the id a function of
            // the block on every path.
            if block.encode().ok().as_deref() != Some(bytes.as_slice()) {
                refused(
                    &key,
                    sequence,
                    &format!("height {height} round {round}: the bytes are not the block's canonical encoding"),
                );
                return None;
            }
            // **An amount that is not a number never reaches consensus**, not
            // even as `Invalid`: upstream writes every value it is handed to
            // its consensus log, whatever its verdict, and the log is JSON,
            // which writes such an `f64` as `null` and refuses to read it back
            // (`Tx::amounts_finite`). Handed over, it is an entry every honest
            // node's restart hangs on as a corrupted log. Unheard, this node
            // prevotes nil at the propose timeout, as for a proposal it never
            // received.
            if !block.amounts_finite() {
                refused(
                    &key,
                    sequence,
                    &format!("height {height} round {round}: it carries an amount that is not a finite number"),
                );
                return None;
            }
            let value = EdetValue { id: EdetValueId(block_hash), block: block.clone() };
            // The Fin-hash check above only proves these bytes are the ones
            // the proposer streamed — that they are AUTHENTIC, not that they
            // are VALID. Whether the transactions inside carry real signatures
            // is a separate question, and it must be answered HERE, before
            // this node votes: see `screen`. A value this node already holds
            // for this height passed it against this parent (`pending` is
            // cleared at every commit), so a re-proposal of it in a later
            // round costs nothing; anything else is counted against its
            // source's allowance first.
            let known = pending.get(&value.id).is_some_and(|pv| pv.block.height == height.as_u64());
            if !known && !streams.screen_allowed(&key, sequence, height.as_u64(), bytes.len()) {
                return None;
            }
            // **A value more than two thirds of the power prevoted is not
            // judged by its age.** More than a third of the honest power found
            // it fresh when it was proposed, which is the judgement the bound
            // exists to take, and a validator that was away while it was
            // proposed has no better one. The polka is this node's own: the
            // vote keeper holds it at the round the re-proposal names
            // (`polka_held`), never the stream's word for it. Only the age is
            // set aside; every other check below is asked.
            let stale = ctx.live
                && height.as_u64() == ctx.at + 1
                && !crate::block::time_is_fresh(block.time_secs, ctx.now_secs);
            let justified = !known && stale && streams.polka_holds(height.as_u64(), pol_round, &value.id);
            let validity = if known {
                Validity::Valid
            } else if justified {
                screen_past_its_age(&block, height.as_u64(), ctx)
            } else {
                screen(&block, height.as_u64(), ctx)
            };
            let pv = PendingValue { round, valid_round: pol_round, proposer, block };
            // **A proposal whose parent this node has not committed is held,
            // not voted on.** Consensus keeps a value for a height it has not
            // reached with the validity it was handed and replays it when it
            // gets there, without asking again — so a `Valid` answered here,
            // before the parent's app hash, time and state can be read, would
            // be the vote this node casts at that height. It is handed over at
            // `StartedRound`, screened in full (`promote_deferred`).
            if validity == Validity::Valid && height.as_u64() > ctx.at + 1 {
                if height.as_u64() <= ctx.at + 1 + MAX_DEFER_AHEAD {
                    streams.defer(&key, sequence, value.id, pv, bytes.len());
                } else {
                    refused(&key, sequence, &format!("height {height} is past the {MAX_DEFER_AHEAD} held ahead"));
                }
                return None;
            }
            if validity == Validity::Valid {
                if !streams.complete(&key, sequence, pending.contains_key(&value.id)) {
                    return None;
                }
                // **Two values from one proposer for one round are said.** An
                // honest proposer streams one per round (a re-proposal is
                // another round's), so a second is a proposer that streamed two;
                // consensus is handed both, and decides only the one its signed
                // proposal names.
                let beside = pending
                    .iter()
                    .find(|(id, p)| {
                        **id != value.id
                            && p.proposer == proposer
                            && p.round == round
                            && p.block.height == height.as_u64()
                    })
                    .map(|(id, _)| *id);
                pending.insert(value.id, pv);
                if let Some(beside) = beside {
                    // One write, so a harness reading the log finds the line whole.
                    let line = format!(
                        "proposer {proposer} streamed two values for height {height} round {round}: {beside} and {}\n",
                        value.id
                    );
                    eprint!("{line}");
                }
                if justified {
                    say!(
                        "proposal accepted past the age bound: height {height} value {} is dated {}, {} s before \
                         this node's clock, and a polka for it stands at round {pol_round} (doc/runbook.md, \
                         \"Clocks\")",
                        crate::block::hex32(&value.id.0),
                        value.block.time_secs,
                        ctx.now_secs - value.block.time_secs
                    );
                }
            }
            Some(ProposedValue { height, round, valid_round: pol_round, proposer, value, validity })
        }
    }
}
