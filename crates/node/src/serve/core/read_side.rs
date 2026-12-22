//! **What a read is answered from without the node lock** (`ReadSide`).
//!
//! The node lock is held for every commit, and a commit holds it for as long as
//! the block takes: an ordinary one for milliseconds, a day's boundary or a
//! block of trades past capacity for a second or more at a million accounts,
//! and the copy of the ledger the commit publishes for as long as a copy takes.
//! A read that took that lock waited behind all of it. So what a read needs is
//! kept here instead: the ledger as the last commit left it (`Published`), and
//! the node-local tables a read writes or reads — its budgets, the signatures
//! it admitted, the outcomes and the queue it is told of, the address index and
//! the pending pool — each behind a lock of its own, held for a lookup and
//! never across a pass over the ledger.
//!
//! **The order of the locks**: the node lock may be held while one of these is
//! taken, never the other way round, and no two of these are held at once. A
//! write that goes through the node lock (a commit, a submission, a co-sign)
//! updates what it moved here; a read takes none but these.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use edet_state::types::{Key, MemberId};
use edet_view::pending::PendingPool;

use crate::block::SignedTx;
use crate::mempool::Queued;
use crate::replica::{Halt, TxOutcome};

use super::generation::{engine_unlisted_peers, AddressIndex};
use super::limits::{claim_limiter, read_limiter, Source, RATE_LIMIT_MAX_KEYS};
use super::{
    ClaimGate, Generation, ReadBase, COARSE_SOURCE_FACTOR, DRY_RUN_BUCKET_CAPACITY, DRY_RUN_REFILL_PER_SEC,
    OUTCOME_CAP, READ_BUCKET_CAPACITY, READ_BUCKET_REFILL_PER_SEC,
};
use crate::serve::ratelimit::{RateLimiter, SourceLimiter, Table};

/// **The ledger and the figures beside it, as the last commit left them**
/// (`NodeCore::publish`). Replaced whole, never written: a read holds the one
/// it took for as long as it builds its answer, and every figure in it is of
/// the same commit.
pub struct Published {
    /// The core's generation when this was published (`NodeCore::generation`).
    pub(super) generation: u64,
    /// The copy of the ledger at `generation`, or `None` until a commit that
    /// wrote, or the first read, takes one (`NodeCore::read_base`): a copy is
    /// taken at the commit that moved the generation, and at the empty block
    /// past `REPLAY_MAX` (`NodeCore::empty_since`); a node just opened, or a
    /// test that wrote the ledger itself, takes its first at the first read.
    pub(super) copy: Option<Arc<Generation>>,
    pub(super) index: usize,
    pub(super) height: u64,
    pub(super) history_floor: u64,
    pub(super) moved_at: u64,
    pub(super) committed: u64,
    pub(super) app_hash: [u8; 32],
    pub(super) last_time_secs: u64,
}

impl Published {
    /// The copy, when it is of this publication's generation.
    pub(super) fn current_copy(&self) -> Option<&Arc<Generation>> {
        self.copy.as_ref().filter(|c| c.number == self.generation)
    }

    /// The height of the last committed block.
    pub fn height(&self) -> u64 {
        self.height
    }

    /// The state root the last committed block left.
    pub fn app_hash(&self) -> [u8; 32] {
        self.app_hash
    }

    /// The timestamp of the last committed block.
    pub fn last_time_secs(&self) -> u64 {
        self.last_time_secs
    }
}

/// **The read surface's budgets**: the per-source read buckets and the
/// allowance of failed claims (each at a source's two widths), the per-member
/// and per-partner buckets a verified credential spends, and the per-viewer
/// dry-run bucket (`READ_BUCKET_CAPACITY`, `DRY_RUN_BUCKET_CAPACITY`).
pub(crate) struct Budgets {
    pub(super) read: SourceLimiter,
    pub(super) member: RateLimiter,
    pub(super) partner: RateLimiter,
    pub(super) claim: SourceLimiter,
    pub(super) dry_run: RateLimiter,
}

impl Budgets {
    fn new(factor: u16) -> Budgets {
        Budgets {
            read: read_limiter(factor),
            member: RateLimiter::new(READ_BUCKET_CAPACITY, READ_BUCKET_REFILL_PER_SEC, RATE_LIMIT_MAX_KEYS),
            partner: RateLimiter::new(READ_BUCKET_CAPACITY, READ_BUCKET_REFILL_PER_SEC, RATE_LIMIT_MAX_KEYS),
            claim: claim_limiter(factor),
            dry_run: RateLimiter::new(DRY_RUN_BUCKET_CAPACITY, DRY_RUN_REFILL_PER_SEC, RATE_LIMIT_MAX_KEYS),
        }
    }
}

/// Commit-time outcome of every transaction this replica has applied
/// (bounded, FIFO-evicted), so a client can learn a tx failed at commit even
/// though ingress said "queued", with the keys that signed it: an outcome is
/// read by them (`views::tx_outcome`). An envelope this node's proposer left
/// out of a block answers `ET-ING-006` here (`NodeCore::settle_dry_run`), until
/// a commit records it otherwise.
#[derive(Default)]
struct Outcomes {
    map: BTreeMap<[u8; 32], (TxOutcome, Arc<[Key]>)>,
    order: VecDeque<[u8; 32]>,
}

/// See the module's doc comment.
pub struct ReadSide {
    published: Mutex<Arc<Published>>,
    budgets: Mutex<Budgets>,
    /// **Every viewer signature this node has verified inside its window**, so
    /// each is admitted exactly once (`super::super::replay`).
    seen: Mutex<super::super::replay::SeenSignatures>,
    outcomes: Mutex<Outcomes>,
    /// See `AddressIndex`'s doc comment.
    address_index: Mutex<AddressIndex>,
    /// Multi-party transactions collecting signatures (`serve::pending`).
    pending: Mutex<PendingPool>,
    /// The mempool's queue as a read sees it (`Mempool::view`).
    queued: Arc<Mutex<Queued>>,
    /// The replica's halt, set once with its first cause
    /// (`Replica::halt_cell`): what every route answers 503 with.
    halt: Arc<OnceLock<Halt>>,
    chain_id: Arc<str>,
    /// The probe's count of partner-key claims whose signature was checked.
    #[cfg(test)]
    claims_verified: std::sync::atomic::AtomicU64,
    /// The probe's gauge of dry runs executing together (`DryRunGauge`).
    #[cfg(test)]
    pub(crate) dry_run_gauge: Arc<super::DryRunGauge>,
}

/// Take a lock of the read side. A poisoned table is still whole: each write
/// to it either happened or did not, and no read may be refused for a panic
/// elsewhere.
fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl ReadSide {
    pub(super) fn new(
        published: Published,
        queued: Arc<Mutex<Queued>>,
        halt: Arc<OnceLock<Halt>>,
        chain_id: Arc<str>,
    ) -> ReadSide {
        ReadSide {
            published: Mutex::new(Arc::new(published)),
            budgets: Mutex::new(Budgets::new(COARSE_SOURCE_FACTOR)),
            seen: Default::default(),
            outcomes: Default::default(),
            address_index: Default::default(),
            pending: Default::default(),
            queued,
            halt,
            chain_id,
            #[cfg(test)]
            claims_verified: Default::default(),
            #[cfg(test)]
            dry_run_gauge: Default::default(),
        }
    }

    /// What the last commit published.
    pub fn published(&self) -> Arc<Published> {
        held(&self.published).clone()
    }

    /// Put `next` in place of what was published. The one it replaces is
    /// freed beside the caller, which holds the node lock: freeing a copy of
    /// the ledger is a pass over the maps no later block shares.
    pub(super) fn publish(&self, next: Published) {
        let retired = std::mem::replace(&mut *held(&self.published), Arc::new(next));
        free_beside(retired);
    }

    /// **What a read builds its answer from, with no lock but this one's**: the
    /// published copy and the figures of the same commit, with the queue's
    /// length and the engine's count of unlisted peers as they stand. `None`
    /// when no copy of the published generation has been taken yet
    /// (`Published::copy`), which the caller takes under the node lock
    /// (`Node::read_base`).
    pub fn base(&self) -> Option<ReadBase> {
        let published = self.published();
        let copy = published.current_copy()?.clone();
        Some(ReadBase {
            copy,
            index: published.index,
            height: published.height,
            history_floor: published.history_floor,
            moved_at: published.moved_at,
            committed: published.committed,
            app_hash: published.app_hash,
            mempool: self.queued_len(),
            unlisted_peers: engine_unlisted_peers(),
        })
    }

    /// The chain this node serves.
    pub fn chain_id(&self) -> &str {
        &self.chain_id
    }

    /// Where the replica stopped, if it did: the first cause.
    pub fn halted(&self) -> Option<&Halt> {
        self.halt.get()
    }

    /// How many envelopes the mempool queues.
    pub fn queued_len(&self) -> usize {
        held(&self.queued).len()
    }

    /// The keys that signed the queued envelope `h`, if it is queued.
    pub fn queued_signers(&self, h: &[u8; 32]) -> Option<Arc<[Key]>> {
        held(&self.queued).signers_of(h)
    }

    /// The pending pool.
    pub fn pending(&self) -> MutexGuard<'_, PendingPool> {
        held(&self.pending)
    }

    /// The viewer signatures admitted inside their window.
    pub(crate) fn seen(&self) -> MutexGuard<'_, super::super::replay::SeenSignatures> {
        held(&self.seen)
    }

    /// Resolve a raw 20-byte wallet address to a member id on `state` through
    /// the cached index (`AddressIndex`).
    pub fn resolve_address(&self, state: &edet_state::State, addr: &[u8; 20]) -> Option<u64> {
        held(&self.address_index).resolve(state, addr)
    }

    /// The recorded outcome of `h` with the keys that signed it, if it is
    /// still within the window.
    pub fn outcome(&self, h: &[u8; 32]) -> Option<(TxOutcome, Arc<[Key]>)> {
        held(&self.outcomes).map.get(h).cloned()
    }

    /// How many outcome keys are kept.
    pub(super) fn outcomes_len(&self) -> usize {
        held(&self.outcomes).map.len()
    }

    /// One envelope's outcome, under both its keys (`NodeCore::record_outcome`).
    pub(super) fn record_outcome(&self, stx: &SignedTx, outcome: TxOutcome, chain_id: &str) {
        let signers: Arc<[Key]> = stx.signers.clone().into();
        let replay = matches!(outcome, Err(e) if e.0 == edet_state::errors::ET_TX_REPLAY);
        let mut outcomes = held(&self.outcomes);
        let Outcomes { map, order } = &mut *outcomes;
        for h in [stx.hash().ok(), stx.id(chain_id).ok()].into_iter().flatten() {
            if replay && map.contains_key(&h) {
                continue;
            }
            if map.insert(h, (outcome, signers.clone())).is_none() {
                order.push_back(h);
                if order.len() > OUTCOME_CAP {
                    if let Some(old) = order.pop_front() {
                        map.remove(&old);
                    }
                }
            }
        }
    }

    /// Key the read budgets' /48 buckets on `factor` (`NodeCore::with_ipv6_coarse_factor`).
    pub(super) fn set_coarse_factor(&self, factor: u16) {
        let mut b = held(&self.budgets);
        b.read = read_limiter(factor);
        b.claim = claim_limiter(factor);
    }

    /// The budgets' tables, for the metrics page:
    /// `[read, read_prefix, member_read, partner, claim, claim_prefix, dry_run]`.
    pub(super) fn tables(&self) -> [Table; 7] {
        let b = held(&self.budgets);
        let [read, read_prefix] = b.read.tables();
        let [claim, claim_prefix] = b.claim.tables();
        [read, read_prefix, b.member.table(), b.partner.table(), claim, claim_prefix, b.dry_run.table()]
    }

    /// Is this source still under its read-rate budget, and its /48 under its
    /// own? Takes `cost` tokens from both when they are: what the read may
    /// COST rather than the fact of it (`RateLimiter::allow_cost`,
    /// `http::read_cost`), and nothing from either when one refuses
    /// (`SourceLimiter::allow_cost`). `source` is what `source_key` made of the
    /// request's address. Called from the `read_rate_limit` middleware layer
    /// (`http.rs`), never from a handler directly — the perimeter check belongs
    /// at the layer, not scattered across individual views.
    pub(crate) fn allow_read_cost(&self, source: &Source, cost: f64) -> bool {
        held(&self.budgets)
            .read
            .allow_cost(&source.fine, source.coarse.as_deref(), cost)
    }

    /// **May a read that names a recorded partner key, or carries a viewer
    /// credential, have its signature checked?** The check is a curve
    /// operation and naming a key or a member is free (`auth::corridor_partner`,
    /// `auth::bill_signed_read`), so it is paid for before it is made. A source
    /// with read tokens pays out of them: a claim that fails is charged to it
    /// like any read. A source with none is let check a few claims
    /// (`CLAIM_ALLOWANCE_CAPACITY`) that failed, and then none: the claim is
    /// charged to its source unchecked, which refuses it.
    pub(crate) fn claim_gate(&self, source: &Source) -> ClaimGate {
        let mut b = held(&self.budgets);
        if b.read.has_token(&source.fine, source.coarse.as_deref()) {
            ClaimGate::Open
        } else if b.claim.has_token(&source.fine, source.coarse.as_deref()) {
            ClaimGate::OnAllowance
        } else {
            ClaimGate::Shut
        }
    }

    /// Whether the source has a check left on its allowance of failed claims
    /// (`NodeCore::gossip_claim_gate`).
    pub(super) fn claim_has_token(&self, source: &Source) -> bool {
        held(&self.budgets).claim.has_token(&source.fine, source.coarse.as_deref())
    }

    /// A claim checked on the allowance (`ClaimGate::OnAllowance`) failed: it
    /// takes one of the source's checks.
    pub(crate) fn spend_claim_allowance(&self, source: &Source) {
        held(&self.budgets)
            .claim
            .allow_cost(&source.fine, source.coarse.as_deref(), 1.0);
    }

    /// **Is this recorded partner validator under its own read budget?** Takes
    /// `cost` tokens from the bucket of its consensus key
    /// (`Budgets::partner`), never from the source's: the key is one a
    /// credential verified, and a corridor records at most
    /// `corridor::MAX_PARTNER_SET` of them, so the buckets are bounded by the
    /// ledger and nobody can fill one by sending bytes.
    pub(crate) fn allow_partner_cost(&self, key: &[u8; 32], cost: f64) -> bool {
        held(&self.budgets).partner.allow_cost(key, cost)
    }

    /// **Is this member under its own read budget?** Takes `cost` tokens from
    /// the bucket of the member a verified credential admits
    /// (`auth::bill_signed_read`), never from the source's: the id is one a
    /// signature verified, and a member is a seated row, a stock priced in the
    /// cut, so the buckets are bounded by the ledger and nobody can fill one
    /// by sending bytes. Its table is bounded and swept as every limiter's is
    /// (`RateLimiter`), and served as `edet_limiter_buckets{table="member_read"}`.
    pub(crate) fn allow_member_read_cost(&self, member: MemberId, cost: f64) -> bool {
        held(&self.budgets).member.allow_cost(&member.to_le_bytes(), cost)
    }

    /// Hand back what `allow_member_read_cost` charged for a credential that
    /// then failed to be spent (`auth::bill_signed_read`): it is charged to the
    /// source instead.
    pub(crate) fn refund_member_read(&self, member: MemberId, cost: f64) {
        held(&self.budgets).member.refund(&member.to_le_bytes(), cost);
    }

    /// Whether `viewer` may take one more ledger copy for a dry run now: one
    /// token for the copy and for the signatures verified before it.
    pub fn allow_dry_run(&self, viewer: u64) -> bool {
        held(&self.budgets).dry_run.allow(&viewer.to_le_bytes())
    }

    /// **A dry run the node had no permit for gives its token back**
    /// (`http::check_tx`): it copied no ledger. The signatures it verified
    /// first are paid by the request's read token (`http::meter`), so a
    /// party retrying a busy node spends its read budget, never its dry runs.
    pub fn refund_dry_run(&self, viewer: u64) {
        held(&self.budgets).dry_run.refund(&viewer.to_le_bytes(), 1.0);
    }

    /// Count one partner-key claim whose signature was checked.
    #[cfg(test)]
    pub(crate) fn claim_verified(&self) {
        self.claims_verified.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Partner-key claims whose signature was checked so far.
    #[cfg(test)]
    pub(crate) fn claims_verified(&self) -> u64 {
        self.claims_verified.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The budgets, for the probes that set their clocks or spend them.
    #[cfg(test)]
    pub(crate) fn budgets(&self) -> MutexGuard<'_, Budgets> {
        held(&self.budgets)
    }
}

/// **Free a retired publication beside the caller**, on one thread that does
/// nothing else: the caller holds the node lock, and the copy it retires may be
/// the last reference to maps no later copy shares. Inline when that thread
/// cannot be had.
fn free_beside(retired: Arc<Published>) {
    static FREER: OnceLock<Option<std::sync::mpsc::Sender<Arc<Published>>>> = OnceLock::new();
    let freer = FREER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Arc<Published>>();
        std::thread::Builder::new()
            .name("edet-free".into())
            .spawn(move || {
                for retired in rx {
                    drop(retired);
                }
            })
            .ok()
            .map(|_| tx)
    });
    if let Some(Err(e)) = freer.as_ref().map(|tx| tx.send(retired)) {
        drop(e.0);
    }
}
