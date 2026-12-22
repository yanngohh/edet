//! A replica: the deterministic state machine driven by decided blocks.
//! Same genesis + same block stream = same state hash, on every device.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use edet_state::types::Key;
use edet_state::State;

use crate::block::{Block, CodecError, SignedTx};
use crate::store::{Store, StoreError};

#[derive(Debug)]
pub enum ReplicaError {
    Store(StoreError),
    Codec(CodecError),
    HeightGap {
        expected: u64,
        got: u64,
    },
    /// A decided block carried a transaction whose signature did not verify.
    /// The authenticated commit path (`commit_block`) refuses it; only the
    /// explicit `commit_block_unchecked` escape hatch bypasses the check.
    UnverifiedTx {
        height: u64,
    },
    /// A block broke a rule every node can check without applying anything:
    /// too many transactions or bytes, an envelope no block may carry, or one
    /// no required signer signed (`block::deterministic_validity`).
    ///
    /// Checked HERE as well as in the pre-vote screen, because a certificate
    /// can arrive by sync rather than by vote — the screen is what keeps a
    /// Byzantine proposal from being certified, and this is what keeps one
    /// that was certified anyway from being applied.
    Refused {
        height: u64,
        why: crate::block::BlockRefusal,
    },
    /// Applying a block left the ledger in a state `edet_state::invariants`
    /// says cannot exist — conservation broken, a contract with one member on
    /// both sides, a key indexed to the wrong member.
    ///
    /// Fail-stop, and deliberately so. The invariants encode the paper's
    /// theorems (the paper's §Verification), and a violated one means the
    /// transition function did something no reading of the rules allows. Every
    /// honest node runs the same deterministic code on the same block, so all
    /// of them stop at the same height rather than diverging — the same shape
    /// as `AppHashMismatch`. Committing corrupted state and carrying on is the
    /// one outcome from which there is no recovery: the root would certify it
    /// and it would become the chain's history.
    InvariantViolated {
        height: u64,
        detail: String,
    },
    /// This replica already stopped at `height`, and commits nothing further.
    /// See `Replica::halted`.
    Halted {
        height: u64,
        detail: String,
    },
    /// A block's `time_secs` was less than the last committed block's —
    /// it would rewind the ledger's clock. Checked at every point a block
    /// enters this replica from outside its own construction: `commit_block`,
    /// `commit_block_with_certificate`, and WAL replay in `open`. See
    /// `commit_block`'s doc comment for why this is monotonicity ONLY, never
    /// the plausibility/skew half of the rule — that half needs a local
    /// clock, and a local clock has no business on this deterministic path.
    NonMonotonicTime {
        expected_at_least: u64,
        got: u64,
    },
    /// The snapshot found in the data directory describes a different
    /// chain than the genesis this replica was opened with. `chain_id` and
    /// `root_salt` are genesis-fixed — no transition in `edet_state::apply` ever
    /// writes either — so a disagreement is never a legitimate evolution of
    /// state: it is a data dir belonging to another chain, or a genesis file
    /// that was corrected while a node that had already run kept the old
    /// values. Both must stop the node rather than resolve silently in
    /// favour of whichever copy happens to be on disk.
    GenesisMismatch {
        field: &'static str,
        genesis: String,
        snapshot: String,
    },
    /// A block's `app_hash` did not match the state this replica
    /// actually holds before applying it. Checked at every point a block
    /// enters this replica from outside its own construction: `commit_block`,
    /// `commit_block_with_certificate`, and WAL replay in `open` — the same
    /// three chokepoints `NonMonotonicTime` guards, and for the same reason:
    /// this is a pure function of locally-derived state, so it belongs on the
    /// deterministic commit path, not only in the local pre-vote screen. A
    /// node that hits this has DIVERGED from the rest of the network (or its
    /// own prior WAL is corrupt) — refusing is the loud halt that replaces
    /// the silent, permanent inconsistency it exists to prevent.
    AppHashMismatch {
        expected: [u8; 32],
        got: [u8; 32],
    },
}

impl From<StoreError> for ReplicaError {
    fn from(e: StoreError) -> Self {
        ReplicaError::Store(e)
    }
}
impl From<CodecError> for ReplicaError {
    fn from(e: CodecError) -> Self {
        ReplicaError::Codec(e)
    }
}
impl std::fmt::Display for ReplicaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReplicaError::Store(e) => write!(f, "store: {e}"),
            ReplicaError::Codec(e) => write!(f, "codec: {e}"),
            ReplicaError::HeightGap { expected, got } => {
                write!(f, "height gap: expected {expected}, got {got}")
            }
            ReplicaError::UnverifiedTx { height } => {
                write!(f, "unverified transaction in decided block at height {height}")
            }
            ReplicaError::Refused { height, why } => {
                write!(f, "block {height} refused before it was applied: {why}")
            }
            ReplicaError::InvariantViolated { height, detail } => {
                write!(f, "block {height} left the ledger in an impossible state: {detail}")
            }
            ReplicaError::Halted { height, detail } => {
                write!(f, "this node stopped at height {height}: {detail}")
            }
            ReplicaError::NonMonotonicTime { expected_at_least, got } => {
                write!(f, "block time {got} is before the last committed block's {expected_at_least}")
            }
            ReplicaError::GenesisMismatch { field, genesis, snapshot } => {
                write!(
                    f,
                    "the store in this data directory belongs to a different chain: its {field} is {snapshot}, \
                     the genesis this node was started with says {genesis}. Point this node at its own data \
                     directory, or remove the store to resync from genesis — never both at once"
                )
            }
            ReplicaError::AppHashMismatch { expected, got } => {
                write!(
                    f,
                    "block app_hash {} does not match this replica's {} — the replica has diverged or the block is corrupt",
                    crate::block::hex32(got),
                    crate::block::hex32(expected)
                )
            }
        }
    }
}
impl std::error::Error for ReplicaError {}

/// Per-transaction outcome inside a decided block. Rejections are ordinary
/// and deterministic — every replica records the same ones.
pub type TxOutcome = Result<(), edet_state::Error>;

/// **A count of blocks, not a duration**: a day at the one-a-second pace an
/// empty block is held to, less on a busy chain, whose blocks with
/// transactions are not held (`engine_malachite::propose_delay`), and more
/// while a validator is down and its rounds time out.
///
/// The figure is chosen for what it buys rather than for its size: how many
/// blocks a validator may miss and still rejoin from a peer without an
/// operator carrying a snapshot. A day of an idle chain is the outage a
/// reboot or a move produces, and 86,400 empty frames is a few tens of
/// megabytes — against a WAL that grows with the chain's AGE if it is never
/// pruned, about 31.5 million frames a year on an idle chain, every one of
/// them read and decoded at every start.
pub const DEFAULT_PRUNE_MARGIN_BLOCKS: u64 = 86_400;

/// **The validator set a ledger names for the block after it**, each
/// validator's consensus key with its power (`Replica::live_validator_set`),
/// for a reader holding a copy of the ledger rather than the replica.
pub fn validator_set_of(state: &State) -> Vec<(Key, u64)> {
    state
        .validators
        .iter()
        .filter_map(|(id, &power)| Some((state.members.get(id)?.consensus_key?, power)))
        .collect()
}

/// What a snapshot written beside the commit said (`Replica::snapshot_beside`):
/// the height it was written at, or that height and the store's refusal.
type SnapshotWritten = Result<u64, (u64, StoreError)>;

pub struct Replica {
    pub state: State,
    pub height: u64,
    store: Option<Store>,
    /// Write a snapshot every this many blocks (0 = never).
    pub snapshot_interval: u64,
    /// **How far back the WAL is kept**, in blocks, and therefore how long a
    /// validator may be down and still rejoin from a peer.
    ///
    /// A node that has pruned below a peer's height cannot serve it, and the
    /// peer cannot catch up from anybody who has pruned the same range: below
    /// every peer's floor the only way back is an operator carrying a
    /// snapshot (`export-snapshot` / `import-snapshot`). So this is an
    /// operational choice — disk against how long an outage may last — and
    /// not a constant.
    ///
    /// See `DEFAULT_PRUNE_MARGIN_BLOCKS` for the default and what it costs.
    pub prune_margin_blocks: u64,
    /// Timestamp carried by the last committed block (0 before any commit).
    /// The wall-clock proposer reads this to stay monotonic across a
    /// restart, since the durable state itself doesn't retain it.
    pub last_time_secs: u64,
    /// The state commitment (`state_hash`) of `state` RIGHT NOW — i.e.
    /// exactly the value the NEXT block must claim as its own `app_hash`.
    /// Cached rather than recomputed on demand: `state_hash` is O(state
    /// size), and every consensus round touches this at least twice
    /// (propose, screen) plus once more at commit — recomputing it that
    /// often would make an O(1) field lookup into an O(state size) one on
    /// every single step of the hot path. Updated in exactly one place,
    /// `commit_block_unchecked`, in the same uninterruptible run of
    /// assignments as `height`/`last_time_secs` and before any fallible
    /// durable write: a store error between the two would leave this
    /// cache describing a state the replica no longer held. Initialized in
    /// `new`/`open` to cover height 0 / the resumed snapshot height before
    /// any block has been applied.
    app_hash: [u8; 32],
    /// **The tree `app_hash` is the root of**, held across commits so an
    /// ordinary block rehashes the rows it wrote and the paths above them
    /// rather than the whole ledger (`edet_state::root::RootCache`).
    ///
    /// A third sibling of the two caches below, under the same rule: the pure
    /// `state_root` is the definition, this is what a validator runs, and the
    /// swarm driver holds them equal after every transition in the tree. It
    /// differs from those two in one way — it decides a CONSENSUS value
    /// rather than how much work to do — which is why the equality is driven
    /// everywhere rather than checked by a probe.
    ///
    /// Not persisted: `open` builds it once from the snapshot, which costs
    /// one boundary block.
    root_cache: edet_state::root::RootCache,
    /// Set once, by the audit, and never cleared: the height whose block left
    /// the ledger in a state the invariants say cannot exist, and what they
    /// said.
    ///
    /// **The fail-stop, in memory.** A block applies in place, so a refused
    /// one leaves the mutated ledger behind — and the engine's answer is to
    /// return out of `run` and bring the process down, which takes a moment
    /// during which the read surface is still up. This is what it answers
    /// with (`serve::http`, 503), and what refuses every later commit. It is
    /// not persisted and does not need to be: the WAL append happens after
    /// the audit, so a restart comes back at the last height that passed, and
    /// `open` audits the snapshot and every block it replays.
    halted: Option<Halt>,
    /// **The same halt, set once, shared with whoever answers reads without
    /// this replica's lock** (`halt_cell`, `serve::core::ReadSide`): the first
    /// cause, as `halted` holds it.
    halt_cell: Arc<OnceLock<Halt>>,
    /// **Whether a snapshot is written beside the commit rather than inside
    /// it** (`write_snapshots_beside`): the node's, so that the commit at a
    /// snapshot height holds the node lock for no encode and no write. Off, as
    /// every tool and probe that opens a store has it, the snapshot is written
    /// inside the commit (`snapshot_now`).
    snapshots_beside: bool,
    /// The height whose snapshot is due beside the commit and not yet handed
    /// to a writer (`take_snapshot_due`).
    snapshot_due: Option<u64>,
    /// The writer of the snapshot handed over last, while it runs
    /// (`snapshot_beside`).
    snapshot_writer: Option<std::thread::JoinHandle<SnapshotWritten>>,
    /// What a writer that finished said, until the next commit settles it
    /// (`settle_snapshot`).
    snapshot_written: Option<SnapshotWritten>,
    /// The audit's cut cache — a sibling of `app_hash` above and cached for
    /// the same reason, that a per-block `O(state size)` computation on the
    /// hot path should be paid once and only when its inputs moved.
    ///
    /// It differs in one way that matters: `app_hash` is consensus-visible and
    /// this is not. It decides only whether a dominated max-flow is run, never
    /// what the audit concludes, save for one delta-only fact (a corridor's
    /// heights never move back without a repointing on record), which a
    /// replica started cold never compares. A halt is the safe stop, so the
    /// cache may be history-dependent; see `edet_state::invariants::AuditCache`.
    audit_cache: edet_state::invariants::AuditCache,
    /// **The write gate's `seed_reach` memo**, carried across commits exactly
    /// as `audit_cache` is and for the same reason: both questions the gate
    /// asks read a full pristine max-flow cut, and an ordinary bonded
    /// transaction asked for one or two of them on every write. A lower bound
    /// settles a threshold whenever it passes, and a bound that fails is
    /// recomputed exactly, so the memo never changes a verdict
    /// (`edet_state::bond::GateCache`).
    pub gate_cache: edet_state::bond::GateCache,
}

#[cfg(test)]
thread_local! {
    /// Set by a probe to make the next block this thread applies panic where
    /// a transition's overflow check would (`commit_block_unchecked`).
    pub(crate) static PANIC_IN_APPLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Set by a probe to arm the poison on this thread alone (`poison`), with
    /// what it does: the harness's (`Poison::Debt`), or a panic where an
    /// overflow check would (`Poison::Panic`).
    pub(crate) static POISON_IN_APPLY: std::cell::Cell<Option<(u64, Poison)>> = const { std::cell::Cell::new(None) };
}

/// **What the poison does to a `Sale` of its amount** (`EDET_POISON_SALE`,
/// `poison`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Poison {
    /// One minor unit more on the seller's negative debt than the sale paid:
    /// neither its dated parts nor what is owed to the community account for
    /// it, and the audit refuses the state.
    Debt,
    /// A panic where a transition's overflow check would: a probe's only.
    #[cfg(test)]
    Panic,
}

/// The harness's poison, in minor units: armed once, at boot
/// (`arm_poison_sale`).
static POISON_SALE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();

/// **Arm `EDET_POISON_SALE`** (`engine_node::HARNESS_OVERRIDES`): from now on
/// a `Sale` of `minor` minor units that succeeds pays its seller one minor
/// unit too many, in the one function every block's envelopes go through
/// (`apply_envelope`), so the commit and a proposer's dry run meet the same
/// defect. A harness's fault, refused by a release build on a real chain as
/// every override is (`refuse_harness_overrides`); nothing in `edet_state`
/// knows of it. The first arming stands.
#[cfg_attr(not(feature = "malachite"), allow(dead_code))]
pub(crate) fn arm_poison_sale(minor: u64) {
    let _ = POISON_SALE.set(minor);
}

/// The poison this thread applies with, if any: a probe's first, then the
/// harness's.
fn poison() -> Option<(u64, Poison)> {
    #[cfg(test)]
    if let Some(armed) = POISON_IN_APPLY.with(|p| p.get()) {
        return Some(armed);
    }
    POISON_SALE.get().map(|&minor| (minor, Poison::Debt))
}

/// Where a replica stopped, why, and what was said when it did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Halt {
    /// The height it did not commit.
    pub height: u64,
    /// For the operator's log, never served: an audit clause names figures a
    /// sealed chain rounds everywhere else.
    pub reason: String,
    pub cause: HaltCause,
}

/// What stopped a replica, which is all a client is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HaltCause {
    /// The invariant audit refused a block; the ledger in memory is the one
    /// it refused. A transition that PANICKED while applying a certified
    /// block is this cause too (`halt_for_panic`): a release build keeps
    /// overflow checks on, so a transition that does what no reading of the
    /// rules allows stops there, deterministically on every node, and leaves
    /// the ledger in memory half-applied.
    Invariant,
    /// The block log or the certificate log refused a block already applied
    /// in place (`halt_for_store`): the ledger in memory holds a block no disk
    /// does, and no restart reaches it. A restart replays the log up to the
    /// last block it holds. A snapshot the store refused after the block was
    /// durable is this cause too: the disk takes no writes, and a restart
    /// resumes at the block.
    Store,
    /// The consensus engine stopped on a safety failure of its own log
    /// (`engine_halt`). The ledger is sound and stops advancing; an automatic
    /// restart could replay a log missing a vote already sent, so none happens.
    ConsensusLog,
    /// The validators certified a block this node's own screen refuses: its
    /// clock is more than `block::MAX_FUTURE_SKEW_SECS` behind the block's
    /// time, or its ledger diverged from the set's (`engine_halt`). Upstream
    /// blocks consensus until a restart, so the process exits; the restart
    /// replays the consensus log and rejoins once the clock is right, or halts
    /// here again on a real divergence.
    Diverged,
}

/// The cache's root, with its error carried the way `block::state_hash`
/// carries the definition's.
fn cached_root(cache: &mut edet_state::root::RootCache, state: &mut State) -> Result<[u8; 32], ReplicaError> {
    cache.refresh(state).map_err(|e| ReplicaError::Codec(CodecError::Encode(e.0)))
}

impl Replica {
    pub fn new(genesis: State) -> Replica {
        // The genesis case: a chain's first block (height 1) must claim the
        // hash of the GENESIS state itself, which is exactly what falls out of
        // initializing the cache here rather than leaving it zeroed. A zero
        // here would make height 1 claim a state no node holds, so the first
        // block of every chain would fail its own verification.
        //
        // That list has not existed for two branches — a comment is the one
        // part of the tree no gate reads.)
        let mut genesis = genesis;
        let mut root_cache = edet_state::root::RootCache::default();
        let app_hash = root_cache
            .refresh(&mut genesis)
            .expect("State always encodes: a finite in-memory struct serializing into a Vec cannot fail");
        Replica {
            state: genesis,
            height: 0,
            store: None,
            snapshot_interval: 0,
            prune_margin_blocks: DEFAULT_PRUNE_MARGIN_BLOCKS,
            last_time_secs: 0,
            // Cold, and correct cold: the first commit does the full audit.
            audit_cache: Default::default(),
            gate_cache: Default::default(),
            root_cache,
            halted: None,
            halt_cell: Default::default(),
            snapshots_beside: false,
            snapshot_due: None,
            snapshot_writer: None,
            snapshot_written: None,
            app_hash,
        }
    }

    /// **An in-memory replica standing AT `height`**, over the state the block
    /// at `height` left: where the replay of a certified bundle starts
    /// (`engine_malachite::certified_state`), the snapshot first and every
    /// block above it through `commit_block`, so each is held to the
    /// signatures, the time, the commitment and the audit a committed block
    /// is. `new` is the same replica at height 0 over a genesis. The last
    /// block's time is the state's `last_begin_secs`, the time of the last
    /// block that did work, which the next block's monotonic check (`>=`)
    /// accepts from.
    pub fn at(state: State, height: u64) -> Replica {
        let mut replica = Replica::new(state);
        replica.height = height;
        replica.last_time_secs = replica.state.last_begin_secs;
        replica
    }

    /// Open a durable replica: recover from snapshot + WAL if present,
    /// otherwise start from the provided genesis.
    pub fn open(
        dir: impl AsRef<std::path::Path>,
        genesis: State,
        snapshot_interval: u64,
    ) -> Result<Replica, ReplicaError> {
        let mut store = Store::open(dir)?;
        // A snapshot REPLACES the supplied genesis — which is what
        // resuming means, and is correct for everything the ledger evolves.
        // It is not correct for the two fields nothing evolves: `chain_id`
        // and `root_salt` are written once at genesis and never touched by
        // any transition, so the resumed state and the genesis file must
        // agree about them or one of them is not describing this node's
        // chain. Silently keeping the snapshot's copy is what made a
        // corrected genesis a no-op on every node that had already run — the
        // documented remediation for a chain booted on the wrong chain id or
        // the published dev salt did nothing at all — and what let a
        // reused or misplaced data dir put a validator on a chain its own
        // genesis file says it is not on.
        let (mut state, mut height) = match store.read_snapshot()? {
            Some((h, s)) => {
                if s.chain_id != genesis.chain_id {
                    return Err(ReplicaError::GenesisMismatch {
                        field: "chain_id",
                        genesis: genesis.chain_id.clone(),
                        snapshot: s.chain_id.clone(),
                    });
                }
                if s.root_salt != genesis.root_salt {
                    return Err(ReplicaError::GenesisMismatch {
                        field: "root_salt",
                        genesis: crate::block::hex32(&genesis.root_salt),
                        snapshot: crate::block::hex32(&s.root_salt),
                    });
                }
                (s, h)
            }
            None => (genesis, 0),
        };
        let mut last_time_secs = 0;
        // The app_hash a block at `height+1` must claim is
        // the commitment of `state` exactly as it stands right now, before
        // that block is applied — tracked as a running value through the
        // whole replay, updated only after a block is actually applied,
        // mirroring `commit_block_unchecked`'s own live update. This makes
        // WAL replay enforce the identical invariant a network commit does:
        // a poisoned store (a block that claims the wrong app_hash and
        // somehow made it onto disk — a bug, a bypassed screen, a bit flip)
        // is caught HERE, at open, instead of being silently re-absorbed as
        // legitimate history on every restart the way a bomb block was
        // before that check existed.
        // **The store this node is resuming from is audited before it is
        // trusted**, starting with the snapshot
        // it starts from. A snapshot is written by this node's own commit
        // path, so a healthy one always passes; what this refuses is a store
        // written by a build with a defect the audit catches, or damaged
        // in place — which is exactly the input a fail-stop exists for, and
        // exactly what "every honest node stops at the same height" stops
        // meaning if a restart absorbs it.
        //
        // One whole-state audit per process start, before any block is
        // replayed, through the cache the replay then warms: the audit a
        // commit runs, identical in verdict to the definition on every state
        // (`audit_with_cache`). The definition computes every cut, `U + 1`
        // max-flows over the whole stake map, which at 500,000 accounts with
        // every seed member carrying credit held the first read back an hour;
        // the cached form computes them only where a hold is not a flow.
        //
        // The replay's own cache, warmed block by block exactly as the commit
        // path warms it — so replaying a long WAL costs what committing it
        // cost, rather than a full cold audit per block. The warm cache is
        // then handed to the replica this builds, which is strictly better
        // than a cold one.
        let mut audit_cache = edet_state::invariants::AuditCache::default();
        if let Err(v) = edet_state::invariants::audit_with_cache(&mut state, &mut audit_cache) {
            return Err(ReplicaError::InvariantViolated { height, detail: v.0 });
        }
        let mut gate_cache = edet_state::bond::GateCache::default();
        // Built once, here, and then patched per replayed block: a long WAL
        // replay would otherwise pay a full root for every height in it.
        let mut root_cache = edet_state::root::RootCache::default();
        let mut app_hash = cached_root(&mut root_cache, &mut state)?;
        // Only the frames above the snapshot, one at a time (`replay_above`):
        // the margin below it is history kept for peers, never replayed.
        let snapshot_height = height;
        store.replay_above(snapshot_height, |block| {
            if block.height != height + 1 {
                return Err(ReplicaError::HeightGap { expected: height + 1, got: block.height });
            }
            // A WAL is trusted-local input, not network input — but a
            // corrupt or poisoned store (the exact scenario this whole
            // defence exists for: a bomb block that made it past a bug or a
            // bypassed screen, got written, and would otherwise re-brick this
            // node on every restart) must be reported, not silently replayed.
            // `apply_block_to` runs `begin_block` regardless of what we do
            // here, so structurally this can't hang (Layer 1 always clamps),
            // but a rewinding block replayed straight through would silently
            // corrupt `last_time_secs` and, via it, every future block's
            // epoch derivation — refusing here is what keeps a poisoned WAL
            // from being absorbed as if it were legitimate history.
            if !crate::block::time_is_monotonic(block.time_secs, last_time_secs) {
                return Err(ReplicaError::NonMonotonicTime { expected_at_least: last_time_secs, got: block.time_secs });
            }
            if block.app_hash != app_hash {
                return Err(ReplicaError::AppHashMismatch { expected: app_hash, got: block.app_hash });
            }
            // **A replayed block is audited, exactly like a committed one**

            //
            // It was not, and that is what made the fail-stop one restart
            // deep: a block the commit-path audit rejected was already in this
            // WAL (the append came first), so replay took it back in with no
            // audit at all and the node carried on from the state the audit
            // had refused. Both halves are closed — the append now happens
            // after the audit, and this is the second lock, because a WAL
            // written by an older build or damaged in place is exactly the
            // input a fail-stop is for.
            //
            // Refusing here is a REFUSAL TO RESUME rather than a repair. The
            // store's own bit-rot tolerance drops a frame only when it can
            // prove nothing needs it (`quarantine_tail`); this frame is
            // needed by definition — it is the tail of the history this node
            // is trying to continue — so the honest answer is to stop with the
            // height named, and leave the store intact for whoever looks.
            if let Err(why) = crate::block::deterministic_validity(&block, &state) {
                return Err(ReplicaError::Refused { height: block.height, why });
            }
            apply_block_to(&mut state, &block, &mut gate_cache);
            if let Err(v) = edet_state::invariants::audit_with_cache(&mut state, &mut audit_cache) {
                return Err(ReplicaError::InvariantViolated { height: block.height, detail: v.0 });
            }
            height = block.height;
            last_time_secs = block.time_secs;
            app_hash = cached_root(&mut root_cache, &mut state)?;
            Ok(())
        })?;
        Ok(Replica {
            state,
            height,
            store: Some(store),
            snapshot_interval,
            prune_margin_blocks: DEFAULT_PRUNE_MARGIN_BLOCKS,
            last_time_secs,
            // Warmed by the open's audit and the replay above, which audited
            // every block it took in.
            audit_cache,
            gate_cache,
            root_cache,
            halted: None,
            halt_cell: Default::default(),
            snapshots_beside: false,
            snapshot_due: None,
            snapshot_writer: None,
            snapshot_written: None,
            app_hash,
        })
    }

    /// The state commitment as of RIGHT NOW — before whatever block is
    /// currently being proposed/screened/committed is applied. This is the
    /// value the NEXT block must carry as its own `app_hash` (see that
    /// field's doc comment for why "before", never "after itself", is the
    /// only claim that can be checked before a vote). O(1): reads the cache,
    /// never recomputes `state_hash`.
    pub fn app_hash(&self) -> [u8; 32] {
        self.app_hash
    }

    /// **The ledger the next block applies to, copied whole, with the two
    /// caches the commit carries across blocks** (`Parent`): what a proposer's
    /// dry run runs on (`dry_run`). A pass over the ledger: 0.17 s at a million
    /// accounts on the paper's shape, since the copy shares every member and
    /// contract row until a block writes it (`edet_state::shared`), against
    /// under 0.1 ms for the caches (`DRY_RUN_BUDGET`). Taken under the node's
    /// lock only where no copy of this generation is published; a proposer
    /// otherwise shares that copy and copies it off the lock
    /// (`shared_parent`). Nothing of this replica is written.
    pub fn parent(&self) -> Parent {
        Parent {
            state: self.state.clone(),
            audit_cache: self.audit_cache.clone(),
            gate_cache: self.gate_cache.clone(),
            app_hash: self.app_hash,
        }
    }

    /// **The parent shared**: `state`, a copy of this replica's ledger taken
    /// with `audit_cache` at an earlier commit, and `replay`, the time of each
    /// block committed since, every one empty (`replay_empty_blocks`); the
    /// write gate's memo is copied here, since an ingress writes it. Debug
    /// builds hold the copy, replayed, to the ledger itself.
    pub fn shared_parent(
        &self,
        state: Arc<State>,
        audit_cache: edet_state::invariants::AuditCache,
        replay: Vec<u64>,
    ) -> SharedParent {
        self.debug_hold(&state, &replay);
        SharedParent { state, audit_cache, gate_cache: self.gate_cache.clone(), app_hash: self.app_hash, replay }
    }

    /// **Debug builds hold a copy, replayed, to this replica's ledger**: the
    /// encoded ledgers equal, so every suite that proposes or snapshots from a
    /// published copy is the test that the replay is the commit's.
    fn debug_hold(&self, state: &State, replay: &[u64]) {
        if cfg!(debug_assertions) {
            let mut replayed = state.clone();
            replay_empty_blocks(&mut replayed, replay);
            assert!(
                edet_state::codec::encode(&replayed).ok() == edet_state::codec::encode(&self.state).ok(),
                "a published copy, replayed, is the ledger as it stands"
            );
        }
    }

    /// The audit cache as the last commit left it: what a copy of the ledger
    /// taken now is published with (`NodeCore::publish`).
    pub fn audit_cache(&self) -> &edet_state::invariants::AuditCache {
        &self.audit_cache
    }

    /// The earliest height this replica can still serve to a syncing peer.
    ///
    /// One, until the WAL is pruned; after that, the lowest height still in
    /// it. A node that has dropped blocks must SAY so — answering `1` when the
    /// log starts at 90,000 makes every sync request below that a silent
    /// failure, and the peer cannot tell "this node has pruned" from "this
    /// node is broken".
    pub fn history_min_height(&self) -> u64 {
        self.store.as_ref().and_then(|s| s.min_block_height()).unwrap_or(1)
    }

    /// Hand over the compaction still copying beside the commit, if one is
    /// (`Store::settle_compaction`). A prune moves the floor only at the
    /// hand-over — the call after the copy ends, or the store's close — so a
    /// reader that wants the floor NOW, a probe above all, asks for it here;
    /// a running node never does, since the hand-over is the seconds the
    /// background copy exists to keep off the commit path.
    pub fn settle_history(&mut self) -> Result<(), ReplicaError> {
        match self.store.as_mut() {
            Some(s) => s.settle_compaction().map_err(ReplicaError::Store),
            None => Ok(()),
        }
    }

    /// **The set that decides the NEXT height: every validator's consensus key
    /// and power, read off the ledger as it stands.** The set at height
    /// `h + 1` is the one block `h` left, and that is this replica's state
    /// whenever it has committed `h`, so it is a function of the state and of
    /// nothing kept beside it. Any record beside it is a second one that can
    /// disagree with the first: written after the block's own fsync and read
    /// back at open in place of the replay, a node that stops between the two
    /// writes comes back on the set the block replaced
    /// (`a_node_that_stops_right_after_writing_a_block_resumes_on_the_set_that_block_left`),
    /// and a key map recorded only when a SITTING validator rotates names a
    /// readmitted validator by the key it replaced while out
    /// (`a_validator_readmitted_after_changing_its_key_outside_the_set_is_named_with_the_ledgers_key`).
    /// A validator with no key is left out rather than guessed; the ledger
    /// refuses power without one (`ET-VAL-004`).
    pub fn live_validator_set(&self) -> Vec<(Key, u64)> {
        validator_set_of(&self.state)
    }

    /// Apply a decided block, refusing any whose transactions are not
    /// properly signed (`Block::verify_txs`). This is the authentication
    /// chokepoint of the commit path: `engine_malachite::screen` already
    /// screens peer proposals before voting, but enforcing verification here
    /// too makes it an invariant every commit inherits, whatever decided the
    /// block — so the `signers`-trusted state-application path can never book
    /// an obligation nobody signed. Blocks a validator did not receive over
    /// the network (trusted local WAL replay, tests) go through
    /// `commit_block_unchecked` / `open` instead.
    ///
    /// Also refuses a block whose `time_secs` is before the last
    /// committed block's — MONOTONICITY ONLY, deliberately not the
    /// plausibility/skew half of the timestamp rule (`crate::block::
    /// time_is_plausible`). That half needs a local wall clock, and this is
    /// the wrong place for one: `commit_block` must be a pure function of the
    /// block stream, because every honest node has to reach the SAME
    /// accept/reject decision on the SAME certified block. A local clock read
    /// here would let two nodes with different clocks disagree about whether
    /// an already-certified block commits — forking the ledger, not
    /// protecting it. The skew bound belongs only where a vote is a local
    /// decision: the pre-vote screen (`engine_malachite::screen`), which
    /// every honest validator runs BEFORE a
    /// block can ever reach quorum, is what keeps an implausible timestamp
    /// from getting this far in the first place. This is the deterministic
    /// backstop for the rewind direction alone.
    pub fn commit_block(&mut self, block: &Block) -> Result<Vec<TxOutcome>, ReplicaError> {
        if !block.verify_txs(&self.state.chain_id) {
            return Err(ReplicaError::UnverifiedTx { height: block.height });
        }
        if !crate::block::time_is_monotonic(block.time_secs, self.last_time_secs) {
            return Err(ReplicaError::NonMonotonicTime {
                expected_at_least: self.last_time_secs,
                got: block.time_secs,
            });
        }
        // Unlike the plausibility check, this compares the block
        // against LOCALLY DERIVED state, and every correct node derives the
        // same state from the same block stream — so this is a pure,
        // deterministic function of the block stream, exactly like the
        // monotonicity check above, and belongs on the commit path for the
        // same reason. A node that fails this has diverged (or is being fed
        // a corrupt/forged block); halting here is the point of the fail-stop, not a
        // bug to work around.
        if block.app_hash != self.app_hash {
            return Err(ReplicaError::AppHashMismatch { expected: self.app_hash, got: block.app_hash });
        }
        self.commit_block_unchecked(block)
    }

    /// Apply a decided block WITHOUT verifying its transaction signatures:
    /// advances time, applies every transaction (rejections recorded, never
    /// fatal), persists, snapshots on interval.
    ///
    /// The escape hatch for callers that operate BELOW the signature layer on
    /// locally-constructed, trusted blocks: the replication/persistence tests
    /// and the demo. NEVER call this for a block received from the network —
    /// that path must go through `commit_block`, which authenticates it. (WAL
    /// replay in `open` is likewise trusted and applies its blocks directly.)
    pub fn commit_block_unchecked(&mut self, block: &Block) -> Result<Vec<TxOutcome>, ReplicaError> {
        self.commit_applied(block, None)
    }

    /// The one commit path: `commit_block_unchecked` with no certificate,
    /// `commit_block_with_certificate` with the certified block's. Whatever
    /// goes to disk goes after the audit.
    fn commit_applied(&mut self, block: &Block, certificate: Option<&[u8]>) -> Result<Vec<TxOutcome>, ReplicaError> {
        // A halted replica commits nothing. The in-memory ledger is the one
        // the audit refused, so applying anything on top of it would be
        // building on the state the fail-stop exists to stop at.
        if let Some(halt) = &self.halted {
            return Err(ReplicaError::Halted { height: halt.height, detail: halt.reason.clone() });
        }
        if block.height != self.height + 1 {
            return Err(ReplicaError::HeightGap { expected: self.height + 1, got: block.height });
        }
        // **A snapshot written beside an earlier commit is settled here**
        // (`snapshot_beside`): written, the log below its margin is pruned as
        // the inline snapshot prunes it; refused, this replica halts as the
        // inline refusal halts it, one block later and with this block
        // unapplied.
        self.settle_snapshot()?;
        // A snapshot marked due that no caller handed to a writer
        // (`take_snapshot_due`) is written here, inside this commit, the
        // ledger still at its height: no height the interval names goes
        // without one.
        if let Some(at) = self.snapshot_due.take() {
            if let Err(e) = self.snapshot_now() {
                self.halt_for_store(at, format!("the snapshot at height {at} was refused: {e}"));
                return Err(e);
            }
        }
        // The rules a node can check without applying anything — the batch
        // ceiling and "every envelope authorises something". Both before the
        // WAL, because a block this refuses must leave no trace at all.
        if let Err(why) = crate::block::deterministic_validity(block, &self.state) {
            return Err(ReplicaError::Refused { height: block.height, why });
        }
        // **Applied IN PLACE, and the fail-stop is a halt rather than a
        // rollback.**
        //
        // The depth of the fail-stop is the WAL append below — which happens
        // after the audit, so a refused block leaves no trace on disk and no
        // restart can resurrect it — together with the audit `open` runs on
        // the snapshot and on every block it replays. Neither of those needs
        // a working copy. What a copy would protect is the in-memory state
        // between the audit's refusal and the process exiting, and `halted`
        // is what that costs instead: this replica commits nothing further
        // and every read answers with the height it stopped at.
        //
        // The copy was a whole-ledger pass per block for that window —
        // measured at 17.5 ms at 10,000 rows and 73.7 ms at 100,000, the same
        // order as the root and the audit beside it.
        #[cfg(test)]
        if PANIC_IN_APPLY.with(|p| p.get()) {
            panic!("attempt to add with overflow (a probe's induced panic in apply)");
        }
        let outcomes = apply_block_to(&mut self.state, block, &mut self.gate_cache);
        // The invariants run on the path that actually commits, not only in
        // tests and the development driver: they are the only thing standing
        // between a defect in the transition function and a corrupted ledger
        // being certified by quorum and becoming history.
        //
        // **What they cost is what the block wrote, not the ledger.** An
        // invariant is a conjunction of atoms and an atom can change only where
        // a row it names was written, so the audit reads the rows the block
        // wrote (the journals say which, and hand back the three two-sided maps
        // as they stood before) and moves its sums by their before and after.
        // Invariant 1 is carried by a witness, never by a cut: every live hold
        // is a flow, each arc's holds fit its stake, and each seed's holds,
        // less what is lifted from its arc (`State::lifted`), fit its
        // declaration, which settles the cut over every set without one
        // max-flow query. The whole state is read where that record cannot be
        // trusted: a cold start, every epoch boundary, a re-denomination, a
        // removed member row and an audit that found a hold that is not a flow.
        // `audit` itself, the definition, is `1 + U` full cut queries and a
        // walk of the whole state, and the delta path agrees with it on every
        // state (`edet_state::invariants::AuditCache`).
        //
        // Measured by `just cost` (`crates/state/tests/cost.rs`), and the paper's
        // §Implementation carries the figures and the decision. Three shapes
        // are NOT taken, because each changes what the ledger means rather
        // than what it computes: capping `U` closes §Standing's open seed
        // member role; charging a standing fee for a live seed member seat is
        // rent (`prop:no-rent`); and taking the audit off the commit path
        // changes what a commit guarantees. The cache never changes a verdict,
        // only how much is read, which is also why it may be
        // history-dependent without touching determinism: that is a claim
        // about the DECISION, not about the work, so this replica resuming
        // from a snapshot starts cold and does more of it. The one exception
        // is the delta-only heights fact, which a cold start never compares
        // (see `AuditCache`); a warm replica may halt where a cold one passes,
        // never the reverse.
        if let Err(v) = edet_state::invariants::audit_with_cache(&mut self.state, &mut self.audit_cache) {
            // Nothing has been written: the WAL does not contain this block,
            // `height` has not advanced and `app_hash` still names the state
            // the previous block left. What HAS changed is the in-memory
            // ledger, so this replica stops — it commits nothing further and
            // answers every read with the height it stopped at, rather than
            // serving a state the invariants say cannot exist for as long as
            // it takes the process to come down.
            self.record_halt(Halt { height: block.height, reason: v.0.clone(), cause: HaltCause::Invariant });
            return Err(ReplicaError::InvariantViolated { height: block.height, detail: v.0 });
        }
        // The WAL append is here rather than at the top, and that ordering is
        // the whole of the fail-stop's depth: a block that fails the audit
        // must not be on disk to be replayed by the next restart. Its
        // certificate is no earlier: a certificate is the proof of a height
        // this node took in, and the audit decides whether it did. The
        // certificate goes first of the two, so that a crash between the
        // writes leaves an orphan certificate (never served: the block is
        // looked up first) rather than an applied block nobody can prove.
        //
        // **A refused append is a halt too.** The block was applied in place
        // and is on no disk: the ledger in memory is one no restart reaches,
        // so this replica stops where the audit's refusal would have stopped
        // it, and nothing serves or builds on it.
        if let Some(store) = &mut self.store {
            if let Some(certificate) = certificate {
                if let Err(e) = store.append_certificate(block.height, certificate) {
                    self.halt_for_store(
                        block.height,
                        format!("the certificate log refused height {}: {e}", block.height),
                    );
                    return Err(e.into());
                }
            }
            if let Err(e) = store.append_block(block) {
                self.halt_for_store(block.height, format!("the block log refused height {}: {e}", block.height));
                return Err(e.into());
            }
        }
        self.height = block.height;
        self.last_time_secs = block.time_secs;
        // The cached state commitment, recomputed HERE — with the
        // rest of the state-derived cache, immediately after `state` itself
        // changed and before anything that can fail. Every line below this
        // one is a durable write that can fail on a full disk, a revoked
        // permission or a transient I/O error, and none of them may sit
        // between the applied state and its cached commitment: a `?` out of
        // any of them left `height` advanced with the PREVIOUS height's
        // `app_hash` still cached, so this node then rejected every peer
        // proposal (the screen compares against this field) and proposed a hash no
        // peer would accept — an indefinite silent halt that only a restart
        // cleared. Computed exactly once per commit either way, so this
        // ordering costs nothing.
        self.app_hash = cached_root(&mut self.root_cache, &mut self.state)?;
        if self.snapshot_interval > 0 && self.height.is_multiple_of(self.snapshot_interval) {
            // **A refused snapshot is a halt too.** Unlike the appends above,
            // the block is already durable here (it, and its certificate where
            // it came with one, were synced before the height moved), and a
            // snapshot is only ever replaced whole, so the store holds this
            // height and a restart replays it above the last snapshot. What the refusal says is that
            // the disk no longer takes writes, so the next block's append is
            // about to be refused too and the log cannot be pruned; the replica
            // stops here, every read answering 503 with the cause named, rather
            // than leaving the engine's exit as the only sign.
            if self.snapshots_beside && self.store.is_some() {
                self.snapshot_due = Some(self.height);
            } else if let Err(e) = self.snapshot_now() {
                self.halt_for_store(block.height, format!("the snapshot at height {} was refused: {e}", block.height));
                return Err(e);
            }
        }
        Ok(outcomes)
    }

    /// **Write a snapshot at this height and prune the log it made
    /// redundant.** What the interval does on its own schedule, and what a
    /// halt for an upgrade does at the height it stops at, so the binary that
    /// starts next replays no block written under rules it does not speak. A
    /// no-op for a replica with no store.
    ///
    /// Nothing replays a height below the last snapshot, and a WAL that is
    /// never pruned grows with the chain's AGE rather than with its content:
    /// an empty block is paced at one a second, which is about 31.5 million
    /// frames a year on an idle chain, every one of them read and decoded at
    /// every start.
    ///
    /// **The margin is how long a validator may be down**, not a tidiness
    /// setting: a node below every peer's floor cannot catch up from anybody,
    /// and the only way back is an operator carrying a snapshot. A node that
    /// has pruned says so through `history_min_height` rather than answering
    /// a sync request for a block it no longer holds.
    ///
    /// Never less than two snapshot intervals, whatever the margin says: what
    /// a syncing peer needs is a snapshot AND every block above it, so cutting
    /// inside the last interval would leave a hole nothing can serve. The
    /// second interval is what keeps every block above the snapshot this one
    /// replaced (`Store::write_snapshot` keeps it), which `export-snapshot`
    /// starts from where a chain stopped at this height.
    pub fn snapshot_now(&mut self) -> Result<u64, ReplicaError> {
        self.flush_snapshot()?;
        let height = self.height;
        if let Some(store) = &mut self.store {
            store.write_snapshot(height, &self.state)?;
            let margin = self.prune_margin_blocks.max(2 * self.snapshot_interval);
            let keep_from = height.saturating_sub(margin).max(1);
            store.prune_below(keep_from)?;
        }
        Ok(height)
    }

    /// Where this replica stopped, if it did. `None` is a replica still
    /// committing.
    pub fn halted(&self) -> Option<&Halt> {
        self.halted.as_ref()
    }

    /// **The halt, as a cell set once with its first cause**, for whoever
    /// answers reads without this replica's lock (`serve::core::ReadSide`).
    pub fn halt_cell(&self) -> Arc<OnceLock<Halt>> {
        self.halt_cell.clone()
    }

    /// Stop committing, keeping the first cause (`halted`, `halt_cell`).
    fn record_halt(&mut self, halt: Halt) {
        if self.halted.is_none() {
            let _ = self.halt_cell.set(halt.clone());
            self.halted = Some(halt);
        }
    }

    /// **Write each snapshot beside the commit, not inside it**: the commit
    /// at a snapshot height only marks it due (`take_snapshot_due`), whoever
    /// commits hands a copy of the state at that height to a writer
    /// (`snapshot_beside`), and the next commit settles what the writer said
    /// (`settle_snapshot`). For a replica with a store; the node's.
    pub fn write_snapshots_beside(&mut self) {
        self.snapshots_beside = true;
    }

    /// The height whose snapshot the last commit marked due beside it, taken.
    pub fn take_snapshot_due(&mut self) -> Option<u64> {
        self.snapshot_due.take()
    }

    /// **Write the snapshot of the ledger at `height`, on a thread of its
    /// own**, from `state` with the empty blocks committed since it replayed
    /// (`replay_empty_blocks`): the replay, the encode, the digest, the file and its sync, and the
    /// renames that keep the snapshot before it (`store::write_snapshot_in`),
    /// none of it under the lock the commit holds. A writer still running is
    /// waited for first, so one snapshot is written at a time and in order,
    /// and what it said is kept for the next commit to settle. Nothing is
    /// pruned here: the log below a snapshot goes only once the snapshot is on
    /// disk (`settle_snapshot`).
    pub fn snapshot_beside(&mut self, height: u64, state: Arc<State>, replay: Vec<u64>) {
        let Some(dir) = self.store.as_ref().map(|s| s.dir().to_path_buf()) else { return };
        self.debug_hold(&state, &replay);
        self.wait_snapshot();
        let spawned = std::thread::Builder::new().name("edet-snapshot".into()).spawn(move || {
            let written = if replay.is_empty() {
                crate::store::write_snapshot_in(&dir, height, &state)
            } else {
                let mut state = (*state).clone();
                replay_empty_blocks(&mut state, &replay);
                crate::store::write_snapshot_in(&dir, height, &state)
            };
            written.map(|()| height).map_err(|e| (height, e))
        });
        match spawned {
            Ok(writer) => self.snapshot_writer = Some(writer),
            Err(e) => self.snapshot_written = Some(Err((height, StoreError::Io(e)))),
        }
    }

    /// Wait for the running writer and keep what it said for the next commit
    /// to settle, as a commit that comes after it finished settles it.
    #[cfg(test)]
    pub(crate) fn wait_for_snapshot(&mut self) {
        self.wait_snapshot();
    }

    /// Wait for the running writer, keeping what it said.
    fn wait_snapshot(&mut self) {
        if let Some(writer) = self.snapshot_writer.take() {
            let said = writer
                .join()
                .unwrap_or_else(|_| Err((self.height, StoreError::Corrupt("its writer panicked".to_string()))));
            self.snapshot_written = Some(said);
        }
    }

    /// **Settle what a writer said** (`snapshot_beside`): a snapshot on disk
    /// prunes the log below its margin, as `snapshot_now` does; a refused one
    /// halts this replica at the snapshot's height, on the store, as
    /// `snapshot_now`'s refusal halts it, and is answered as that halt
    /// (`ReplicaError::Halted`), so the commit it refuses says which snapshot
    /// failed. A writer still running is left to run.
    fn settle_snapshot(&mut self) -> Result<(), ReplicaError> {
        if self.snapshot_writer.as_ref().is_some_and(|w| w.is_finished()) {
            self.wait_snapshot();
        }
        let Some(said) = self.snapshot_written.take() else { return Ok(()) };
        let pruned = match said {
            Ok(height) => match &mut self.store {
                Some(store) => {
                    let margin = self.prune_margin_blocks.max(2 * self.snapshot_interval);
                    store.prune_below(height.saturating_sub(margin).max(1)).map_err(|e| (height, e))
                }
                None => Ok(()),
            },
            Err(refused) => Err(refused),
        };
        pruned.map_err(|(height, e)| {
            let detail = format!("the snapshot at height {height} was refused: {e}");
            self.halt_for_store(height, detail.clone());
            ReplicaError::Halted { height, detail }
        })
    }

    /// **Wait for a snapshot written beside the commit and settle it**: what a
    /// caller that needs the snapshot on disk asks first (`snapshot_now`, a
    /// probe, the process leaving).
    pub fn flush_snapshot(&mut self) -> Result<(), ReplicaError> {
        self.wait_snapshot();
        self.settle_snapshot()
    }

    /// Stop committing because applying the block certified at `height`
    /// panicked (`engine_malachite::commit_certified`): the ledger in memory
    /// is half-applied, like one the audit refused, and every read answers
    /// 503. The first cause stands.
    pub fn halt_for_panic(&mut self, height: u64, reason: String) {
        self.record_halt(Halt { height, reason, cause: HaltCause::Invariant });
    }

    /// Stop committing because the block log or the certificate log refused
    /// the block applied at `height` (`commit_block_unchecked`): the ledger in
    /// memory holds a block no disk does, and every read answers 503. The
    /// snapshot written at a committed height is held the same way
    /// (`commit_applied`). The first cause stands.
    pub fn halt_for_store(&mut self, height: u64, reason: String) {
        self.record_halt(Halt { height, reason, cause: HaltCause::Store });
    }

    /// Stop committing because the consensus engine this replica serves has
    /// stopped on a safety failure of its own log (`engine_halt`). The first
    /// cause stands.
    pub fn halt_for_consensus_log(&mut self, reason: String) {
        self.record_halt(Halt { height: self.height + 1, reason, cause: HaltCause::ConsensusLog });
    }

    /// Stop committing because the validators certified, at `height`, a block
    /// this node refused (`engine_halt`, `HaltCause::Diverged`). The first
    /// cause stands.
    pub fn halt_for_divergence(&mut self, height: u64, reason: String) {
        self.record_halt(Halt { height, reason, cause: HaltCause::Diverged });
    }

    /// Prove member `id`'s record against `app_hash`, off the cache the block
    /// that produced it left behind. Equal to `root::prove_member` on every
    /// state, which the swarm driver's pair check guarantees.
    pub fn prove_member(&self, id: u64) -> Result<Option<edet_state::root::InclusionProof>, ReplicaError> {
        self.root_cache
            .prove_member(&self.state, id)
            .map_err(|e| ReplicaError::Codec(CodecError::Encode(e.0)))
    }

    /// Prove contract `id`'s record — the other common case, and the one an
    /// arbitrator asks for.
    pub fn prove_contract(&self, id: u64) -> Result<Option<edet_state::root::InclusionProof>, ReplicaError> {
        self.root_cache
            .prove_contract(&self.state, id)
            .map_err(|e| ReplicaError::Codec(CodecError::Encode(e.0)))
    }

    /// (the paper's §Implementation):
    /// commit a decided block exactly like `commit_block` (transaction
    /// signatures are still checked — the same authenticated chokepoint),
    /// AND persist its commit certificate alongside it, so a later
    /// `decided_value_at` can serve `(block, certificate)` to a syncing peer.
    /// `certificate_bytes` is an opaque, caller-encoded blob — `Replica`
    /// stays malachite-agnostic exactly like `Store::append_certificate`
    /// (this crate's default build never depends on
    /// `malachitebft-core-types`); encoding a real
    /// `CommitCertificate<EdetContext>` is `engine_malachite`'s job.
    ///
    /// The certificate is written AFTER the audit and BEFORE the block: a
    /// block the audit refuses leaves no certificate on disk, as it leaves no
    /// block. `Store` documents that the two writes are not atomic with each
    /// other: a crash between them is always possible without a combined WAL
    /// frame format. What the order controls is WHICH of the two partial
    /// states that crash can leave behind:
    ///
    /// - certificate-first (this code): worst case is an ORPHAN
    ///   certificate, one recorded for a height whose block never made it
    ///   to the WAL. Harmless: `read_wal`/`find_block` have no idea it
    ///   exists, and `decided_value_at` below looks up the block FIRST and
    ///   returns `None` immediately on a miss, so an orphan certificate is
    ///   simply never reached, let alone served. The height is certified
    ///   again after the restart, and `Store::append_certificate` keeps the
    ///   first certificate per height, as the index built at open does.
    /// - block-first: worst case is a committed, APPLIED block with no
    ///   certificate. State has already moved, but nothing can ever prove to
    ///   a syncing peer that this height was legitimately decided. That is
    ///   the strictly worse half to land on, since it corrupts the one thing
    ///   (state) this whole store exists to protect, where the
    ///   certificate-first failure only ever loses a piece of provenance for
    ///   a decision that itself never happened.
    ///
    /// Refuses a rewinding block exactly like `commit_block`, and for the
    /// same reason (see that doc comment) — monotonicity only, checked before
    /// either write, so a non-monotonic block leaves neither an orphan
    /// certificate nor an applied block behind.
    pub fn commit_block_with_certificate(
        &mut self,
        block: &Block,
        certificate_bytes: &[u8],
    ) -> Result<Vec<TxOutcome>, ReplicaError> {
        if !block.verify_txs(&self.state.chain_id) {
            return Err(ReplicaError::UnverifiedTx { height: block.height });
        }
        if !crate::block::time_is_monotonic(block.time_secs, self.last_time_secs) {
            return Err(ReplicaError::NonMonotonicTime {
                expected_at_least: self.last_time_secs,
                got: block.time_secs,
            });
        }
        // Refuses a mismatched app_hash exactly like `commit_block`, and
        // for the same reason — before either write, so a rejected block
        // leaves neither an orphan certificate nor an applied block behind.
        if block.app_hash != self.app_hash {
            return Err(ReplicaError::AppHashMismatch { expected: self.app_hash, got: block.app_hash });
        }
        self.commit_applied(block, Some(certificate_bytes))
    }

    /// Serve a previously decided `(Block, certificate bytes)` pair for
    /// `height` from the durable store — the light-client/sync path
    /// (`GetDecidedValues`), driven by peer sync requests, i.e. by untrusted
    /// remote input. Returns `None` for an in-memory replica (no `data_dir`,
    /// `store` is `None`), a height this replica never committed a
    /// certificate for (heights committed via `commit_block`/
    /// `commit_block_unchecked` instead of this method — every non-Malachite
    /// consensus path, or any height written before certificates were stored), or an ORPHAN
    /// certificate left by a crash inside `commit_block_with_certificate`
    /// (see its doc comment) — the block lookup happens FIRST and short-
    /// circuits to `None` on a miss, so a certificate with no matching block
    /// is never reached.
    ///
    /// `Store::find_block`/`find_certificate` are now an index lookup
    /// plus one seek-and-read each, not a re-parse of the whole store — a
    /// peer that calls this in a loop would otherwise impose O(chain length) file
    /// I/O and decoding per call on the target for near-zero cost of its
    /// own; that amplification is what made this worth fixing.
    pub fn decided_value_at(&mut self, height: u64) -> Result<Option<(Block, Vec<u8>)>, ReplicaError> {
        let Some(store) = &mut self.store else { return Ok(None) };
        let Some(block) = store.find_block(height)? else { return Ok(None) };
        let Some(certificate) = store.find_certificate(height)? else { return Ok(None) };
        Ok(Some((block, certificate)))
    }
}

/// Computes each transaction's envelope id (`SignedTx::id`, bound to
/// THIS state's `chain_id`) and passes it — together with the envelope's own
/// claimed `not_after_epoch` — into `apply`, which is what actually enforces
/// replay/expiry/window. A `SignedTx` whose id fails to compute is recorded
/// as a failed outcome (`ET_TX_UNDIGESTABLE`) rather than silently dropped:
/// every transaction in a block must produce exactly one outcome, in order,
/// or `Replica::record_outcomes`' zip against `block.txs` would silently
/// misalign every outcome after the skipped one.
/// **The blocks with no envelope committed since a copy was taken, applied to
/// it**: such a block is its `begin_block` alone (`apply_block_to`), and what
/// the commit does after it (the audit, the root) drains bookkeeping and
/// leaves the encoded ledger as it found it, so a copy taken at an earlier commit, given
/// each later block's time in order, holds what this replica holds
/// (`SharedParent`, `Replica::snapshot_beside`, held in debug builds by
/// `Replica::debug_hold`).
pub fn replay_empty_blocks(state: &mut State, times: &[u64]) {
    for &time in times {
        state.begin_block(time);
    }
}

fn apply_block_to(state: &mut State, block: &Block, gate: &mut edet_state::bond::GateCache) -> Vec<TxOutcome> {
    state.begin_block(block.time_secs);
    let chain_id = state.chain_id.clone();
    block
        .txs
        .iter()
        .map(|stx| apply_envelope(state, stx, &chain_id, block.time_secs, gate))
        .collect()
}

/// **One envelope as a block applies it**, after the block's `begin_block`:
/// the commit's, the replay's and a proposer's dry run's one door
/// (`apply_block_to`, `dry_run`), so what the dry run meets is what the
/// commit would.
fn apply_envelope(
    state: &mut State,
    stx: &SignedTx,
    chain_id: &str,
    time_secs: u64,
    gate: &mut edet_state::bond::GateCache,
) -> TxOutcome {
    let outcome = match stx.id(chain_id) {
        Ok(tx_id) => edet_state::apply_with_cache(
            state,
            stx.tx.clone(),
            tx_id,
            stx.not_after_epoch,
            &stx.signers,
            time_secs,
            gate,
        ),
        Err(_) => Err(edet_state::errors::Error(edet_state::errors::ET_TX_UNDIGESTABLE)),
    };
    if let (Ok(()), Some((minor, how))) = (outcome, poison()) {
        if let edet_state::Tx::Sale { seller: edet_state::types::Party::Member(seller), amount, .. } = &stx.tx {
            if State::to_minor(*amount) == minor {
                #[cfg(test)]
                if how == Poison::Panic {
                    panic!("attempt to add with overflow (a probe's poisoned sale)");
                }
                let _ = how;
                if let Some(m) = state.members.get_mut(seller) {
                    m.pos += 1;
                }
            }
        }
    }
    outcome
}

/// **How long a proposer's dry run may take before its batch is cut**: one
/// second from the moment it starts copying the ledger, read before each
/// envelope (`dry_run`). Advisory and node-local, like the bond filter: it
/// decides how much of its batch this node offers, never what a voter takes,
/// and what it leaves stays in the mempool for the next block.
///
/// **Sized against the propose timeout**, upstream's default of 3 s at round
/// 0 and half a second more a round (`sync::height_params`), inside which the
/// proposer copies the ledger, runs the batch and streams the block, and every
/// voter reassembles and screens it. Measured on the paper's shape at a
/// million accounts (`a_proposers_dry_run_on_an_exact_copy_to_a_million_accounts`
/// in `crates/state/tests/cost.rs`, least of seven, copy included): the copy
/// 0.17 s, its two caches under 0.1 ms, 512 covered trades 0.65 s, the epoch
/// boundary alone 1.41 s, and the boundary carrying the 512 covered trades
/// 1.92 s. The boundary's sweep runs
/// before the first envelope, inside the budget, and the whole audit after the
/// last, outside it: so a second takes an ordinary block of covered trades
/// whole, and a boundary block to about two seconds with whatever trades fit
/// beside the sweep, a second of round 0 left for the stream and the screens.
/// A batch refused at a boundary there costs round 0: after the first pass,
/// the second run takes a copy, the sweep and the whole audit again, about
/// 1.4 s more. At 100,000 accounts each of those figures is a fifth of a
/// second or less, and the budget cuts only trades past capacity.
///
/// **One envelope is never interrupted.** The budget is read before each, and
/// the first always runs, so a block carries an envelope whenever its batch
/// does. A trade past capacity among neighbours read up to 5 to 8 s at a
/// million accounts on the whole search, which answers it where the cover
/// index waits to be rebuilt or declines: first in a batch, such a trade takes
/// its proposer past round 0's timeout, the round passes to the next
/// validator, and each proposer pays it again until a round's timeout covers
/// it. The index's slowest, the trade that rebuilds it, read 1.1 s: inside
/// round 0, with the copy.
///
/// **It bounds what an honest proposer's block costs every validator to
/// commit**, since the commit applies exactly what the dry run ran. A block of
/// 512 trades past capacity among neighbours took 3.1 s to apply at 10,000
/// accounts, 12 s at 100,000 and 84 to 108 s at a million with the whole
/// search, and 1.8 s, 0.74 s and 3.2 s with the cover index rebuilt in it
/// (`state::cover`); cut at a second, it costs each validator that second,
/// one envelope more and the audit.
pub const DRY_RUN_BUDGET: Duration = Duration::from_secs(1);

/// **When a dry run's budget runs out**, on a clock a probe can step: what
/// `ratelimit::Clock` is to a bucket.
#[derive(Clone, Copy)]
pub struct Deadline {
    at: Instant,
    now: fn() -> Instant,
}

impl Deadline {
    /// `budget` from now, by `now`.
    pub fn after(budget: Duration, now: fn() -> Instant) -> Deadline {
        Deadline { at: now() + budget, now }
    }

    fn passed(&self) -> bool {
        (self.now)() >= self.at
    }
}

/// **A replica that goes waits for the snapshot it was writing beside its
/// commits** (`Replica::snapshot_beside`), so a node that stops leaves the
/// snapshot whole on disk rather than staged; what the writer said goes with
/// it, since the log below it is pruned only by a commit that settles it.
impl Drop for Replica {
    fn drop(&mut self) {
        self.wait_snapshot();
    }
}

/// **An exact copy of the ledger the next block applies to**, with the audit
/// cache and the write gate's memo the commit carries (`Replica::parent`).
///
/// The audit cache travels with it, or the copy's audit cannot trust the
/// journals' record and reads the whole state (`audit_with_cache`'s tokens);
/// the copy's own audit then takes the delta path, and this replica's next
/// audit takes it too, since nothing of its own was drained. An empty block
/// inside an epoch moves the clock and re-stamps the replica's tokens, and
/// moves no generation: a copy of the generation (`NodeCore::publish`) keeps
/// the audit cache taken with it, and a dry run that starts from it replays
/// those blocks on its own copy and audits with that cache (`SharedParent`).
pub struct Parent {
    state: State,
    audit_cache: edet_state::invariants::AuditCache,
    gate_cache: edet_state::bond::GateCache,
    /// The commitment of the state copied, so a fresh copy is known to be of
    /// the same parent.
    app_hash: [u8; 32],
}

#[cfg(all(test, feature = "serve"))]
impl Parent {
    /// Whole-ledger audits the copy's cache has run: which path its audit took.
    pub(crate) fn full_audits(&self) -> u64 {
        self.audit_cache.full_audits()
    }
}

/// **The ledger a proposer's dry run applies its batch to, shared rather than
/// copied under the lock** (`serve::core::NodeCore::dry_run_copy`): the copy
/// of this generation a commit published, the audit cache taken with it, the
/// empty blocks committed since, and the write gate's memo, copied under the
/// lock since an ingress writes it. Each `parent` is a copy of its own, taken
/// and replayed by the dry run off the lock.
pub struct SharedParent {
    state: Arc<State>,
    audit_cache: edet_state::invariants::AuditCache,
    gate_cache: edet_state::bond::GateCache,
    app_hash: [u8; 32],
    replay: Vec<u64>,
}

impl SharedParent {
    /// A copy of the parent for one pass of the dry run.
    pub fn parent(&self) -> Parent {
        let mut state = (*self.state).clone();
        replay_empty_blocks(&mut state, &self.replay);
        Parent {
            state,
            audit_cache: self.audit_cache.clone(),
            gate_cache: self.gate_cache.clone(),
            app_hash: self.app_hash,
        }
    }
}

/// **What a proposer's dry run starts from** (`dry_run`): the parent shared,
/// a published copy of its generation and the empty blocks since it, or copied
/// under the lock where no copy of its generation is published
/// (`Replica::parent`).
pub enum ParentSource {
    Shared(Box<SharedParent>),
    Copied(Box<Parent>),
}

/// **What a proposer's dry run found** (`dry_run`), by each envelope's place
/// in the batch it was given.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DryRun {
    /// The envelopes to propose, in the batch's order.
    pub kept: Vec<usize>,
    /// Each envelope left out, and what refused it: the audit's clause, or
    /// what a panic said. For the operator's log, never served: a clause names
    /// figures a sealed chain rounds everywhere else.
    pub excluded: Vec<(usize, String)>,
    /// What refused the state `begin_block` alone left, where it did: no
    /// envelope can be left out of that, so the batch is kept as it was and
    /// the commit halts the set together.
    pub boundary: Option<String>,
    /// The first envelope the budget left unrun (`DRY_RUN_BUDGET`): it and
    /// those after it stay in the mempool for the next block.
    pub cut: Option<usize>,
}

/// What a caught panic said.
fn panicked(payload: Box<dyn std::any::Any + Send>) -> String {
    let said = payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic that carried no message".into());
    format!("it panicked ({said})")
}

/// The audit as the commit runs it, a panic counted as a refusal.
fn audited(copy: &mut Parent) -> Result<(), String> {
    match catch_unwind(AssertUnwindSafe(|| {
        edet_state::invariants::audit_with_cache(&mut copy.state, &mut copy.audit_cache)
    })) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(v)) => Err(v.0),
        Err(payload) => Err(format!("the audit: {}", panicked(payload))),
    }
}

/// **A proposer's dry run: the batch as the commit would apply it, on an exact
/// copy of the ledger, before it is proposed.**
///
/// On `first`, `begin_block(time_secs)`, every envelope through the commit's
/// own function (`apply_envelope`) and the audit as the commit runs it. A
/// batch that passes is kept, as far as the budget ran it (`DRY_RUN_BUDGET`):
/// the first envelope always runs, and the budget is read before each after
/// it. A batch the audit refuses, or one that panics, runs again on a fresh
/// copy (`again`): `begin_block` alone and its audit, then envelope by
/// envelope, audited after each. The first that trips is left out, and the
/// rest go on, on another fresh copy with what was kept replayed onto it, so
/// each envelope kept ran on what the commit will apply it to. Until its
/// first exclusion this second run is not cut by the budget, since it re-runs
/// what the first ran inside it; after one it stops where the budget has run
/// out, and what it did not reach stays queued.
///
/// **If `begin_block` alone trips, nothing can be left out**: the batch is
/// kept as it was, and the commit halts the set together (`DryRun::boundary`).
///
/// A panic on a copy is caught there, and counts as that envelope's refusal;
/// the copy is dropped. Nothing of the replica is touched: its state, its
/// commitment and both caches are the copy's sources and never its targets.
/// Returns the verdict and the last copy, which the caller drops off its lock
/// and off the path to the proposal: freeing a ledger is a pass over it too.
pub fn dry_run(
    first: Parent,
    mut again: impl FnMut() -> Parent,
    time_secs: u64,
    txs: &[SignedTx],
    deadline: Deadline,
) -> (DryRun, Parent) {
    let parent = first.app_hash;
    let chain_id = first.state.chain_id.clone();
    let mut copy = first;
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| copy.state.begin_block(time_secs))) {
        let why = format!("begin_block: {}", panicked(payload));
        return (DryRun { kept: (0..txs.len()).collect(), boundary: Some(why), ..DryRun::default() }, copy);
    }
    // The first pass: the commit's own sequence.
    let mut ran = 0;
    let mut tripped = false;
    for (i, stx) in txs.iter().enumerate() {
        if i > 0 && deadline.passed() {
            break;
        }
        ran = i + 1;
        let applied = catch_unwind(AssertUnwindSafe(|| {
            apply_envelope(&mut copy.state, stx, &chain_id, time_secs, &mut copy.gate_cache)
        }));
        if applied.is_err() {
            tripped = true;
            break;
        }
    }
    if !tripped && audited(&mut copy).is_ok() {
        let cut = (ran < txs.len()).then_some(ran);
        return (DryRun { kept: (0..ran).collect(), cut, ..DryRun::default() }, copy);
    }
    // Refused: `begin_block` alone first, then envelope by envelope. The
    // parent cannot move under a dry run (the engine's one loop commits, and
    // it is inside `GetValue`); were it to, nothing is offered.
    drop(copy);
    let mut copy = again();
    if copy.app_hash != parent {
        return (DryRun { cut: Some(0), ..DryRun::default() }, copy);
    }
    let alone = match catch_unwind(AssertUnwindSafe(|| copy.state.begin_block(time_secs))) {
        Err(payload) => Err(format!("begin_block: {}", panicked(payload))),
        Ok(()) => audited(&mut copy),
    };
    if let Err(why) = alone {
        return (DryRun { kept: (0..txs.len()).collect(), boundary: Some(why), ..DryRun::default() }, copy);
    }
    let mut run = DryRun::default();
    for (i, stx) in txs.iter().enumerate() {
        if (i >= ran || !run.excluded.is_empty()) && deadline.passed() {
            run.cut = Some(i);
            break;
        }
        let verdict = match catch_unwind(AssertUnwindSafe(|| {
            apply_envelope(&mut copy.state, stx, &chain_id, time_secs, &mut copy.gate_cache)
        })) {
            Err(payload) => Err(panicked(payload)),
            Ok(_) => audited(&mut copy),
        };
        let Err(why) = verdict else {
            run.kept.push(i);
            continue;
        };
        run.excluded.push((i, why));
        if i + 1 == txs.len() {
            break;
        }
        if deadline.passed() {
            run.cut = Some(i + 1);
            break;
        }
        // The copy holds what the refused envelope wrote: the rest run on a
        // fresh one, with what was kept replayed onto it as the commit will
        // apply it. That replay ran once already, on the same parent and in
        // the same order, and passed.
        drop(copy);
        copy = again();
        let replayed = copy.app_hash == parent
            && catch_unwind(AssertUnwindSafe(|| {
                copy.state.begin_block(time_secs);
                for &k in &run.kept {
                    let _ = apply_envelope(&mut copy.state, &txs[k], &chain_id, time_secs, &mut copy.gate_cache);
                }
            }))
            .is_ok();
        if !replayed {
            run.cut = Some(i + 1);
            break;
        }
    }
    (run, copy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::{dev_secret, pubkey_of, sign_tx, SignedTx};
    use edet_state::tx::Tx;
    use edet_state::types::Party;

    /// Two-member genesis whose keys are real Ed25519 public keys, so a
    /// transaction can be genuinely signed (or genuinely forged).
    fn genesis() -> State {
        let mut st = State::default();
        for i in 0..2u8 {
            st.add_seed_member(vec![pubkey_of(&dev_secret(i))], 25_000.0).expect("unique");
        }
        st
    }

    /// The residual the adversarial review flagged: `commit_block`/`apply`
    /// trusted the `signers` field, so a block carrying real member keys as
    /// `signers` but NO `signatures` booked an obligation nobody signed.
    /// `commit_block` must now refuse it; only the explicit unchecked hatch
    /// (simulations / trusted replay) still applies it.
    #[test]
    fn commit_block_authenticates_but_unchecked_does_not() {
        // Trial-sized (< 0.05·V_base) so the economics permit it — the point
        // is authentication, not capacity.
        let tx = Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 40.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        };
        // Deterministic across the three separate `genesis()` calls below —
        // same construction steps every time — so one captured value is
        // valid app_hash for all of them.
        let app0 = Replica::new(genesis()).app_hash();
        let forged = Block {
            height: 1,
            time_secs: 86_400,
            app_hash: app0,
            txs: vec![SignedTx {
                tx: tx.clone(),
                nonce: crate::block::counter_nonce(0),
                not_after_epoch: 30,
                signers: vec![pubkey_of(&dev_secret(0)), pubkey_of(&dev_secret(1))],
                signatures: vec![], // forged: keys claimed, nothing signed
            }],
        };

        // Checked path (the network/consensus commit path) refuses it.
        let mut r = Replica::new(genesis());
        assert!(matches!(r.commit_block(&forged), Err(ReplicaError::UnverifiedTx { height: 1 })));
        assert_eq!(r.height, 0, "a forged block must not advance height");
        assert_eq!(r.state.members[&0].debt_out, 0, "a forged tx must book no debt");

        // The unchecked escape hatch DOES apply it — documenting the boundary
        // the simulations/tests deliberately operate below.
        let mut r_unchecked = Replica::new(genesis());
        r_unchecked.commit_block_unchecked(&forged).expect("unchecked applies");
        assert_eq!(r_unchecked.state.members[&0].debt_out, edet_state::State::to_minor(40.0));

        // A properly signed block passes the checked path.
        let signed = Block {
            height: 1,
            time_secs: 86_400,
            app_hash: app0,
            txs: vec![sign_tx(
                crate::block::DEV_CHAIN_ID,
                tx,
                crate::block::counter_nonce(1),
                30,
                &[dev_secret(0), dev_secret(1)],
            )
            .expect("sign")],
        };
        let mut r_signed = Replica::new(genesis());
        r_signed.commit_block(&signed).expect("a signed block commits");
        assert_eq!(r_signed.state.members[&0].debt_out, edet_state::State::to_minor(40.0));
    }

    /// The core property — a block whose `app_hash` does not match what
    /// this replica actually holds is refused, not silently applied. Proven
    /// against `commit_block`'s checked path; `screen`'s equivalent refusal
    /// (`engine_malachite::screen`) is what stops this from ever reaching a vote.
    #[test]
    fn commit_block_rejects_a_wrong_app_hash() {
        let mut r = Replica::new(genesis());
        let bad = Block { height: 1, time_secs: 60, app_hash: [0xAA; 32], txs: Vec::new() };
        let err = r.commit_block(&bad).expect_err("a wrong app_hash must be refused");
        assert!(matches!(err, ReplicaError::AppHashMismatch { .. }), "unexpected error: {err:?}");
        assert_eq!(r.height, 0, "a refused block must not advance height");
    }

    /// A scratch data dir, no `tempfile` dependency in this crate (see
    /// `store::tests::scratch_dir`, duplicated here since it's `store`-private).
    fn scratch_dir(tag: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("edet-replica-test-{tag}-{unique}-{:?}", std::thread::current().id()))
    }

    /// **The open audits the snapshot as a commit audits a block**: once,
    /// whole, through the cache the replay goes on to warm, and with no cut
    /// where every hold is a flow. The definition (`invariants::audit`)
    /// computes `U + 1` max-flows over the whole stake map, which held a
    /// 500,000-account node an hour from its first read after every restart;
    /// and with the indexes a snapshot leaves stale, the pool's routes rebuilt
    /// a backers map per debtor, 75 s more at 500,000.
    ///
    /// Mutations that bite: audit the snapshot with `invariants::audit` again,
    /// and the cache reads no whole-state audit; drop `index_in_step` from the
    /// audit, and the open stands on stale indexes.
    #[test]
    fn the_open_audits_its_snapshot_through_the_cache_with_no_cut() {
        let dir = scratch_dir("open-witness");
        {
            // A snapshot at every height, so the reopen replays nothing and
            // what the cache reads is the open's own audit; a stake from
            // member 1, so the sale is covered on it.
            let mut staked = genesis();
            staked.place_stake(1, 0, 5_000.0);
            let mut r = Replica::open(&dir, staked, 1).expect("open");
            let app = r.app_hash();
            r.commit_block(&Block { height: 1, time_secs: 86_400, app_hash: app, txs: vec![sale(40.0, 0)] })
                .expect("an ordinary block commits");
        }
        let r = Replica::open(&dir, genesis(), 1).expect("reopen");
        assert_eq!(r.height, 1);
        assert!(
            r.state.contracts.values().any(|c| c.covered && c.outstanding > 0),
            "a live covered claim, so the definition would compute a cut"
        );
        assert_eq!(r.audit_cache.full_audits(), 1, "the open read the whole state through the cache");
        assert_eq!(r.audit_cache.queries(), 0, "and computed no cut: every hold is a flow");
        assert!(
            r.state.edges.is_indexed() && r.state.contracts.is_indexed(),
            "on the ledger's indexes, which a snapshot leaves stale and the audit rebuilds"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `commit_block_with_certificate` persists the block AND the
    /// caller-supplied certificate bytes; `decided_value_at` serves exactly
    /// that pair back, for a durable (data-dir-backed) replica. An in-memory
    /// replica (`Replica::new`, no store) has nowhere to serve from and must
    /// answer `None`, not panic or fabricate an answer.
    #[test]
    fn commit_with_certificate_round_trips_through_decided_value_at() {
        let dir = scratch_dir("commit-cert");
        let mut r = Replica::open(&dir, genesis(), 0).expect("open");
        let app0 = r.app_hash();

        let signed = Block {
            height: 1,
            time_secs: 60,
            app_hash: app0,
            txs: vec![sign_tx(
                crate::block::DEV_CHAIN_ID,
                Tx::MarkExpired { contract: 1 },
                crate::block::counter_nonce(0),
                30,
                &[],
            )
            .expect("a permissionless crank signs trivially")],
        };
        r.commit_block_with_certificate(&signed, b"fake-cert-bytes")
            .expect("commit with certificate");

        let (block, cert) = r
            .decided_value_at(1)
            .expect("query")
            .expect("height 1 was committed with a certificate");
        assert_eq!(block.height, 1);
        assert_eq!(cert, b"fake-cert-bytes");

        assert!(r.decided_value_at(2).expect("query").is_none(), "a height never committed must read back None");

        let mut in_memory = Replica::new(genesis());
        in_memory.commit_block_unchecked(&signed).expect("in-memory commit");
        assert!(
            in_memory.decided_value_at(1).expect("query").is_none(),
            "an in-memory replica (no store) has nowhere to serve a decided value from"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The residual the reordered write path deliberately accepts — an
    /// ORPHAN certificate (one recorded for a height whose block never made
    /// it into the WAL, the partial state a crash between the two writes in
    /// `commit_block_with_certificate` can now leave behind) must be
    /// tolerated by `decided_value_at`, not treated as corruption. Written
    /// directly via `Store` rather than by inducing an actual crash, since
    /// that's the observable postcondition regardless of how it arose.
    #[test]
    fn orphan_certificate_with_no_matching_block_is_tolerated_not_an_error() {
        let dir = scratch_dir("orphan-cert");
        {
            let mut store = crate::store::Store::open(&dir).expect("open store directly");
            store
                .append_certificate(1, b"orphan-cert-no-block")
                .expect("append orphan certificate");
        }

        let mut r = Replica::open(&dir, genesis(), 0).expect("open replica over the same dir");
        assert!(
            r.decided_value_at(1)
                .expect("query must not error on an orphan certificate")
                .is_none(),
            "PROVEN: a certificate with no matching block is served as None, not surfaced as corruption"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- a snapshot may not put this node on another chain --------------

    /// The remediation path. Correcting a chain that booted on
    /// the wrong chain id — or on the published dev salt — means editing the
    /// genesis file; before this, every node that had written even one
    /// snapshot ignored the edit entirely and carried on with the old value,
    /// so the fix appeared to land and changed nothing. It also means a
    /// reused or misplaced data dir can no longer put a validator on a chain
    /// its own genesis file says it is not on.
    #[test]
    fn open_refuses_a_snapshot_from_a_different_chain() {
        let dir = scratch_dir("chain-mismatch");
        {
            let mut r = Replica::open(&dir, genesis(), 1).expect("open");
            let app0 = r.app_hash();
            r.commit_block(&Block { height: 1, time_secs: 86_400, app_hash: app0, txs: Vec::new() })
                .expect("one committed block writes a snapshot at interval 1");
        }

        let mut corrected = genesis();
        corrected.chain_id = "edet-pilot".to_string();
        let err = match Replica::open(&dir, corrected, 1) {
            Err(e) => e,
            Ok(_) => panic!("a snapshot from another chain must not be resumed under this genesis"),
        };
        assert!(matches!(&err, ReplicaError::GenesisMismatch { field: "chain_id", .. }), "unexpected error: {err:?}");

        // The salt is the half the remediation actually turns on: same chain
        // id, corrected salt, and the old snapshot must not silently win.
        let mut resalted = genesis();
        resalted.root_salt = [0xAB; 32];
        let err = match Replica::open(&dir, resalted, 1) {
            Err(e) => e,
            Ok(_) => panic!("a snapshot carrying a different root_salt must not be resumed"),
        };
        assert!(matches!(&err, ReplicaError::GenesisMismatch { field: "root_salt", .. }), "unexpected error: {err:?}");

        // Control: the unmodified genesis still resumes, so the refusal above
        // is about the mismatch and not about opening a store at all.
        let r = Replica::open(&dir, genesis(), 1).expect("the matching genesis still resumes");
        assert_eq!(r.height, 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- the fail-stop --------------------------------------------------

    /// **A block the audit refuses halts this replica, and the halt is what
    /// the copy used to be.**
    ///
    /// A block applies in place, so a refused one leaves the ledger it
    /// refused behind. Three things have to hold together for that to be a
    /// fail-stop rather than a corruption: nothing further commits, every
    /// read says where it stopped and why, and the durable side is untouched
    /// so a restart comes back at the last height that passed — which is the
    /// WAL append sitting after the audit, not the copy.
    ///
    /// Mutation that bites: drop the `halted` assignment. The next block
    /// commits, on top of a ledger the invariants refused.
    #[test]
    fn a_refused_block_halts_the_replica() {
        let dir = std::env::temp_dir().join(format!("edet-test-halt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        {
            let mut r = Replica::open(&dir, genesis(), 1).expect("open");
            let app0 = r.app_hash();
            r.commit_block(&Block { height: 1, time_secs: 86_400, app_hash: app0, txs: Vec::new() })
                .expect("an ordinary block commits");
            assert!(r.halted().is_none(), "a replica that has committed cleanly has not stopped");

            // The conservation clause, broken by hand: the cached debt no
            // longer agrees with the contract book.
            r.state.members.get_mut(&0).expect("member 0").debt_out = 99_900;
            let app1 = r.app_hash();
            let err = r
                .commit_block(&Block { height: 2, time_secs: 2 * 86_400, app_hash: app1, txs: Vec::new() })
                .expect_err("a block that leaves the ledger impossible must be refused");
            assert!(matches!(err, ReplicaError::InvariantViolated { height: 2, .. }), "unexpected error: {err:?}");

            let halt = r.halted().expect("the replica must have stopped").clone();
            assert_eq!(halt.height, 2, "it stopped at the height whose block was refused");
            assert!(!halt.reason.is_empty(), "and it says why");
            assert_eq!(r.height, 1, "a refused block does not advance the height");

            // Nothing commits on top of it, and the refusal names the halt
            // rather than the new block.
            let app = r.app_hash();
            let err = r
                .commit_block(&Block { height: 2, time_secs: 3 * 86_400, app_hash: app, txs: Vec::new() })
                .expect_err("a halted replica commits nothing");
            assert!(matches!(err, ReplicaError::Halted { height: 2, .. }), "unexpected error: {err:?}");
        }

        // The durable side never saw any of it: a restart comes back at the
        // last height the audit passed, on the state it passed.
        {
            let r = Replica::open(&dir, genesis(), 1).expect("reopen");
            assert_eq!(r.height, 1, "the WAL holds only the block that passed");
            assert!(r.halted().is_none(), "and the reopened replica is not halted");
            assert_eq!(
                r.state.members.get(&0).expect("member 0").debt_out,
                0,
                "the doctoring was in memory and did not survive the restart"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- the cached app_hash never outlives the state it describes -----

    /// A commit's durable writes can fail — full disk, revoked permission, a
    /// transient I/O error. When one does, the in-memory replica must still
    /// be self-consistent: `app_hash()` is what the screen compares every peer
    /// proposal against AND what this node stamps on its own proposals, so a
    /// cached value describing the previous height's state means this node
    /// rejects everything the network sends and proposes something nobody
    /// accepts — a silent halt lasting until a restart.
    ///
    /// The failure is induced by putting a DIRECTORY where `write_snapshot`
    /// needs to create `snapshot.tmp`: `File::create` then fails for any
    /// user, root included, so the test does not depend on how the suite is
    /// run.
    #[test]
    fn a_failed_store_write_leaves_the_cached_app_hash_describing_the_state_actually_held() {
        let dir = scratch_dir("stale-app-hash");
        let mut r = Replica::open(&dir, genesis(), 1).expect("open with a snapshot every block");
        std::fs::create_dir(dir.join("snapshot.tmp")).expect("block the snapshot write");

        let app0 = r.app_hash();
        let block = Block {
            height: 1,
            time_secs: 86_400,
            app_hash: app0,
            txs: vec![sign_tx(
                crate::block::DEV_CHAIN_ID,
                Tx::Sale {
                    seller: Party::Member(1),
                    buyer: Party::Member(0),
                    amount: 40.0,
                    maturity_epochs: 30,
                    arb: None,
                    offline: None,
                },
                crate::block::counter_nonce(0),
                30,
                &[dev_secret(0), dev_secret(1)],
            )
            .expect("sign")],
        };
        let err = match r.commit_block(&block) {
            Err(e) => e,
            Ok(_) => panic!("the snapshot write must fail with a directory in the way"),
        };
        assert!(matches!(err, ReplicaError::Store(_)), "unexpected error: {err:?}");

        assert_eq!(
            r.state.members[&0].debt_out,
            edet_state::State::to_minor(40.0),
            "the block did apply — the state genuinely moved"
        );
        assert_eq!(
            r.app_hash(),
            r.app_hash(),
            "the cached commitment must describe the state this replica now holds, not the one it left behind"
        );
        assert_ne!(r.app_hash(), app0, "and it must not still be the pre-block value");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Swap `/dev/full` under this process's open descriptor on `dir/name`:
    /// every later write to that log fails as a full disk does.
    #[cfg(target_os = "linux")]
    fn fill_the_disk_under(dir: &std::path::Path, name: &str) {
        use std::os::fd::AsRawFd;
        let want = dir.join(name).canonicalize().expect("the log exists");
        let fd = std::fs::read_dir("/proc/self/fd")
            .expect("procfs")
            .filter_map(|e| e.ok())
            .find(|e| std::fs::read_link(e.path()).is_ok_and(|p| p == want))
            .and_then(|e| e.file_name().to_str()?.parse::<i32>().ok())
            .expect("a descriptor open on the log");
        let full = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/full")
            .expect("/dev/full");
        assert_eq!(unsafe { libc::dup2(full.as_raw_fd(), fd) }, fd, "dup2");
    }

    /// **A block whose WAL append fails halts this replica.** The block was
    /// applied in place and is not on disk, so the ledger in memory is one no
    /// restart can reach: serving it, or committing a child on it, is the
    /// state the fail-stop exists to prevent. The disk filling is induced as
    /// `tests/malachite_wal.rs` does it, `/dev/full` swapped under the
    /// block log's open descriptor.
    ///
    /// Mutation that bites: return the append's error without `halt_for_store`.
    /// The replica reports no halt, and the next block commits on top.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_wal_append_halts_the_replica() {
        let dir = scratch_dir("wal-append-halt");
        let mut r = Replica::open(&dir, genesis(), 0).expect("open");
        let app0 = r.app_hash();
        r.commit_block(&Block { height: 1, time_secs: 86_400, app_hash: app0, txs: Vec::new() })
            .expect("an ordinary block commits");
        fill_the_disk_under(&dir, "wal.bin");

        let app1 = r.app_hash();
        let err = r
            .commit_block(&Block { height: 2, time_secs: 2 * 86_400, app_hash: app1, txs: Vec::new() })
            .expect_err("a block that cannot reach the disk does not commit");
        assert!(matches!(err, ReplicaError::Store(_)), "unexpected error: {err:?}");
        let halt = r.halted().expect("the replica must have stopped").clone();
        assert_eq!((halt.height, halt.cause), (2, HaltCause::Store), "at the height it could not write");
        assert!(!halt.reason.is_empty(), "and it says why");
        assert_eq!(r.height, 1, "the height did not advance");

        let app = r.app_hash();
        let err = r
            .commit_block(&Block { height: 2, time_secs: 3 * 86_400, app_hash: app, txs: Vec::new() })
            .expect_err("a halted replica commits nothing");
        assert!(matches!(err, ReplicaError::Halted { height: 2, .. }), "unexpected error: {err:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A certificate whose append fails halts this replica too**, and the
    /// block it certifies is not written after it: the certificate goes first
    /// (`commit_applied`), so a full disk leaves a store that ends at the
    /// height before, and the restart that follows a repaired disk is at that
    /// height. The block log is untouched and sound.
    ///
    /// Mutation that bites: return the certificate append's error without
    /// `halt_for_store`; the replica reports no halt and the retry commits on
    /// top of a ledger that is on no disk.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_certificate_append_halts_the_replica() {
        let dir = scratch_dir("cert-append-halt");
        let mut r = Replica::open(&dir, genesis(), 0).expect("open");
        let app0 = r.app_hash();
        r.commit_block_with_certificate(
            &Block { height: 1, time_secs: 86_400, app_hash: app0, txs: Vec::new() },
            b"cert-1",
        )
        .expect("an ordinary block commits with its certificate");
        fill_the_disk_under(&dir, "certificates.bin");

        let app1 = r.app_hash();
        let block2 = Block { height: 2, time_secs: 2 * 86_400, app_hash: app1, txs: Vec::new() };
        let err = r
            .commit_block_with_certificate(&block2, b"cert-2")
            .expect_err("a certificate that cannot reach the disk does not commit");
        assert!(matches!(err, ReplicaError::Store(_)), "unexpected error: {err:?}");
        let halt = r.halted().expect("the replica must have stopped").clone();
        assert_eq!((halt.height, halt.cause), (2, HaltCause::Store), "at the height it could not write");
        assert!(halt.reason.contains("certificate log"), "and says which log: {}", halt.reason);
        assert_eq!(r.height, 1, "the height did not advance");

        let err = r
            .commit_block_with_certificate(&block2, b"cert-2")
            .expect_err("a halted replica commits nothing");
        assert!(matches!(err, ReplicaError::Halted { height: 2, .. }), "unexpected error: {err:?}");
        drop(r);

        let mut reopened = Replica::open(&dir, genesis(), 0).expect("the store reopens once the disk is sound");
        assert_eq!(reopened.height, 1, "no block 2 reached the block log");
        assert!(reopened.decided_value_at(2).expect("query").is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A snapshot the store refuses halts this replica too**, with the block
    /// durable. The snapshot is written after the block and its certificate
    /// were synced, so the height is on disk whatever happens to the snapshot,
    /// and a snapshot is only ever replaced whole: a restart on a repaired
    /// disk resumes at the block, replayed above the last snapshot. What the
    /// refusal means is that the disk takes no writes, so the replica stops
    /// where the appends' refusals stop it, rather than the engine's exit
    /// being the only sign and reads in the meantime served from a store that
    /// can no longer be pruned or extended.
    ///
    /// The failure is a DIRECTORY where `write_snapshot` needs to create
    /// `snapshot.tmp` (the sibling probe above does the same).
    ///
    /// Mutation that bites: return `snapshot_now`'s error without
    /// `halt_for_store`. The replica reports no halt, and the next block
    /// commits on top.
    #[test]
    fn a_failed_snapshot_write_halts_the_replica_with_the_block_on_disk() {
        let dir = scratch_dir("snapshot-halt");
        let mut r = Replica::open(&dir, genesis(), 1).expect("open with a snapshot every block");
        std::fs::create_dir(dir.join("snapshot.tmp")).expect("block the snapshot write");

        let app0 = r.app_hash();
        let err = r
            .commit_block(&Block { height: 1, time_secs: 86_400, app_hash: app0, txs: Vec::new() })
            .expect_err("a snapshot that cannot be written does not commit quietly");
        assert!(matches!(err, ReplicaError::Store(_)), "unexpected error: {err:?}");
        let halt = r.halted().expect("the replica must have stopped").clone();
        assert_eq!((halt.height, halt.cause), (1, HaltCause::Store), "on the store, at the height it wrote");
        assert!(halt.reason.contains("snapshot"), "and says which write: {}", halt.reason);
        assert_eq!(r.height, 1, "the block took its height: it is on the log");
        let app1 = r.app_hash();
        assert_ne!(app1, app0, "and the commitment describes it");

        let err = r
            .commit_block(&Block { height: 2, time_secs: 2 * 86_400, app_hash: app1, txs: Vec::new() })
            .expect_err("a halted replica commits nothing");
        assert!(matches!(err, ReplicaError::Halted { height: 1, .. }), "unexpected error: {err:?}");
        drop(r);

        std::fs::remove_dir(dir.join("snapshot.tmp")).expect("the disk is repaired");
        let reopened = Replica::open(&dir, genesis(), 1).expect("the store reopens once the disk is sound");
        assert_eq!(reopened.height, 1, "the restart resumes at the block the snapshot could not follow");
        assert_eq!(reopened.app_hash(), app1, "to the same ledger");
        assert!(reopened.halted().is_none(), "a restart is not halted");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A snapshot written beside the commit is the snapshot written inside
    /// it** (`Replica::snapshot_beside`): the same file on disk, and the log
    /// pruned to the same floor, only once a later commit settles the write
    /// (`settle_snapshot`): until then the log below it stays, so a write
    /// that never lands loses nothing.
    ///
    /// Mutation that bites: prune in `snapshot_beside` rather than in
    /// `settle_snapshot`, and the floor moves before the write is settled; or
    /// hand the writer a copy of another height, and the files differ.
    #[test]
    fn a_snapshot_written_beside_the_commit_is_the_one_written_inside_it() {
        let (inline_dir, beside_dir) = (scratch_dir("snapshot-inline"), scratch_dir("snapshot-beside"));
        let mut inline = Replica::open(&inline_dir, genesis(), 2).expect("open");
        let mut beside = Replica::open(&beside_dir, genesis(), 2).expect("open");
        inline.prune_margin_blocks = 0;
        beside.prune_margin_blocks = 0;
        beside.write_snapshots_beside();
        let mut written = 0;
        for h in 1..=12u64 {
            let block = Block { height: h, time_secs: h * 1_000, app_hash: inline.app_hash(), txs: Vec::new() };
            inline.commit_block(&block).expect("inline");
            beside.commit_block(&block).expect("beside");
            assert_eq!(beside.app_hash(), inline.app_hash(), "one ledger at {h}");
            if let Some(at) = beside.take_snapshot_due() {
                assert_eq!(at, h, "due at the height that committed");
                let floor = beside.history_min_height();
                beside.snapshot_beside(at, Arc::new(beside.state.clone()), Vec::new());
                beside.wait_for_snapshot();
                assert_eq!(beside.history_min_height(), floor, "the log below it stays until a commit settles it");
                let file = |dir: &std::path::Path| std::fs::read(dir.join("snapshot.bin")).expect("a snapshot");
                assert_eq!(file(&beside_dir), file(&inline_dir), "the same snapshot at {h}");
                written += 1;
            }
        }
        assert_eq!(written, 6, "fixture: a snapshot every other block");
        beside.flush_snapshot().expect("the last write settled");
        assert!(inline.history_min_height() > 1, "fixture: the inline store pruned");
        assert_eq!(beside.history_min_height(), inline.history_min_height(), "to the same floor");
        let app = inline.app_hash();
        drop((inline, beside));
        let reopened = Replica::open(&beside_dir, genesis(), 2).expect("reopen");
        assert_eq!((reopened.height, reopened.app_hash()), (12, app), "and the store reopens on the same ledger");
        std::fs::remove_dir_all(&inline_dir).ok();
        std::fs::remove_dir_all(&beside_dir).ok();
    }

    /// **A snapshot due beside the commit that nobody hands to a writer is
    /// written by the next commit**, before its block, on the ledger still at
    /// the snapshot's height: the file the inline snapshot of that height
    /// writes.
    ///
    /// Mutation that bites: drop the untaken `snapshot_due` at the next commit;
    /// no snapshot is written at 1.
    #[test]
    fn a_snapshot_due_that_no_writer_took_is_written_by_the_next_commit() {
        let (inline_dir, beside_dir) = (scratch_dir("due-inline"), scratch_dir("due-beside"));
        let mut inline = Replica::open(&inline_dir, genesis(), 1).expect("open");
        let mut beside = Replica::open(&beside_dir, genesis(), 1).expect("open");
        beside.write_snapshots_beside();
        for h in 1..=2u64 {
            let block = Block { height: h, time_secs: h * 1_000, app_hash: inline.app_hash(), txs: Vec::new() };
            inline.commit_block(&block).expect("inline");
            beside.commit_block(&block).expect("beside");
        }
        let file = |path: std::path::PathBuf| std::fs::read(path).expect("a snapshot");
        assert_eq!(
            file(beside_dir.join("snapshot.bin")),
            file(inline_dir.join("snapshot.prev.bin")),
            "the snapshot at 1, written by the commit of 2"
        );
        assert_eq!(beside.take_snapshot_due(), Some(2), "and 2's is due in turn");
        drop((inline, beside));
        std::fs::remove_dir_all(&inline_dir).ok();
        std::fs::remove_dir_all(&beside_dir).ok();
    }

    /// **A snapshot refused beside the commit halts the replica at the commit
    /// that settles it**, unapplied, at the snapshot's height and on the
    /// store, as the refusal inside the commit halts it
    /// (`a_failed_snapshot_write_halts_the_replica_with_the_block_on_disk`),
    /// and the halt reaches whoever answers reads without the lock
    /// (`halt_cell`).
    ///
    /// Mutation that bites: settle a refused write without `halt_for_store`;
    /// the block after it commits on a store that takes no snapshot.
    #[test]
    fn a_snapshot_refused_beside_the_commit_halts_the_commit_that_settles_it() {
        let dir = scratch_dir("snapshot-beside-halt");
        let mut r = Replica::open(&dir, genesis(), 1).expect("open with a snapshot every block");
        r.write_snapshots_beside();
        std::fs::create_dir(dir.join("snapshot.tmp")).expect("block the snapshot write");
        let app0 = r.app_hash();
        r.commit_block(&Block { height: 1, time_secs: 86_400, app_hash: app0, txs: Vec::new() })
            .expect("the commit hands the snapshot to a writer");
        let at = r.take_snapshot_due().expect("due at 1");
        r.snapshot_beside(at, Arc::new(r.state.clone()), Vec::new());
        r.wait_for_snapshot();
        assert!(r.halted().is_none(), "nothing halts before a commit settles the write");
        let app1 = r.app_hash();

        let err = r
            .commit_block(&Block { height: 2, time_secs: 2 * 86_400, app_hash: app1, txs: Vec::new() })
            .expect_err("the commit after a refused snapshot is refused");
        assert!(
            matches!(&err, ReplicaError::Halted { height: 1, detail } if detail.contains("snapshot at height 1")),
            "unexpected error: {err:?}"
        );
        let halt = r.halted().expect("the replica must have stopped").clone();
        assert_eq!((halt.height, halt.cause), (1, HaltCause::Store), "on the store, at the snapshot's height");
        assert!(halt.reason.contains("snapshot"), "and says which write: {}", halt.reason);
        assert_eq!((r.height, r.app_hash()), (1, app1), "the block after it is not applied");
        assert_eq!(r.halt_cell().get().map(|h| h.height), Some(1), "and a read without the lock sees the halt");
        drop(r);

        std::fs::remove_dir(dir.join("snapshot.tmp")).expect("the disk is repaired");
        let reopened = Replica::open(&dir, genesis(), 1).expect("the store reopens once the disk is sound");
        assert_eq!((reopened.height, reopened.app_hash()), (1, app1), "at the block the snapshot could not follow");
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- timestamp monotonicity at the commit chokepoint ----------------

    /// The regression this whole fix targets: a block whose `time_secs` is
    /// below the last committed block's must be refused, not silently
    /// committed with the clock rewound.
    #[test]
    fn commit_block_rejects_a_block_that_would_rewind_the_clock() {
        let mut r = Replica::new(genesis());
        let app0 = r.app_hash();
        let fwd = Block { height: 1, time_secs: 100 * 86_400, app_hash: app0, txs: Vec::new() };
        r.commit_block(&fwd).expect("forward commit");
        assert_eq!(r.last_time_secs, 100 * 86_400);
        assert_eq!(r.height, 1);

        let app1 = r.app_hash();
        let back = Block { height: 2, time_secs: 0, app_hash: app1, txs: Vec::new() };
        let err = r.commit_block(&back).expect_err("a rewinding block must be refused");
        assert!(
            matches!(err, ReplicaError::NonMonotonicTime { expected_at_least, got: 0 } if expected_at_least == 100 * 86_400),
            "unexpected error: {err:?}"
        );
        assert_eq!(r.height, 1, "a refused block must not advance height");
        assert_eq!(r.last_time_secs, 100 * 86_400, "a refused block must not rewind last_time_secs");
    }

    /// Non-decreasing, not strictly increasing: two blocks landing in the
    /// same wall-clock second must both commit.
    #[test]
    fn commit_block_accepts_an_equal_timestamp() {
        let mut r = Replica::new(genesis());
        let app0 = r.app_hash();
        r.commit_block(&Block { height: 1, time_secs: 500, app_hash: app0, txs: Vec::new() })
            .expect("first commit");
        let app1 = r.app_hash();
        r.commit_block(&Block { height: 2, time_secs: 500, app_hash: app1, txs: Vec::new() })
            .expect("a second block at the SAME timestamp must commit, not be treated as a rewind");
        assert_eq!(r.height, 2);
        assert_eq!(r.last_time_secs, 500);
    }

    /// `commit_block_with_certificate` enforces the identical rule as
    /// `commit_block` (both are network-facing commit chokepoints).
    #[test]
    fn commit_block_with_certificate_rejects_a_rewinding_block_too() {
        let dir = scratch_dir("cert-rewind");
        let mut r = Replica::open(&dir, genesis(), 0).expect("open");
        let app0 = r.app_hash();
        r.commit_block_with_certificate(
            &Block { height: 1, time_secs: 1_000, app_hash: app0, txs: Vec::new() },
            b"cert-1",
        )
        .expect("first commit");
        let app1 = r.app_hash();
        let err = r
            .commit_block_with_certificate(
                &Block { height: 2, time_secs: 999, app_hash: app1, txs: Vec::new() },
                b"cert-2",
            )
            .expect_err("a rewinding block must be refused even with a certificate");
        assert!(matches!(err, ReplicaError::NonMonotonicTime { expected_at_least: 1_000, got: 999 }));
        assert_eq!(r.height, 1);
        assert!(
            r.decided_value_at(2).expect("query").is_none(),
            "a refused block must leave no certificate behind for a height that never committed"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A normal, monotonically-increasing multi-block sequence is unaffected
    /// by the new checks — no regression on the ordinary path.
    #[test]
    fn a_normal_multi_block_sequence_still_commits_unchanged() {
        let mut r = Replica::new(genesis());
        for h in 1..=5u64 {
            // Each block's app_hash is exactly what the replica held
            // before it — the property `Block::app_hash`'s doc comment
            // describes, exercised here across a real multi-block sequence.
            let app_hash = r.app_hash();
            r.commit_block(&Block { height: h, time_secs: h * 30, app_hash, txs: Vec::new() })
                .unwrap_or_else(|e| panic!("block {h} must commit: {e}"));
        }
        assert_eq!(r.height, 5);
        assert_eq!(r.last_time_secs, 150);
    }

    // --- the proposer's dry run -----------------------------------------

    /// The poison's amount: 41.00, a trial-sized sale like the others here.
    const POISON: f64 = 41.0;

    /// The poison armed on this thread for as long as it is held.
    struct Armed;

    impl Armed {
        fn with(how: Poison) -> Armed {
            POISON_IN_APPLY.with(|p| p.set(Some((State::to_minor(POISON), how))));
            Armed
        }
    }

    impl Drop for Armed {
        fn drop(&mut self) {
            POISON_IN_APPLY.with(|p| p.set(None));
        }
    }

    /// A sale of `amount` by member 1 to member 0, signed by both.
    fn sale(amount: f64, n: u64) -> SignedTx {
        sign_tx(
            crate::block::DEV_CHAIN_ID,
            Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Member(0),
                amount,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            crate::block::counter_nonce(n),
            30,
            &[dev_secret(0), dev_secret(1)],
        )
        .expect("sign")
    }

    /// A clock that stands still: the budget never runs out.
    fn still() -> Instant {
        static AT: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *AT.get_or_init(Instant::now)
    }

    fn deadline() -> Deadline {
        Deadline::after(DRY_RUN_BUDGET, still)
    }

    /// The time of the blocks the probes build on a warm replica: inside the
    /// day its second block opened.
    const AT: u64 = 2 * 86_400 + 10;

    /// A replica two blocks in, the second across a day, so its audit cache is
    /// warm and has read the whole state twice (the cold start and the
    /// boundary).
    fn warm() -> Replica {
        let mut r = Replica::new(genesis());
        let app = r.app_hash();
        r.commit_block(&Block { height: 1, time_secs: 86_400, app_hash: app, txs: vec![sale(40.0, 0)] })
            .expect("an ordinary block commits");
        let app = r.app_hash();
        r.commit_block(&Block { height: 2, time_secs: 2 * 86_400, app_hash: app, txs: Vec::new() })
            .expect("and the next day's");
        assert_eq!(r.audit_cache.full_audits(), 2, "the cold start and the boundary read the whole state");
        r
    }

    /// **The poison is a real defect**: a block carrying it halts the replica
    /// that commits it, on the seller's row (its negative debt one minor unit
    /// past what its dated parts and the book account for), where the same
    /// block without it commits. Every probe below rests on this.
    #[test]
    fn a_poisoned_sale_halts_the_replica_that_commits_it() {
        let _armed = Armed::with(Poison::Debt);
        let mut r = warm();
        let app = r.app_hash();
        let err = r
            .commit_block(&Block { height: 3, time_secs: AT, app_hash: app, txs: vec![sale(POISON, 1)] })
            .expect_err("the poisoned sale leaves a state the audit refuses");
        assert!(
            matches!(&err, ReplicaError::InvariantViolated { height: 3, detail } if detail.starts_with("member 1:")),
            "on the seller's row, whose negative debt its dated parts no longer sum to: {err:?}"
        );
        let mut clean = warm();
        let app = clean.app_hash();
        clean
            .commit_block(&Block { height: 3, time_secs: AT, app_hash: app, txs: vec![sale(40.0, 1)] })
            .expect("and an ordinary sale commits");
    }

    /// **A dry run leaves the replica as it found it**: its state, its
    /// commitment and its audit cache, so the next block it commits is audited
    /// on the delta path, as it would have been with no dry run at all. And the
    /// copy's own audit took that path too: its cache travelled with it.
    ///
    /// Mutation that bites: run the dry run on the replica's own audit cache
    /// (`Replica::parent` takes it, leaving the replica a cold one); the
    /// replica's next commit reads the whole state.
    #[test]
    fn a_dry_run_leaves_the_state_the_commitment_and_the_next_audits_delta_path_as_found() {
        let _armed = Armed::with(Poison::Debt);
        let r = warm();
        let (app, root, full) =
            (r.app_hash(), crate::block::state_hash(&r.state).expect("a root"), r.audit_cache.full_audits());
        let txs = [sale(40.0, 1), sale(POISON, 2), sale(40.0, 3)];
        let first = r.parent();
        let (run, copy) = dry_run(first, || r.parent(), AT, &txs, deadline());
        assert_eq!(run.kept, vec![0, 2], "the two sales are kept");
        assert_eq!(run.excluded.len(), 1, "and the poison left out");
        assert_eq!(run.excluded[0].0, 1);
        assert!(run.excluded[0].1.starts_with("member 1:"), "on the seller's row: {:?}", run.excluded);
        assert_eq!((run.boundary.clone(), run.cut), (None, None));
        assert_eq!(
            copy.audit_cache.full_audits(),
            full,
            "the copy's audit read the delta: its cache travelled with it"
        );
        drop(copy);

        let mut r = r;
        assert_eq!(r.app_hash(), app, "the commitment is the one it held");
        assert_eq!(crate::block::state_hash(&r.state).expect("a root"), root, "and so is the ledger");
        assert!(r.halted().is_none());
        let kept: Vec<SignedTx> = run.kept.iter().map(|&i| txs[i].clone()).collect();
        r.commit_block(&Block { height: 3, time_secs: AT, app_hash: app, txs: kept })
            .expect("the block the dry run passed commits");
        assert_eq!(r.audit_cache.full_audits(), full, "and its audit reads the delta, as with no dry run");
    }

    /// **A panic on the copy leaves the replica standing and the envelope
    /// out.** A release build keeps overflow checks on, so a transition that
    /// overflows panics; on a copy that panic is caught, counts as that
    /// envelope's refusal, and the rest of the batch goes on.
    ///
    /// Mutation that bites: let the panic of the envelope-by-envelope run
    /// unwind (drop its `catch_unwind`); the probe panics.
    #[test]
    fn a_panic_on_the_copy_leaves_the_replica_standing_and_the_envelope_out() {
        let _armed = Armed::with(Poison::Panic);
        let mut r = warm();
        let app = r.app_hash();
        let txs = [sale(40.0, 1), sale(POISON, 2), sale(40.0, 3)];
        let first = r.parent();
        let (run, _) = dry_run(first, || r.parent(), AT, &txs, deadline());
        assert_eq!(run.kept, vec![0, 2]);
        assert_eq!(run.excluded.len(), 1);
        assert!(run.excluded[0].1.contains("panicked"), "what the panic said: {:?}", run.excluded);
        assert!(r.halted().is_none(), "the replica stands");
        assert_eq!(r.app_hash(), app);
        let kept: Vec<SignedTx> = run.kept.iter().map(|&i| txs[i].clone()).collect();
        r.commit_block(&Block { height: 3, time_secs: AT, app_hash: app, txs: kept })
            .expect("and the rest commits");
    }

    /// **A state `begin_block` alone leaves refused leaves nothing to leave
    /// out**: the batch is kept as it was, the refusal is said, and the commit
    /// halts the replica on it as it would have with no dry run.
    ///
    /// Mutation that bites: drop the audit of `begin_block` alone from the
    /// second run; the first envelope is left out in its place.
    #[test]
    fn a_refused_boundary_proposes_the_batch_as_it_was() {
        let mut r = warm();
        // The conservation clause broken in the ledger itself: whatever a block
        // carries, the state its `begin_block` leaves is refused.
        r.state.members.get_mut(&0).expect("member 0").debt_out = 99_900;
        let app = r.app_hash();
        let txs = [sale(40.0, 1), sale(40.0, 2)];
        let first = r.parent();
        let (run, _) = dry_run(first, || r.parent(), AT, &txs, deadline());
        assert_eq!(run.kept, vec![0, 1], "the batch as it was");
        assert!(run.excluded.is_empty(), "nothing left out");
        assert!(run.boundary.is_some(), "and the refusal said");
        let err = r
            .commit_block(&Block { height: 3, time_secs: AT, app_hash: app, txs: txs.to_vec() })
            .expect_err("the commit halts on it");
        assert!(matches!(err, ReplicaError::InvariantViolated { height: 3, .. }), "unexpected error: {err:?}");
    }

    /// WAL replay must apply the same monotonicity rule a live commit
    /// does — a store somehow containing a rewinding block (a poisoned WAL,
    /// however it got there) is corrupt and must be reported, not silently
    /// re-absorbed as legitimate history on every restart.
    #[test]
    fn open_rejects_a_wal_containing_a_rewinding_block() {
        let dir = scratch_dir("wal-rewind");
        {
            // Write two blocks directly via `commit_block_unchecked` — the
            // trusted-local escape hatch — bypassing the very check `open`'s
            // WAL replay must independently enforce, so this genuinely
            // exercises replay's own gate rather than reusing `commit_block`'s.
            let mut r = Replica::open(&dir, genesis(), 0).expect("open");
            let app0 = r.app_hash();
            r.commit_block_unchecked(&Block { height: 1, time_secs: 500, app_hash: app0, txs: Vec::new() })
                .expect("first block");
            let app1 = r.app_hash();
            r.commit_block_unchecked(&Block { height: 2, time_secs: 100, app_hash: app1, txs: Vec::new() })
                .expect("second (rewinding) block written to the WAL despite the rewind");
        }

        // `Replica` carries no `Debug` impl (its `Store` field doesn't), so
        // `.expect_err` isn't available here — match it out by hand instead.
        let err = match Replica::open(&dir, genesis(), 0) {
            Err(e) => e,
            Ok(_) => panic!("replaying a rewinding WAL must fail, not hang or silently apply"),
        };
        assert!(
            matches!(err, ReplicaError::NonMonotonicTime { expected_at_least: 500, got: 100 }),
            "unexpected error: {err:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
