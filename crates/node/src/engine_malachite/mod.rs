//! The embedded consensus driver: the edet-owned `Context`
//! (`engine_context.rs`) wired into every handler of the engine's application
//! channel (the paper's §Implementation).
//!
//! **`run` is the consensus a validator runs.** `edet-node malachite` builds an
//! `engine_node::EdetApp`, whose `start` starts the Malachite engine
//! (`malachitebft_app_channel::start_engine`) and spawns `run` over its channels
//! — over a real libp2p mesh, with real signatures and the real wire codec.
//! `tests/malachite_cluster.rs` drives four validator PROCESSES over loopback
//! and asserts they commit and agree; `tests/malachite_byzantine.rs` puts a
//! misbehaving proposer among them. Neither is a substitute for a network with
//! adversarial latency and partitions, which is a pilot's job rather than a
//! test suite's.
//!
//! Unit-tested here in-process, without a network: the chunk-streaming
//! (`GetValue`) and reassembly (`ReceivedProposalPart`) round trip
//! (`stream_value`/`reassemble_proposal_part`), the pre-vote screen
//! (`screen`) and the proposals it holds back until their parent commits,
//! synced-value decoding (`ProcessSyncedValue`), commit-certificate
//! verification gating `Decided` before anything reaches the replica — a
//! certificate not signed by 2/3+ of a height's real validator set never
//! commits, whatever block a node holds (`verify_decided`) — and the
//! certificate's own WAL-facing byte codec
//! (`encode_commit_certificate`/`decode_commit_certificate`).
//!
//! One narrower limitation lives inside the handlers: `ReceivedProposalPart`'s
//! reassembly trusts in-order delivery within one stream — it never falsely
//! ACCEPTS a mis-reassembled value (the `Fin` hash check catches that), but a
//! reordered transport can cause a spurious `None` (see
//! `reassemble_proposal_part`'s doc comment). The buffer under it is
//! segregated by sending peer and bounded on every axis a peer controls
//! (`PartStreams`).
//!
//! Behind the `malachite` feature, which is not a default one; `just ci`
//! builds, lints and tests it.

use std::time::Duration;

mod certificate;
mod heads;
mod run;
mod screen;
mod snapshot;
mod status;
mod streams;
mod sync;
#[cfg(test)]
mod tests;
mod undecided;

#[cfg(test)]
pub(crate) use certificate::certified_bundle;
pub(crate) use certificate::panic_message;
#[cfg(feature = "fuzzing")]
pub(crate) use certificate::{decode_commit_certificate, encode_commit_certificate};
pub use heads::{log_aside, HeadTally, LogAside};
pub use run::run;
pub use snapshot::{
    certified_state, export_snapshot, import_snapshot, upgrade_home, Certified, SnapshotBundle, Upgraded,
};
pub(crate) use sync::{consensus_key_at, part_sources};
pub use undecided::{
    adopt_undecided, export_undecided, Backing, HeldValue, UndecidedAdopted, UndecidedExported, UndecidedFile,
};

/// The proposer's batch size, and the block-validity ceiling, which are one
/// number (`block::MAX_TXS_PER_BLOCK`) because a proposer that could build a
/// block the rule refuses would be a liveness fault, and a rule looser than the
/// proposer would bound nothing. The batch's bytes are bounded the same way
/// (`block::MAX_BLOCK_BYTES`, inside `proposable_batch`).
const GET_VALUE_BATCH: usize = crate::block::MAX_TXS_PER_BLOCK;

/// The floor between two EMPTY blocks.
///
/// **An empty block produced twice within the same second cannot change
/// anything the ledger keeps.** It carries no transactions by definition, and
/// the only other thing a block advances — the epoch — moves at most once per
/// wall-clock second, because `begin_block` is idempotent within a second (the
/// is idempotent within a second). So the second one is pure cost, and unpaced it is a great deal of
/// cost: a validator with nobody to wait for commits as fast as the CPU
/// allows. Measured on a solo node: 1.87M heights and 500 MB of store in 26
/// minutes on a desktop, and on a phone the store passed 86 MB at 116% CPU —
/// a handset writing continuously to flash to record that nothing happened.
///
/// One second, not more: the epoch catch-up on a fresh chain needs a block per
/// jump (`MAX_EPOCH_ADVANCE_PER_BLOCK`), and those blocks are empty, so a
/// longer floor would slow the one thing empty blocks are good for. Nothing
/// paces a block that CARRIES transactions — latency there is the point —
/// nor a node catching up: the wait sits in the app loop, so at each height a
/// syncing node led it held the next synced value back a second, and catch-up
/// ran at about N blocks a second at N validators.
const EMPTY_BLOCK_INTERVAL: Duration = Duration::from_secs(1);

/// How long to wait before proposing, given what there is to propose.
///
/// Pure so it can be tested without a clock: consensus hands `GetValue` a
/// `timeout` ("maximum time allowed for the application to respond"), and the
/// answer must stay well inside it — a proposer that misses its own slot
/// hands the round to the next one, which is a worse failure than a fast
/// empty block. Half is the margin.
///
/// `interval` is `EMPTY_BLOCK_INTERVAL` on every node; `EDET_EMPTY_BLOCK_MS` is
/// a harness-only override, like `EDET_SNAPSHOT_INTERVAL`, for the one
/// measurement whose subject is the consensus round trip rather than the pace
/// (`just latency`).
///
/// `parent_synced`: the block below this height arrived through sync, so this
/// node is catching up and the next synced value is what would queue behind
/// the wait. Read off what the app was handed (`ProcessSyncedValue`), never off
/// a clock. Its bound: a node that sync keeps one block behind proposes the
/// heights it leads unpaced, one height in N at most. A rejoining validator
/// gains hundreds of blocks a second where it gained N, and at the tip the
/// chain holds its pace (`a_node_catching_up_proposes_without_the_wait`).
fn propose_delay(
    has_txs: bool,
    parent_synced: bool,
    since_last_block: Duration,
    timeout: Duration,
    interval: Duration,
) -> Duration {
    if has_txs || parent_synced {
        return Duration::ZERO;
    }
    let remaining = interval.saturating_sub(since_last_block);
    remaining.min(timeout / 2)
}

/// **Whether the block below `height` arrived through sync**, given the
/// highest height that did (`synced_up_to`, zero for none): what tells
/// `propose_delay` this node is catching up.
fn parent_arrived_by_sync(synced_up_to: u64, height: u64) -> bool {
    synced_up_to > 0 && synced_up_to + 1 >= height
}

/// Bound each streamed proposal part so a large block never violates the
/// app-channel's message-size assumptions: a part travels as JSON, where a
/// byte is up to four characters, so a full chunk is under 256 KiB on the
/// wire against the 4 MiB a gossip message may be, and a block at
/// `block::MAX_BLOCK_BYTES` is eight of them.
const PROPOSAL_CHUNK_BYTES: usize = 64 * 1024;

// ---------------------------------------------------------------------------
// ReceivedProposalPart — reassemble chunks by seq, verify the Fin hash
// ... within a buffer bounded on every axis a peer controls
// ---------------------------------------------------------------------------
//
// Every constant below bounds memory an UNTRUSTED peer can make this node
// hold. Before them, `assembling` was an unbounded map keyed on an
// attacker-chosen stream id and attacker-chosen chunk sequence, shrunk only
// by a transport `Fin` the attacker simply never sent: one Byzantine
// validator — inside the `f` budget, so within the model the rest of this
// file is written against — gossiping chunks under fresh stream ids drove
// every honest node out of memory. gossipsub dedups byte-identical messages
// only, so varying one byte per part defeats that layer entirely.
//
// The values are sized off what an HONEST proposer sends. A block is capped
// at `GET_VALUE_BATCH` transactions and `block::MAX_BLOCK_BYTES` bytes and
// chunked at `PROPOSAL_CHUNK_BYTES`, so a real proposal is at most eight
// chunks; a stream holds exactly that much, and the per-source ceiling is
// what bounds the process.

/// In-flight streams from any one peer. An honest peer streams one proposal
/// per (height, round) and its entry is removed by the transport `Fin`, so
/// the only honest way to hold several at once is a lost or reordered `Fin`
/// — one per round, cleared by the next commit. Set well above that: a peer
/// at its allowance is refused rather than evicted (`accept`), so a peer
/// whose slots wedge wedges only ITSELF, but there is no reason to make an
/// honest peer with a lossy link pay for a bound this cheap to widen.
pub const MAX_STREAMS_PER_PEER: usize = 8;

/// Chunks retained for one stream: what an honest `stream_value` emits for the
/// largest block a voter takes, `ceil(MAX_BLOCK_BYTES / PROPOSAL_CHUNK_BYTES)`,
/// eight. A stream past it cannot be a block any voter takes, so a bound set
/// apart from the block's is memory a source fills for nothing.
pub const MAX_CHUNKS_PER_STREAM: usize = crate::block::MAX_BLOCK_BYTES.div_ceil(PROPOSAL_CHUNK_BYTES);

/// The parts one stream folds in, each under a transport sequence number of
/// its own: its `Init`, `MAX_CHUNKS_PER_STREAM` chunks and its `Fin`.
pub const MAX_PARTS_PER_STREAM: usize = MAX_CHUNKS_PER_STREAM + 2;

/// **The most transport sequence numbers the assemblies hold**
/// (`PartStreams::sequences`, `edet_engine_stream_sequences`) among
/// `validators`: every other validator streaming `MAX_STREAMS_PER_PEER`
/// proposals at once, each of `MAX_PARTS_PER_STREAM` parts. `PartStreams::accept`
/// refuses a sequence past a stream's parts, so no source holds more.
pub fn honest_stream_sequences_bound(validators: usize) -> u64 {
    (validators.saturating_sub(1) * MAX_STREAMS_PER_PEER * MAX_PARTS_PER_STREAM) as u64
}

/// Bytes retained for one stream (`MAX_CHUNKS_PER_STREAM` full chunks, 512 KiB,
/// at least a block's bound) — checked independently of the chunk count,
/// because a peer is free to send chunks of any size it likes.
const MAX_STREAM_BYTES: usize = MAX_CHUNKS_PER_STREAM * PROPOSAL_CHUNK_BYTES;

const _: () = assert!(MAX_STREAM_BYTES >= crate::block::MAX_BLOCK_BYTES);

/// Bytes retained for one SOURCE, its streams and its held-back proposals
/// together: two proposals at the largest a block can be, the height being
/// decided and the next one streamed early.
///
/// **There is no ceiling shared across sources.** A shared ceiling is one a
/// single source fills: at a ceiling shared by every source and twice it
/// allowed to one peer, one validator streaming four unfinished proposals for
/// a height nobody commits refused every honest proposal on every node, and
/// the chain stopped with nothing to evict what stopped it. What bounds the
/// process is this times the sources `PartStreams` admits, which are the
/// validators and the peers the operator configured, never whoever signs a
/// gossip message.
const MAX_SOURCE_BYTES: usize = 2 * MAX_STREAM_BYTES;

/// Completed proposals one source may add to `pending` before a commit clears
/// it. An honest proposer streams one value per round it leads, and leads one
/// round in every `n`; a re-proposal of its valid value has the same id.
const MAX_PENDING_PER_SOURCE: usize = 4;

/// **Blocks' worth of bytes one source may have screened at one height**,
/// beside one more for every round this node has started there
/// (`PartStreams::screen_allowed`).
///
/// The completion cap above counts only what the screen PASSED, so a source
/// streaming complete blocks the screen refuses was refilled as each stream
/// closed, and each bought every honest node a block's worth of signature
/// checks: the transport's allowance in flight, not a count, bounded it. An
/// honest proposer offers a new value at most once a round it leads, and
/// re-streaming a value this node already holds is not screened again, so
/// two blocks and one a round is room it never fills.
const SCREENED_BLOCKS_PER_SOURCE: usize = 2;

/// **How long the vote keeper is waited for** when a re-proposal of a value this
/// node does not hold asks whether a polka stands behind it
/// (`polka_held`). The keeper answers from the consensus actor's mailbox in
/// milliseconds, but that actor can be waiting on this loop at the same moment
/// (it calls `StartedRound` and waits for the reply), and this loop would then
/// wait on it; the bound ends that wait with the status quo, the value judged
/// by its age, rather than a node that stops.
const POLKA_WAIT: Duration = Duration::from_millis(500);

/// **Readings of the vote keeper one source may buy at one height**, beside one
/// more for every round this node has started there
/// (`PartStreams::reproposal_closing`). Each is a clone of the consensus
/// actor's state asked for by a stream a few bytes long, and an honest
/// proposer re-proposes a value at most once a round it leads, which the round
/// term covers.
const POLKA_ASKS_PER_SOURCE: usize = 2;

/// Distinct refused strangers named in the log, after which they are counted.
/// A stranger is anyone who can sign a gossip message, which is anyone.
const STRANGERS_NAMED: usize = 64;

/// Proposals one peer may have held back at once (`PartStreams::defer`). An
/// honest proposer streams one per (height, round), and only the next height's
/// can arrive ahead of this node's commit, so two is room for a round change.
const MAX_DEFERRED_PER_PEER: usize = 2;

/// How far past the height this node is deciding a proposal may be held back.
/// The one an honest proposer sends early is the NEXT height's, streamed the
/// moment it committed the current one; a node further behind than that
/// catches up by value sync, which carries a certificate and needs no vote.
const MAX_DEFER_AHEAD: u64 = 2;
