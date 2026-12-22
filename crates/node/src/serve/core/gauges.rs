//! The gauges the metrics page reads from the node core.

use crate::serve::ratelimit::Table;

/// **What the metrics page says of this node** (`engine_node`'s collector),
/// read under one short lock (`NodeCore::gauges`, `Node::gauges`) at a scrape
/// and formatted off it: nothing on the commit path keeps a gauge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gauges {
    /// The height of the last block the ledger committed.
    pub height: u64,
    /// The committed tip's time, unix seconds (`Replica::last_time_secs`).
    pub tip_secs: u64,
    /// The lowest height this node's store still holds
    /// (`Replica::history_min_height`): what it serves a syncing peer from.
    pub history_floor: u64,
    /// The ledger's generation as this node's caches see it (`NodeCore`'s
    /// `generation`): blocks that wrote what a read serves since the process
    /// started.
    pub generation: u64,
    pub halted: bool,
    /// Signed transactions waiting for a block.
    pub mempool: usize,
    /// Entries of the pending pool, whatever their window
    /// (`PendingPool::held`).
    pub pending: usize,
    /// Each rate limiter's table, by the surface it guards.
    pub limiters: Vec<(&'static str, Table)>,
    /// Keys of the commit-outcome table (`OUTCOME_CAP` at the most; two a
    /// transaction).
    pub outcomes: usize,
    /// Envelopes the mempool remembers to turn a re-gossip away
    /// (`mempool::SEEN_CAP` at the most).
    pub mempool_seen: usize,
    /// Envelopes this node's proposer left out of a block since the process
    /// started: each, applied, would have left a state the audit refuses
    /// (`replica::dry_run`).
    pub exclusions: u64,
    /// Verified viewer signatures held inside their windows.
    pub viewer_seen: usize,
    /// Transport sequence numbers the engine's proposal assemblies hold
    /// (`Node::publish_stream_sequences`): zero on a node with no engine.
    pub stream_sequences: u64,
    /// What this process has written to its store's files
    /// (`store::written`).
    pub store: crate::store::Written,
    /// Every open corridor, by partner.
    pub corridors: Vec<CorridorGauge>,
    /// Whether the committed ledger keeps its cover index (`state::cover`):
    /// absent, every cover search is today's whole search where no ball holds
    /// it.
    pub cover_present: bool,
    /// What the cover index's keeper has done since the process started: built,
    /// dropped (for a write it did not hear, for a relabel past its budget),
    /// searches answered and declined (`state::CoverCounts`).
    pub cover: edet_state::state::CoverCounts,
}

/// One open corridor on the metrics page (`Gauges`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CorridorGauge {
    pub partner: String,
    /// Our sends neither settled nor lost (`Corridor.in_flight`).
    pub sends_in_flight: usize,
    /// How many of the partner's numbers this ledger has handled: the
    /// watermark, and those handled ahead of it (`corridor::handled_ahead`).
    pub handled: u64,
    /// The partner's line as this node's corridor service last read it
    /// (`corridor::LineRead`); none where it has not, or runs no service.
    pub line: Option<crate::corridor::LineRead>,
}
