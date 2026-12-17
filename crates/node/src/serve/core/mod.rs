//! The node core: a replica, a mempool, the client-facing caches (the replay
//! window, rate limiters, tx outcomes) and the address index, all behind one
//! mutex.
//! HTTP handlers, Tauri IPC commands and the Malachite engine's own handlers
//! all operate on it.
//!
//! It holds no consensus state of its own. Blocks are decided by the engine
//! (`engine_malachite`) and enter here through the one commit path,
//! `commit_decided`. There is no second, dev-only consensus
//! (rotating proposer, one vote round, ≥2/3 commit) that committed into this
//! same core; it is gone, along with the class of bug where a rule holds on
//! the consensus we develop against and not on the one we ship.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use edet_state::types::MemberId;

use crate::block::{Block, SignedTx};
use crate::mempool::Mempool;
use crate::replica::{Deadline, DryRun, Parent, Replica, ReplicaError, TxOutcome};

use super::pending::PendingPool;
use super::ratelimit::{RateLimiter, SourceLimiter};
use super::refusal::Refused;

mod gauges;
mod generation;
mod limits;
#[cfg(test)]
mod tests;

pub use gauges::{CorridorGauge, Gauges};
use generation::{engine_unlisted_peers, AddressIndex};
pub use generation::{Generation, ReadBase};
#[cfg(test)]
pub(crate) use limits::CLAIM_ALLOWANCE_CAPACITY;
use limits::{
    claim_limiter, gossip_limiter, read_limiter, tx_rate_key, PENDING_BUCKET_CAPACITY, PENDING_BUCKET_REFILL_PER_SEC,
    RATE_LIMIT_MAX_KEYS,
};
pub(crate) use limits::{
    source_key, Source, DRY_RUN_BUCKET_CAPACITY, DRY_RUN_REFILL_PER_SEC, GOSSIP_BUCKET_CAPACITY, GOSSIP_REFILL_PER_SEC,
    READ_BUCKET_CAPACITY, READ_BUCKET_REFILL_PER_SEC, TX_BUCKET_CAPACITY, TX_BUCKET_REFILL_PER_SEC,
};
pub use limits::{
    COARSE_SOURCE_FACTOR, DEFAULT_IPV6_SOURCE_PREFIX, MAX_IPV6_COARSE_FACTOR, MIN_IPV6_COARSE_FACTOR,
    MIN_IPV6_SOURCE_PREFIX,
};

/// Bound on remembered per-tx commit outcomes: a client can look up
/// whether its submission landed, rejected, or is still unknown, without
/// this growing forever.
/// Outcomes kept, in KEYS: each transaction is kept under two, so this is
/// a window of 4,096 transactions.
pub const OUTCOME_CAP: usize = 8192;

/// The most capacities one read may COMPUTE that are not already cached.
///
/// The cache makes a repeated read free; this bounds the first read after every
/// state-changing block, which is the one an attacker can force by trading.
/// A list view serves what it has and OMITS the rest — the client reads a
/// missing field as "not known yet" and holds, which is the same rule it
/// applies to every other absent risk input, and is the honest answer rather
/// than a stale or invented number.
///
/// **Eight because the bound that matters is TIME, not a count.** One capacity
/// query costs about 10 ms at 10,000 accounts, so this is ~80 ms of the
/// blocking thread per cold read at a size the design contemplates, under a
/// permit shared with the dry runs (`Node::heavy_permit`) — off the node lock,
/// on the generation's copy (`Generation::capacity`) —
/// against the seconds an unbounded pass takes. It is also the read's price in
/// budget tokens (`http::read_cost`), so a source can sustain a few of them a
/// second and no more.
pub(crate) const MAX_COLD_CAPACITY_PER_READ: usize = 8;

/// The covered credit each debtor carries that the seed still stands behind,
/// in minor units, as one pass over the book found it
/// (`edet_view::disclose::covered_carried`).
pub(crate) type Carried = Arc<BTreeMap<u64, u64>>;

/// **How many dry runs execute at once, and the most that ever did**: a probe's
/// gauge on the aggregate bound (`Node::heavy_permit`), counted where a dry
/// run copies the ledger and executes (`views::Checked::finish`). `dwell` holds
/// each run for that long, standing for a copy that takes a ledger's time where
/// a test ledger takes none. Test builds only; no consensus path reads it.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct DryRunGauge {
    running: std::sync::atomic::AtomicUsize,
    peak: std::sync::atomic::AtomicUsize,
    dwell_ms: std::sync::atomic::AtomicU64,
}

#[cfg(test)]
impl DryRunGauge {
    pub(crate) fn set_dwell(&self, ms: u64) {
        self.dwell_ms.store(ms, std::sync::atomic::Ordering::SeqCst);
    }

    /// The most dry runs seen executing together.
    pub(crate) fn peak(&self) -> usize {
        self.peak.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// One run begins; it ends when the guard drops.
    pub(crate) fn enter(self: &Arc<Self>) -> DryRunSlot {
        use std::sync::atomic::Ordering::SeqCst;
        let now = self.running.fetch_add(1, SeqCst) + 1;
        self.peak.fetch_max(now, SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(self.dwell_ms.load(SeqCst)));
        DryRunSlot(self.clone())
    }
}

#[cfg(test)]
pub(crate) struct DryRunSlot(Arc<DryRunGauge>);

#[cfg(test)]
impl Drop for DryRunSlot {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Whether a claim of a partner's key may be checked (`NodeCore::claim_gate`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClaimGate {
    /// The source has read tokens: the check is paid for out of the read.
    Open,
    /// The source has none, but checks left on its allowance.
    OnAllowance,
    /// Neither: the claim is not checked.
    Shut,
}

pub struct NodeCore {
    pub index: usize,
    pub replica: Replica,
    pub mempool: Mempool,
    /// Multi-party transactions collecting signatures (see pending.rs).
    pub pending: PendingPool,
    pub committed_count: u64,
    /// Per-signer token buckets guarding `/tx` and `/pending/sign`.
    tx_limiter: RateLimiter,
    pub pending_limiter: RateLimiter,
    /// Per-source token buckets guarding the read surface (see
    /// `READ_BUCKET_CAPACITY`'s doc comment), the source's own and its /48's
    /// (`source_key`, `with_ipv6_coarse_factor`), each a `RateLimiter` table.
    read_limiter: SourceLimiter,
    /// Per-member token buckets for the reads that carry a credential which
    /// verifies (`allow_member_read_cost`), sized as one source's read budget:
    /// a signed read is the member's, whichever address it comes from, and the
    /// source's bucket is spent by what nobody signed.
    member_limiter: RateLimiter,
    /// Per-key token buckets for the page reads of the partner validators a
    /// corridor records (`allow_partner_cost`), sized as one source's read
    /// budget: a partner's service reads as a validator of this ledger and
    /// spends its own bucket, not the address it shares with anybody.
    partner_limiter: RateLimiter,
    /// Per-source allowance of failed claims (a partner's key, a member's
    /// credential) past a spent read budget (`claim_gate`), at the read
    /// budget's two widths.
    claim_limiter: SourceLimiter,
    /// The probe's count of partner-key claims whose signature was checked.
    #[cfg(test)]
    pub(crate) claims_verified: u64,
    /// Per-viewer token bucket in front of the ledger copy a dry run takes
    /// (`DRY_RUN_BUCKET_CAPACITY`'s doc comment).
    dry_run_limiter: RateLimiter,
    /// The probe's gauge of dry runs executing together (`DryRunGauge`).
    #[cfg(test)]
    pub(crate) dry_run_gauge: Arc<DryRunGauge>,
    /// Per-source token buckets over the gossip surface
    /// (`GOSSIP_BUCKET_CAPACITY`'s doc comment), keyed as the read surface's:
    /// what a post nobody in the set signed spends.
    gossip_limiter: SourceLimiter,
    /// Per-key token buckets for the posts a validator of the set signed
    /// (`allow_validator_gossip_cost`), sized as one source's gossip budget.
    validator_gossip_limiter: RateLimiter,
    /// Commit-time outcome of every transaction this replica has applied
    /// (bounded, FIFO-evicted), so a client can learn a tx failed at commit
    /// even though ingress said "queued", with the keys that signed it: an
    /// outcome is read by them (`views::tx_outcome`). An envelope this node's
    /// proposer left out of a block answers `ET-ING-006` here
    /// (`settle_dry_run`), until a commit records it otherwise.
    outcomes: BTreeMap<[u8; 32], (TxOutcome, std::sync::Arc<[edet_state::types::Key]>)>,
    outcome_order: VecDeque<[u8; 32]>,
    /// **Every viewer signature this node has verified inside its window**, so
    /// each is admitted exactly once (`super::replay`). Behind the same mutex
    /// as the rest of this core, which the extractor already takes.
    pub(crate) seen: super::replay::SeenSignatures,
    /// **Every `/p2p/*` post this node has admitted inside its window**, by the
    /// validator's key and the nonce it signed, each validator in a share of
    /// its own (`super::p2p`, `replay::SeenNonces`).
    pub(crate) gossip_seen: super::replay::SeenNonces,
    /// See `AddressIndex`'s doc comment. `RefCell` because `views::whois`
    /// only holds a shared `&NodeCore` (it's a read, not a write) but still
    /// needs to populate/refresh this cache.
    address_index: RefCell<AddressIndex>,
    /// **The ledger's generation as this node's caches see it**, and what
    /// every cache of the ledger here is keyed on: it moves at every committed
    /// block that can have written what a read serves — one carrying a
    /// transaction, or one closing an epoch (decay, the sweep, the levy) — and
    /// at nothing else (`commit_decided`). An empty block inside an epoch moves
    /// the clock and nothing a cache holds, and on an idle chain that is one
    /// block a second.
    ///
    /// The one door is `commit_decided`, the only way a block enters this core
    /// (`engine_malachite`). A caller that writes `replica.state` some other
    /// way — a test fixture — is writing under every cache here and calls
    /// `moved` to say so.
    generation: u64,
    /// **The height of the last committed block that moved the generation**,
    /// and the head this core was opened at until one does: what `/network`
    /// serves as `moved_at`, so a wallet reads the views a block can have
    /// written only where it moved (`ui/wallet/src/lib/node.ts::pollActive`).
    /// Opened at the head, a restart reads as a move: nothing a wallet holds
    /// is matched against a process that did not serve it.
    moved_at: u64,
    /// The ledger every read and dry run at a generation shares
    /// (`generation_copy`). `RefCell` for the same reason `address_index` is
    /// one: an in-process read holds a shared `&NodeCore`.
    copy: RefCell<Option<Arc<Generation>>>,
    /// Envelopes this node's proposer left out of a block since the process
    /// started (`settle_dry_run`): `edet_proposer_exclusions_total`.
    exclusions: u64,
    /// The clock a proposer's dry run reads its budget on (`dry_run_copy`):
    /// `Instant::now`, and a clock a probe steps where it sets one.
    pub(crate) dry_run_clock: super::ratelimit::Clock,
}

impl NodeCore {
    pub fn new(index: usize, genesis: edet_state::State) -> NodeCore {
        NodeCore::from_replica(index, Replica::new(genesis))
    }

    /// Build a core whose replica is durable when `data_dir` is set:
    /// recovers from an existing snapshot + WAL if the directory holds one,
    /// otherwise starts fresh from `genesis` and begins persisting. `None`
    /// keeps the old in-memory behaviour.
    pub fn open(
        index: usize,
        genesis: edet_state::State,
        data_dir: Option<&str>,
        snapshot_interval: u64,
        prune_margin_blocks: u64,
    ) -> Result<NodeCore, ReplicaError> {
        let mut replica = match data_dir {
            Some(dir) => Replica::open(dir, genesis, snapshot_interval)?,
            None => Replica::new(genesis),
        };
        replica.prune_margin_blocks = prune_margin_blocks;
        Ok(NodeCore::from_replica(index, replica))
    }

    fn from_replica(index: usize, replica: Replica) -> NodeCore {
        NodeCore {
            index,
            moved_at: replica.height,
            replica,
            mempool: Mempool::default(),
            pending: PendingPool::default(),
            committed_count: 0,
            tx_limiter: RateLimiter::new(TX_BUCKET_CAPACITY, TX_BUCKET_REFILL_PER_SEC, RATE_LIMIT_MAX_KEYS),
            pending_limiter: RateLimiter::new(
                PENDING_BUCKET_CAPACITY,
                PENDING_BUCKET_REFILL_PER_SEC,
                RATE_LIMIT_MAX_KEYS,
            ),
            read_limiter: read_limiter(COARSE_SOURCE_FACTOR),
            member_limiter: RateLimiter::new(READ_BUCKET_CAPACITY, READ_BUCKET_REFILL_PER_SEC, RATE_LIMIT_MAX_KEYS),
            partner_limiter: RateLimiter::new(READ_BUCKET_CAPACITY, READ_BUCKET_REFILL_PER_SEC, RATE_LIMIT_MAX_KEYS),
            claim_limiter: claim_limiter(COARSE_SOURCE_FACTOR),
            #[cfg(test)]
            claims_verified: 0,
            dry_run_limiter: RateLimiter::new(DRY_RUN_BUCKET_CAPACITY, DRY_RUN_REFILL_PER_SEC, RATE_LIMIT_MAX_KEYS),
            #[cfg(test)]
            dry_run_gauge: Default::default(),
            gossip_limiter: gossip_limiter(COARSE_SOURCE_FACTOR),
            validator_gossip_limiter: RateLimiter::new(
                GOSSIP_BUCKET_CAPACITY,
                GOSSIP_REFILL_PER_SEC,
                RATE_LIMIT_MAX_KEYS,
            ),
            outcomes: BTreeMap::new(),
            outcome_order: VecDeque::new(),
            seen: Default::default(),
            gossip_seen: Default::default(),
            address_index: RefCell::new(AddressIndex::default()),
            generation: 0,
            copy: RefCell::new(None),
            exclusions: 0,
            dry_run_clock: std::time::Instant::now,
        }
    }

    /// **Key the read and gossip budgets' /48 buckets on the coarse factor the
    /// operator named** (`Config::ipv6_coarse_factor`), clamped into
    /// `MIN_IPV6_COARSE_FACTOR..=MAX_IPV6_COARSE_FACTOR`. Both budgets are
    /// built anew, so this belongs where the node is built (`Node::new`,
    /// `Node::open`), before its first request: a bucket already charged is
    /// forgotten.
    pub fn with_ipv6_coarse_factor(mut self, factor: u16) -> NodeCore {
        let factor = factor.clamp(MIN_IPV6_COARSE_FACTOR, MAX_IPV6_COARSE_FACTOR);
        self.read_limiter = read_limiter(factor);
        self.gossip_limiter = gossip_limiter(factor);
        self.claim_limiter = claim_limiter(factor);
        self
    }

    /// Mark the ledger written outside `commit_decided`: every cache keyed on
    /// the generation recomputes at its next read.
    #[cfg(test)]
    pub(crate) fn moved(&mut self) {
        self.generation += 1;
        self.moved_at = self.replica.height;
    }

    /// **The figures the metrics page serves** (`Gauges`), every one a count
    /// the core already keeps: the corridors' lines are the service's to add
    /// (`Node::gauges`).
    pub fn gauges(&self) -> Gauges {
        let [read, read_prefix] = self.read_limiter.tables();
        let [claim, claim_prefix] = self.claim_limiter.tables();
        let [gossip, gossip_prefix] = self.gossip_limiter.tables();
        let st = &self.replica.state;
        Gauges {
            height: self.replica.height,
            tip_secs: self.replica.last_time_secs,
            generation: self.generation,
            halted: self.replica.halted().is_some(),
            mempool: self.mempool.len(),
            pending: self.pending.held(),
            limiters: vec![
                ("tx", self.tx_limiter.table()),
                ("pending", self.pending_limiter.table()),
                ("read", read),
                ("read_prefix", read_prefix),
                ("member_read", self.member_limiter.table()),
                ("partner", self.partner_limiter.table()),
                ("claim", claim),
                ("claim_prefix", claim_prefix),
                ("dry_run", self.dry_run_limiter.table()),
                ("gossip", gossip),
                ("gossip_prefix", gossip_prefix),
                ("gossip_validator", self.validator_gossip_limiter.table()),
            ],
            outcomes: self.outcomes.len(),
            mempool_seen: self.mempool.seen_len(),
            exclusions: self.exclusions,
            viewer_seen: self.seen.len(),
            stream_sequences: 0,
            store: crate::store::written(),
            corridors: st
                .corridors
                .iter()
                .filter(|(_, c)| c.status == edet_state::types::CorridorStatus::Open)
                .map(|(partner, c)| CorridorGauge {
                    partner: partner.clone(),
                    sends_in_flight: c.in_flight.len(),
                    handled: c.next_mirror.saturating_add(edet_state::corridor::handled_ahead(c) as u64),
                    line: None,
                })
                .collect(),
            cover_present: st.cover.present(),
            cover: st.cover.counts(),
        }
    }

    /// **The ledger every read and dry run at this generation starts from**
    /// (`Generation`): the first one at a generation copies the ledger under
    /// the lock, and every later one shares that copy and works OFF the lock —
    /// a read builds its page on it, a dry run takes its own copy of it
    /// (`views::DryRun`) — so the lock pays for one whole-ledger copy per
    /// generation rather than one per request. Returned with the copy it
    /// replaced, which the caller drops after releasing the lock: freeing a
    /// whole ledger is a pass over it too.
    pub(crate) fn generation_copy(&self) -> (Arc<Generation>, Option<Arc<Generation>>) {
        let mut slot = self.copy.borrow_mut();
        if let Some(copy) = &*slot {
            if copy.number == self.generation {
                return (copy.clone(), None);
            }
        }
        #[cfg(test)]
        super::driver::lock_probe::copied();
        let copy = Arc::new(Generation::of(self.generation, self.replica.state.clone()));
        let retired = slot.replace(copy.clone());
        (copy, retired)
    }

    /// **What a read builds its answer from**, under a short lock: the
    /// generation's copy (`generation_copy`) and the figures that move with
    /// every block — the height, the commitment, the commit count, the
    /// mempool. Nothing here walks the ledger, except the one copy per
    /// generation.
    pub fn read_base(&self) -> ReadBase {
        let (copy, retired) = self.generation_copy();
        ReadBase {
            copy,
            _retired: retired,
            index: self.index,
            height: self.head(),
            moved_at: self.moved_at,
            committed: self.committed_count,
            app_hash: self.replica.app_hash(),
            mempool: self.mempool.len(),
            unlisted_peers: engine_unlisted_peers(),
        }
    }

    /// Resolve a raw 20-byte wallet address to a member id via the
    /// cached index (`views::whois`'s address path), rebuilding it first if
    /// the membership count has changed since the last lookup.
    pub fn resolve_address(&self, addr: &[u8; 20]) -> Option<u64> {
        self.address_index.borrow_mut().resolve(&self.replica.state, addr)
    }

    /// This member's raw cut as a read at the CURRENT generation computed it,
    /// and nothing else: `None` when no read has, or when the generation moved
    /// since the copy it was computed on.
    #[cfg(test)]
    pub(crate) fn capacity_cached_only(&self, id: u64) -> Option<f64> {
        let slot = self.copy.borrow();
        slot.as_ref()
            .filter(|copy| copy.number == self.generation)
            .and_then(|copy| copy.capacity_cached(id))
    }

    /// A transaction arrived (from a client or a peer). Queue it, and report
    /// whether it was NEWLY accepted — the caller (`serve::driver::submit`)
    /// gossips it onward exactly then, so a transaction already in this
    /// mempool never re-floods the network. Gated by a per-signer rate
    /// limit (the empty-signer/non-crank and signature checks already
    /// happened at the ingress, before this is ever called).
    ///
    /// **A refusal names the screen that refused** (`serve::refusal`): `/tx`
    /// hands the code to the member, who read every one of them as a bad
    /// signature while the answer was a bare `queued: false`.
    pub fn submit(&mut self, tx: SignedTx) -> Result<(), Refused> {
        use super::refusal::{
            ET_ING_DUPLICATE, ET_ING_EXCLUDED, ET_ING_FULL, ET_ING_RATE, ET_ING_SHARE, ET_ING_TOO_LARGE,
        };
        use edet_state::errors::{ET_CTR_BAD_AMOUNT, ET_MEM_NOT_SIGNER, ET_TX_UNDIGESTABLE, ET_TX_WINDOW_TOO_LONG};
        // A duplicate spends no token: the mempool already holds it, and a
        // token consumed before the dedup let anyone re-post a member's own
        // envelope to drain that member's bucket. The same signatures in
        // another order are the same envelope (`Mempool::holds`).
        if self.mempool.holds(&tx) {
            return Err(ET_ING_DUPLICATE);
        }
        // **A corridor crank the queue already holds, under another nonce,
        // spends no token**: nobody signs a crank, so its envelope hash is
        // anyone's to vary, and the copies each pass the screen below until the
        // first commits. One entry per piece of evidence (`mempool::crank_key`).
        if self.mempool.holds_crank_of(&tx.tx) {
            return Err(ET_ING_DUPLICATE);
        }
        // **An envelope this node's proposer left out is refused for its
        // window, before the token** (`Mempool::exclude`): applied, it would
        // have left the ledger in a state the audit refuses, so queued again
        // it is a dry run every height of its window at no price.
        if self.mempool.excluded_len() > 0
            && tx
                .id(&self.replica.state.chain_id)
                .is_ok_and(|id| self.mempool.was_excluded(&id))
        {
            return Err(ET_ING_EXCLUDED);
        }
        // **What a block may never carry never enters a mempool**, refused
        // before the token, the first write: an envelope above the signers or
        // the bytes one may hold (`block::envelope_bytes`, the rule every block
        // is held to), or one whose window reaches past the longest `apply`
        // admits. The second is refused at commit too, but only at commit:
        // evicted only once its window CLOSES, a window of `u64::MAX` never
        // does, and the proposer offered it at every turn for ever.
        const _: () = assert!(super::http::MAX_SIGNERS == crate::block::MAX_SIGNERS_PER_TX);
        match crate::block::envelope_bytes(&tx) {
            Ok(_) => {}
            // JSON carries no such number in; an embedder submitting in
            // process can, and the ledger's word for it is an invalid amount.
            Err(crate::block::EnvelopeRefusal::NotFinite) => return Err(ET_CTR_BAD_AMOUNT),
            Err(_) => return Err(ET_ING_TOO_LARGE),
        }
        if tx.not_after_epoch
            > self
                .replica
                .state
                .epoch
                .saturating_add(edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS)
        {
            return Err(ET_TX_WINDOW_TOO_LONG);
        }
        // **A corridor crank that is stale or cannot verify spends no token**,
        // refused before the bucket it would charge: a refusal, a settlement
        // and a set update are unsigned, so what stands between junk and the
        // bucket the node's own envelopes draw on is this screen. The cheap half
        // of the evidence check (`corridor::screen_crank`: the corridor, the
        // number, the height, the path, the keys and their power); the
        // signatures were verified off this lock (`driver::submit`).
        edet_state::corridor::screen_crank(&self.replica.state, &tx.tx).map_err(|e| e.0)?;
        // **A key a rotation retired signs nothing**, so an envelope carrying a
        // signature by one is refused before the bucket: the thief who still
        // holds it spends none of the account's tokens, and the account it
        // names is billed nothing at commit either (`State::member_signing`).
        if tx.signers.iter().any(|k| self.replica.state.is_retired_key(k)) {
            return Err(edet_state::errors::ET_ADM_RETIRED_KEY);
        }
        let signer = tx_rate_key(&self.replica.state, &tx);
        if !self.tx_limiter.allow(&signer) {
            return Err(ET_ING_RATE);
        }
        // An id the ledger has not issued names nothing: `apply` refuses such
        // an envelope before it records anything, and this keeps it out of the
        // mempool for the same reason the authorisation screen below does.
        edet_state::apply::names_issued_ids(&self.replica.state, &tx.tx).map_err(|e| e.0)?;
        // The operation-bond screen. Without it the bond would be enforced
        // only at `apply` — that is, AFTER the transaction had already been
        // gossiped, proposed, ordered and committed — so an exhausted member
        // would still consume the full consensus round the bond exists to
        // protect. Dropping here, before the mempool and before the gossip
        // hop, is what makes the traffic bound a bound on consensus work
        // rather than merely on state growth.
        //
        // Advisory, never authoritative: this node screens against the state
        // IT holds, and two honest nodes at different heights can disagree at
        // the margin. So a screened-out transaction is dropped from this
        // node's mempool and not relayed; it is NOT voted down, and no block
        // is judged by it (`engine_malachite::screen` deliberately does not
        // consult this — making a headroom reading a validity rule would fork
        // the network on a disagreement that is not a fault). `apply` remains
        // the only authority, and it re-checks.
        // Over the SAME memo the commit path uses. A screen is advisory and a
        // node at another height may legitimately disagree at the margin; what
        // it may not do is cost a full cut per signer on every submission,
        // which is the read an unauthenticated flood would otherwise buy. Its
        // refusal is the gate's own code on this state (`screen_with_cache`).
        //
        // **Against the ledger, never net of what the mempool holds.** A queue
        // is not a block: an entry is charged only if a block carries it, a
        // bond comes back on schedule and the allowance each epoch, so a
        // payer's queue may hold more than one block's worth of its budget,
        // and a screen net of the queue would refuse what a later block
        // carries — a member's fresh envelope held behind stale entries of its
        // own that never commit. What one signer queues is bounded by its
        // bucket and its share (`mempool::MAX_PER_SIGNER`); what one block
        // takes of a payer's budget is the proposer's tally
        // (`proposable_batch`, `bond::Batch`).
        edet_state::bond::screen_with_cache(&self.replica.state, &tx.tx, &tx.signers, &mut self.replica.gate_cache)
            .map_err(|e| e.0)?;
        // **An envelope that authorises nothing never enters a mempool**, and
        // this is where that has to happen rather than only at the block rule
        // Such an envelope is refused at dispatch
        // with `ET-MEM-NOT_SIGNER`, refunded and its id forgotten — so it costs
        // its sender nothing, can be replayed without limit, and still costs
        // every node that applies it a `seed_reach` max-flow per signer.
        //
        // The block rule refuses a block carrying one. Which is exactly why
        // this screen is not optional: without it an HONEST proposer would
        // batch these out of its own mempool and build a block every other
        // validator then had to vote down — closing a DoS by opening a
        // liveness fault. Unlike the bond screen above, this one is not
        // advisory-only in character: it is the same deterministic function
        // the block rule applies, so this node and the block rule can only
        // disagree by being at different heights, which resolves the way every
        // other such disagreement does. Named as `apply` names it.
        if !edet_state::authorises(&self.replica.state, &tx.tx, &tx.signers) {
            return Err(ET_MEM_NOT_SIGNER);
        }
        // Counted in the canonical signer's share, the same identity the
        // bucket above keys on (`mempool::MAX_PER_SIGNER_WHEN_FULL`).
        self.mempool.admit(tx, signer).map_err(|r| match r {
            crate::mempool::Refusal::Unhashable => ET_TX_UNDIGESTABLE,
            crate::mempool::Refusal::Duplicate => ET_ING_DUPLICATE,
            crate::mempool::Refusal::Share => ET_ING_SHARE,
            crate::mempool::Refusal::Full => ET_ING_FULL,
        })
    }

    /// A block batch with the transactions this node believes the bond gate
    /// would now refuse left behind.
    ///
    /// A second look rather than a redundant one: `submit` screened these on
    /// the way in, but a payer's headroom moves as blocks commit, so a
    /// transaction admitted to the mempool at height N can be unaffordable by
    /// the time this node proposes at N+k. Filtering here keeps block space
    /// for transactions that can actually execute.
    ///
    /// **Each envelope is screened on what the batch's earlier picks leave
    /// its payers** (`bond::admit_to_batch`, `bond::Batch`): the allowance
    /// slots, seat slots, bonds and seats the gate will charge for them, and
    /// what their purchases book on their buyers. Screened alone against the
    /// ledger, every envelope a payer queues passes on a budget that covers
    /// one of them: a block's worth of them fills the batch, and the block
    /// refuses all but the first while the envelopes behind them wait
    /// (`a_payers_budget_carries_its_envelopes_into_a_batch_once`).
    ///
    /// Still this node's private view, so proposers may legitimately differ,
    /// and what the tally does not follow of what dispatch writes may still
    /// put an envelope in a block that refuses it. Both resolve the same way —
    /// `apply` re-checks and refuses — which is exactly why no validity rule
    /// may be built on this.
    ///
    /// **The whole queue is read, not its head.** Only a commit removes what a
    /// block carried, so an entry this filter leaves behind stays where it
    /// is — and a batch taken as the first `max` entries and THEN filtered
    /// would let `max` entries that can never pass hold the front for ever,
    /// with the node proposing empty blocks over a mempool of good ones.
    /// So the scan runs past what it leaves behind until the batch is full,
    /// and drops outright what can never pass on any later state:
    ///
    ///   - a window that has closed (`not_after_epoch` below the committed
    ///     epoch, which only rises);
    ///   - an id the ledger has already recorded, which it refuses as a
    ///     replay for as long as the window lasts;
    ///   - an envelope that authorises nothing, which a block may not carry
    ///     (`block::deterministic_validity`) — a signature can be rotated
    ///     away between admission and proposal, and the wallet re-collects
    ///     one rather than waiting for a key to come back;
    ///   - an envelope a block may never carry whatever the state
    ///     (`block::envelope_bytes`), which the ingress refuses too.
    ///
    /// What the bond screen leaves behind stays queued: a payer's headroom
    /// comes back as reservations release, so that entry may recover. So
    /// does a window reaching past the longest `apply` admits, which the
    /// epoch brings within reach.
    ///
    /// **The batch is bounded in bytes and in signatures as every voter
    /// bounds it** (`block::MAX_BLOCK_BYTES`, summed over the envelopes'
    /// canonical lengths, and `block::MAX_SIGNATURES_PER_BLOCK`), or one
    /// member's large envelopes build a block no voter takes and the proposer
    /// offers it again at every turn. An envelope that does not fit what is
    /// left is passed over and stays at the front for the next block, which it
    /// always fits (`block::MAX_TX_BYTES`, `block::MAX_SIGNERS_PER_TX`), and
    /// the scan goes on for smaller ones.
    ///
    /// The one caller is the engine's `GetValue` handler, so a `serve`-only
    /// build (no `malachite`) has nothing but this module's own tests using
    /// it — that combination is still built and linted, hence the allow.
    #[cfg_attr(not(feature = "malachite"), allow(dead_code))]
    pub(crate) fn proposable_batch(&mut self, max: usize) -> Vec<SignedTx> {
        let state = &self.replica.state;
        let gate = &mut self.replica.gate_cache;
        let longest = state.epoch.saturating_add(edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS);
        let mut taken = edet_state::bond::Batch::default();
        let mut batch = Vec::new();
        let mut bytes = crate::block::BLOCK_HEADER_BYTES;
        let mut signatures = 0;
        let mut dead = Vec::new();
        for (tx, hash) in self.mempool.iter() {
            if batch.len() >= max {
                break;
            }
            let replayed = tx
                .id(&state.chain_id)
                .map_or(true, |id| state.is_applied(&id, tx.not_after_epoch));
            let Ok(size) = crate::block::envelope_bytes(tx) else {
                dead.push(*hash);
                continue;
            };
            if tx.not_after_epoch < state.epoch || replayed || !edet_state::authorises(state, &tx.tx, &tx.signers) {
                dead.push(*hash);
                continue;
            }
            if tx.not_after_epoch > longest
                || bytes.saturating_add(size) > crate::block::MAX_BLOCK_BYTES
                || signatures + crate::block::signature_work(tx) > crate::block::MAX_SIGNATURES_PER_BLOCK
            {
                continue;
            }
            if edet_state::bond::admit_to_batch(state, &tx.tx, &tx.signers, gate, &mut taken) {
                bytes += size;
                signatures += crate::block::signature_work(tx);
                batch.push(tx.clone());
            }
        }
        self.mempool.evict(&dead);
        batch
    }

    /// **The start of a proposer's dry run, under the lock that chose its
    /// batch**: the deadline (`replica::DRY_RUN_BUDGET`, read on
    /// `dry_run_clock`) and the exact copy of the ledger the block applies to
    /// (`Replica::parent`). Taken where the batch is, so both are of one
    /// parent; the run itself goes on off the lock (`replica::dry_run`).
    #[cfg_attr(not(feature = "malachite"), allow(dead_code))]
    pub(crate) fn dry_run_copy(&self) -> (Parent, Deadline) {
        let deadline = Deadline::after(crate::replica::DRY_RUN_BUDGET, self.dry_run_clock);
        (self.replica.parent(), deadline)
    }

    /// **What a proposer's dry run found, done, under the lock again**: each
    /// envelope it left out is taken out of the mempool and remembered there
    /// until its window ends (`Mempool::exclude`), its outcome answers
    /// `ET-ING-006` (`views::tx_outcome`), the gauge counts it, and the log says
    /// which and why, the audit's clause there and nowhere else. A boundary
    /// that leaves a refused state and a batch the budget cut are said too.
    /// Returns the envelopes to propose, in their order.
    #[cfg_attr(not(feature = "malachite"), allow(dead_code))]
    pub(crate) fn settle_dry_run(&mut self, height: u64, txs: Vec<SignedTx>, run: &DryRun) -> Vec<SignedTx> {
        let chain_id = self.replica.state.chain_id.clone();
        for (i, why) in &run.excluded {
            let Some(stx) = txs.get(*i) else { continue };
            let hash = stx.hash().ok();
            let shown = hash.map_or_else(|| "with no hash".to_string(), |h| crate::block::hex32(&h));
            say!(
                "proposer: height {height}: envelope {shown} left out of the block: applied, it leaves a state the \
                 audit refuses ({why}). It is out of the mempool and refused for its window as ET-ING-006; the \
                 rest of the batch goes on"
            );
            let owner = limits::tx_rate_key(&self.replica.state, stx);
            if let (Some(h), Ok(id)) = (hash, stx.id(&chain_id)) {
                self.mempool.exclude(&h, id, stx.not_after_epoch, owner);
            }
            self.record_outcome(stx, Err(edet_state::errors::Error(super::refusal::ET_ING_EXCLUDED)), &chain_id);
            self.exclusions += 1;
        }
        if let Some(why) = &run.boundary {
            // Nothing can be left out of a boundary: every block runs the same
            // sweep. The batch goes as it was, and the commit halts the set.
            say!(
                "proposer: height {height}: begin_block alone leaves a state the audit refuses ({why}); no envelope \
                 can be left out of that, so the batch of {} is proposed as it was, and the commit halts the set",
                txs.len()
            );
        }
        if let Some(at) = run.cut {
            say!(
                "proposer: height {height}: the dry run's budget ran out after {at} of {} envelope(s); the rest wait \
                 in the mempool for the next block",
                txs.len()
            );
        }
        let mut kept: Vec<Option<SignedTx>> = txs.into_iter().map(Some).collect();
        run.kept
            .iter()
            .filter_map(|&i| kept.get_mut(i).and_then(Option::take))
            .collect()
    }

    /// **The batch a proposer offers at the next height, at `time_secs`**:
    /// `proposable_batch`, its dry run and what that found, the three steps the
    /// engine's `GetValue` takes with the lock released for the run.
    #[cfg(test)]
    pub(crate) fn proposal(&mut self, max: usize, time_secs: u64) -> Vec<SignedTx> {
        let txs = self.proposable_batch(max);
        if txs.is_empty() {
            return txs;
        }
        let (parent, deadline) = self.dry_run_copy();
        let (run, _copy) = crate::replica::dry_run(parent, || self.replica.parent(), time_secs, &txs, deadline);
        self.settle_dry_run(self.replica.height + 1, txs, &run)
    }

    /// Is this source still under its read-rate budget, and its /48 under its
    /// own? Takes `cost` tokens from both when they are: what the read may
    /// COST rather than the fact of it (`RateLimiter::allow_cost`,
    /// `http::read_cost`), and nothing from either when one refuses
    /// (`SourceLimiter::allow_cost`). `source` is what `source_key` made of the
    /// request's address. Called from the `read_rate_limit` middleware layer
    /// (`http.rs`), never from a handler directly — the perimeter check belongs
    /// at the layer, not scattered across individual views.
    pub(crate) fn allow_read_cost(&mut self, source: &Source, cost: f64) -> bool {
        self.read_limiter.allow_cost(&source.fine, source.coarse.as_deref(), cost)
    }

    /// **May a read that names a recorded partner key, or carries a viewer
    /// credential, have its signature checked?** The check is a curve
    /// operation and naming a key or a member is free (`auth::corridor_partner`,
    /// `auth::bill_signed_read`), so it is paid for before it is made. A source
    /// with read tokens pays out of them: a claim that fails is charged to it
    /// like any read. A source with none is let check a few claims
    /// (`CLAIM_ALLOWANCE_CAPACITY`) that failed, and then none: the claim is
    /// charged to its source unchecked, which refuses it.
    pub(crate) fn claim_gate(&mut self, source: &Source) -> ClaimGate {
        if self.read_limiter.has_token(&source.fine, source.coarse.as_deref()) {
            ClaimGate::Open
        } else if self.claim_limiter.has_token(&source.fine, source.coarse.as_deref()) {
            ClaimGate::OnAllowance
        } else {
            ClaimGate::Shut
        }
    }

    /// A claim checked on the allowance (`ClaimGate::OnAllowance`) failed: it
    /// takes one of the source's checks.
    pub(crate) fn spend_claim_allowance(&mut self, source: &Source) {
        self.claim_limiter.allow_cost(&source.fine, source.coarse.as_deref(), 1.0);
    }

    /// **Is this recorded partner validator under its own read budget?** Takes
    /// `cost` tokens from the bucket of its consensus key
    /// (`partner_limiter`), never from the source's: the key is one a
    /// credential verified, and a corridor records at most
    /// `corridor::MAX_PARTNER_SET` of them, so the buckets are bounded by the
    /// ledger and nobody can fill one by sending bytes.
    pub(crate) fn allow_partner_cost(&mut self, key: &[u8; 32], cost: f64) -> bool {
        self.partner_limiter.allow_cost(key, cost)
    }

    /// **Is this member under its own read budget?** Takes `cost` tokens from
    /// the bucket of the member a verified credential admits
    /// (`auth::bill_signed_read`), never from the source's: the id is one a
    /// signature verified, and a member is a seated row, a stock priced in the
    /// cut, so the buckets are bounded by the ledger and nobody can fill one
    /// by sending bytes. Its table is bounded and swept as every limiter's is
    /// (`RateLimiter`), and served as `edet_limiter_buckets{table="member_read"}`.
    pub(crate) fn allow_member_read_cost(&mut self, member: MemberId, cost: f64) -> bool {
        self.member_limiter.allow_cost(&member.to_le_bytes(), cost)
    }

    /// Hand back what `allow_member_read_cost` charged for a credential that
    /// then failed to be spent (`auth::bill_signed_read`): it is charged to the
    /// source instead.
    pub(crate) fn refund_member_read(&mut self, member: MemberId, cost: f64) {
        self.member_limiter.refund(&member.to_le_bytes(), cost);
    }

    /// The tokens `member`'s read bucket holds as the last charge left them,
    /// or `None` for a member that has never been charged: a probe of whose
    /// budget a read spent.
    #[cfg(test)]
    pub(crate) fn member_read_tokens(&self, member: MemberId) -> Option<f64> {
        self.member_limiter.tokens(&member.to_le_bytes())
    }

    /// The gossip surface's per-source gate, charged like `allow_read_cost`
    /// from its own buckets (`GOSSIP_BUCKET_CAPACITY`): what a post nobody in
    /// the set signed spends.
    pub(crate) fn allow_gossip_cost(&mut self, source: &Source, cost: f64) -> bool {
        self.gossip_limiter.allow_cost(&source.fine, source.coarse.as_deref(), cost)
    }

    /// **May a post that names a validator's key have its signature checked?**
    /// `claim_gate` on the gossip surface (`p2p::admit`): out of the source's
    /// gossip tokens where it has them, else out of its allowance of failed
    /// claims (`CLAIM_ALLOWANCE_CAPACITY`, the one a failed read claim takes
    /// from), else not at all.
    pub(crate) fn gossip_claim_gate(&mut self, source: &Source) -> ClaimGate {
        if self.gossip_limiter.has_token(&source.fine, source.coarse.as_deref()) {
            ClaimGate::Open
        } else if self.claim_limiter.has_token(&source.fine, source.coarse.as_deref()) {
            ClaimGate::OnAllowance
        } else {
            ClaimGate::Shut
        }
    }

    /// **Is this validator under its own gossip budget?** Takes `cost` tokens
    /// from the bucket of the consensus key a post's signature verified under
    /// (`p2p::admit`), never from the source's: the key is one of the set the
    /// ledger names, so the buckets are bounded by the ledger and nobody can
    /// fill one by sending bytes.
    pub(crate) fn allow_validator_gossip_cost(&mut self, key: &[u8; 32], cost: f64) -> bool {
        self.validator_gossip_limiter.allow_cost(key, cost)
    }

    /// Hand back what `allow_validator_gossip_cost` charged for a post that
    /// was then refused as spent or saturated.
    pub(crate) fn refund_validator_gossip(&mut self, key: &[u8; 32], cost: f64) {
        self.validator_gossip_limiter.refund(key, cost);
    }

    /// Empty `viewer`'s dry-run bucket for a good while: a probe of what a
    /// throttled party costs.
    #[cfg(test)]
    pub(crate) fn exhaust_dry_runs(&mut self, viewer: u64) {
        self.dry_run_limiter.allow_cost(&viewer.to_le_bytes(), 1.0e6);
    }

    /// Spend `tokens` of `viewer`'s dry-run bucket.
    #[cfg(test)]
    pub(crate) fn spend_dry_runs(&mut self, viewer: u64, tokens: f64) {
        self.dry_run_limiter.allow_cost(&viewer.to_le_bytes(), tokens);
    }

    /// Stop every limiter's clock (`ratelimit::frozen`), so a probe of what a
    /// bucket admits reads the bucket and not how fast the box ran the burst.
    #[cfg(test)]
    pub(crate) fn freeze_limiters(&mut self) {
        let frozen = super::ratelimit::frozen;
        self.tx_limiter.set_clock(frozen);
        self.pending_limiter.set_clock(frozen);
        self.read_limiter.set_clock(frozen);
        self.member_limiter.set_clock(frozen);
        self.partner_limiter.set_clock(frozen);
        self.claim_limiter.set_clock(frozen);
        self.dry_run_limiter.set_clock(frozen);
        self.gossip_limiter.set_clock(frozen);
        self.validator_gossip_limiter.set_clock(frozen);
    }

    /// Move every read-side limiter's clock an hour past the frozen one
    /// (`ratelimit::an_hour_later`), so a probe of what a refill hands back
    /// reads the bucket and not how long the box took.
    #[cfg(test)]
    pub(crate) fn limiters_an_hour_on(&mut self) {
        let later = super::ratelimit::an_hour_later;
        self.read_limiter.set_clock(later);
        self.member_limiter.set_clock(later);
        self.partner_limiter.set_clock(later);
        self.claim_limiter.set_clock(later);
    }

    /// Whether `viewer` may take one more ledger copy for a dry run now: one
    /// token for the copy and for the signatures verified before it.
    pub fn allow_dry_run(&mut self, viewer: u64) -> bool {
        self.dry_run_limiter.allow(&viewer.to_le_bytes())
    }

    /// **A dry run the node had no permit for gives its token back**
    /// (`http::check_tx`): it copied no ledger. The signatures it verified
    /// first are paid by the request's read token (`http::meter`), so a
    /// party retrying a busy node spends its read budget, never its dry runs.
    pub fn refund_dry_run(&mut self, viewer: u64) {
        self.dry_run_limiter.refund(&viewer.to_le_bytes(), 1.0);
    }

    /// The recorded commit-time outcome of a transaction this replica has
    /// applied, if it is still within the bounded window.
    pub fn tx_outcome(&self, h: &[u8; 32]) -> Option<TxOutcome> {
        self.outcomes.get(h).map(|(outcome, _)| *outcome)
    }

    /// The same, with the keys that signed the transaction: who may be told
    /// of it (`views::tx_outcome`).
    pub fn tx_outcome_and_signers(&self, h: &[u8; 32]) -> Option<(TxOutcome, &[edet_state::types::Key])> {
        self.outcomes.get(h).map(|(outcome, signers)| (*outcome, &signers[..]))
    }

    /// Is this hash currently queued, uncommitted? (distinguishes
    /// "pending" from "unknown" at `/tx/outcome`.)
    pub fn tx_pending(&self, h: &[u8; 32]) -> bool {
        self.mempool.contains(h)
    }

    /// Remember each transaction's commit outcome, bounded FIFO. **Keyed
    /// twice**: by the envelope hash, which only the submitter holds ahead of
    /// the commit (`/tx` hands it back), and by the envelope id — the digest
    /// every signer signed (`SignedTx::id`) — so a co-signer who did not
    /// submit can ask what became of it: the buyer whose code a seller
    /// completed holds no hash, since the hash covers the seller's signature,
    /// but computed the digest when it signed. Neither key names a party or
    /// an amount, so the second discloses what the first did.
    pub(crate) fn record_outcomes(&mut self, block: &Block, outcomes: Vec<TxOutcome>) {
        let chain_id = self.replica.state.chain_id.clone();
        for (stx, outcome) in block.txs.iter().zip(outcomes) {
            self.record_outcome(stx, outcome, &chain_id);
        }
    }

    /// One envelope's outcome, under both its keys (`record_outcomes`).
    fn record_outcome(&mut self, stx: &SignedTx, outcome: TxOutcome, chain_id: &str) {
        let signers: std::sync::Arc<[edet_state::types::Key]> = stx.signers.clone().into();
        for h in [stx.hash().ok(), stx.id(chain_id).ok()].into_iter().flatten() {
            if self.outcomes.insert(h, (outcome, signers.clone())).is_none() {
                self.outcome_order.push_back(h);
                if self.outcome_order.len() > OUTCOME_CAP {
                    if let Some(old) = self.outcome_order.pop_front() {
                        self.outcomes.remove(&old);
                    }
                }
            }
        }
    }

    /// Commit a block the consensus engine has DECIDED, together with the
    /// commit certificate that decided it, and run every post-commit duty
    /// that goes with it.
    ///
    /// This is the only way a block enters this core, and that is the point.
    /// The duties below belong to the one commit path: a driver that commits
    /// through `replica.commit_block*` and runs its own list of them leaves
    /// `/head`'s `committed` counter still and the mempool full of what is
    /// already on the ledger. Keeping the duties attached to the commit means a
    /// new driver inherits them by calling this instead of having to remember
    /// a list; `replica.commit_block*` remains reachable, but reaching for it
    /// is visibly a decision to skip them.
    ///
    /// Verification lives in `commit_block_with_certificate` (transaction
    /// signatures, timestamp monotonicity, app-hash agreement) and, before
    /// that, in `engine_malachite::verify_decided`; nothing here re-decides
    /// anything. An `Err` means nothing was applied, so no duty runs either.
    pub fn commit_decided(&mut self, block: &Block, certificate_bytes: &[u8]) -> Result<(), ReplicaError> {
        let epoch = self.replica.state.epoch;
        let height = self.replica.height;
        let committed = self.replica.commit_block_with_certificate(block, certificate_bytes);
        // What a cache of the ledger is keyed on (`generation`): a block that
        // carried a transition or closed an epoch may have written anything a
        // read serves; an empty one inside the epoch moved the clock. Moved
        // only for a block that took its height: a refusal before the apply
        // wrote nothing, and one after it (the audit's, the block log's) has
        // halted the replica, whose every read answers 503 and so serves no
        // cache of a ledger that was not committed.
        if self.replica.height > height && (!block.txs.is_empty() || self.replica.state.epoch != epoch) {
            self.generation += 1;
            self.moved_at = self.replica.height;
        }
        let outcomes = committed?;
        // The cranks the block refused are turned away for a while
        // (`Mempool::remember_refused`): nobody signs one, and freed at its
        // commit the same body was admitted again at every block.
        let refused: Vec<[u8; 32]> = block
            .txs
            .iter()
            .zip(&outcomes)
            .filter(|(_, outcome)| outcome.is_err())
            .filter_map(|(stx, _)| crate::mempool::crank_key(&stx.tx))
            .collect();
        self.record_outcomes(block, outcomes);
        self.mempool.remove_committed(block);
        self.mempool.remember_refused(block.height, refused);
        self.mempool.forget_excluded_before(self.replica.state.epoch);
        self.committed_count += 1;
        // A store that only ever grew would hold every credential a node was
        // ever shown, and a node nobody reads would never prune it. Past its
        // window a signature is refused by the skew check anyway, so
        // remembering it buys nothing.
        let now = super::auth::now_unix_secs();
        self.seen.prune(now);
        self.gossip_seen.prune(now);
        Ok(())
    }

    pub fn head(&self) -> u64 {
        self.replica.height
    }
}
