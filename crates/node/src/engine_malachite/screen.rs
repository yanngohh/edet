//! The pre-vote screen: what a proposal must prove before this node votes for it, and the
//! values held without being asked.

use malachitebft_core_types::Validity;

use crate::block::Block;
use crate::engine_context::EdetValue;

/// Everything `screen` consults to judge a block, grouped so both handlers
/// that reach it (`ReceivedProposalPart` and the sync path) take one argument
/// instead of four trailing scalars — three of which are bare `u64`/`[u8; 32]`
/// values a caller could silently transpose.
#[derive(Clone, Copy)]
pub(super) struct ScreenCtx<'a> {
    pub(super) chain_id: &'a str,
    /// The height this node has COMMITTED. Everything below that reads the
    /// parent state is meaningful only for `at + 1`; see `screen`.
    pub(super) at: u64,
    /// `time_secs` of the parent block: the monotonicity floor.
    pub(super) parent_time: u64,
    pub(super) now_secs: u64,
    /// **A proposal this node votes on, not a decided value it follows.** The
    /// freshness bound (`block::time_is_fresh`) and a recovered chain's first
    /// day are asked of a live proposal alone: a synced block is as old as the
    /// chain behind this node, and a certified block refused halts it
    /// (`process_synced_value` sets this false whatever it is handed). A value
    /// a polka stands behind is live and is not asked its age
    /// (`screen_past_its_age`).
    pub(super) live: bool,
    /// **The day a recovered chain is dated** (`EdetRecovery::day`), `None` on
    /// a chain a ceremony founded. A live block at height 1 is dated on or
    /// after it (`screen`), so the day the recovery names has come by the
    /// voters' own clocks before the chain it founds commits anything.
    pub(super) recovery_day: Option<u64>,
    /// This node's own `app_hash` — the state it holds before this height.
    pub(super) expected_app_hash: [u8; 32],
    /// The state-dependent half of block validity
    /// (`block::deterministic_validity`): the shape rules again, and the rule
    /// that every envelope is signed by somebody the transition requires.
    ///
    /// A callback rather than a `&State`, so the caller decides when to hold
    /// the node lock — this runs once per completed proposal, not once per
    /// read, and the guard is taken and dropped inside it rather than held
    /// across the reassembly's own hashing.
    pub(super) deterministic: &'a dyn Fn(&Block) -> bool,
}

/// The pre-vote authentication screen for a block this node did NOT build,
/// and the reason `Replica::commit_block`'s identical check is a backstop
/// rather than the only gate.
///
/// Voting `Valid` on a block whose transactions are not properly signed does
/// NOT let it commit — `commit_block_with_certificate` refuses, so nothing
/// unsigned is ever booked, and the ledger does not fork. What it does is put
/// this node's SIGNATURE on a commit certificate for a value it will then
/// refuse. Measured on a 2-validator loopback cluster with one misbehaving
/// proposer (`tests/malachite_byzantine.rs`), that is not theoretical: over a
/// 25s window, 15 `Decided` events produced 10 committed heights, and TWO
/// heights were decided twice with DIFFERENT values — two conflicting,
/// fully-valid 2/3+ certificates for one height, both signed by honest
/// validators, neither matching what those validators actually committed.
///
/// That is the real defect, and it is a safety one. Everything downstream that
/// trusts a certificate instead of re-running validation — `verify_decided`,
/// the `GetDecidedValues`/`ProcessSyncedValue` sync path, any light client the certificate store's
/// certificate storage exists to serve — can be handed a valid quorum
/// certificate for a block that is not the committed block at that height. The
/// ledger holds today only because every node happens to apply an identical
/// commit-time rejection; the certificates say otherwise, and they are what
/// gets shipped to anyone not replaying the whole chain.
///
/// Screening before the vote makes validity part of what the network agrees
/// on: an honest validator votes nil, the round changes, and an honest
/// proposer's block is decided once. In the same measurement the screened run
/// committed 12 heights from exactly 12 `Decided` events, no height decided
/// twice — and, incidentally, out-progressed the unscreened one while under
/// the same attack.
///
/// A rejected block is also kept OUT of `pending`: consensus will not decide
/// a value this node called invalid, and if a Byzantine quorum decides it
/// anyway the missing entry makes `verify_decided` return `None` — the same
/// fail-stop the commit-path check would have produced (`commit_certified`),
/// without this node ever restreaming or retaining an unauthenticated block.
///
/// Also carries every part of the timestamp validity rule —
/// `crate::block::time_is_monotonic` against `parent_time` (this replica's
/// `last_time_secs`), and `crate::block::time_is_plausible` and
/// `crate::block::time_is_fresh` against `now_secs` (this node's own clock),
/// the bounds from above and from below. This is the one place in the whole
/// system they belong together: a vote is a local decision, so consulting a
/// local wall clock here can never fork the ledger the way it would on the
/// commit path (`Replica::commit_block` deliberately re-checks only the
/// monotonic half — see its doc comment). The plausibility check is correct
/// on the sync path too (`process_synced_value`): a genuinely old,
/// already-decided block carries a small timestamp and always passes an
/// upper bound — only a timestamp actually ahead of the checking node's own
/// clock can ever fail it. The freshness check is the reverse, failed by
/// every old block, so it is asked of a LIVE proposal for the next height
/// alone (`ScreenCtx::live`).
///
/// Also checks `block.app_hash` against `expected_app_hash` (this
/// replica's own `Replica::app_hash()`, the state commitment it holds
/// immediately before this height). This is what converts a diverged
/// proposer — or a diverged voter, for that matter — into an immediate,
/// local `Invalid` instead of a signature on a certificate for a block whose
/// claimed starting state nobody here actually recognizes. Comparing against
/// LOCAL state makes this safe to also run before a vote, unlike the state
/// itself: `expected_app_hash` is exactly what `commit_block`'s identical
/// check compares against, so a block that passes here is guaranteed to also
/// pass there (bar this node's own state changing between the two calls,
/// which the single-threaded `run` loop's locking discipline rules out).
///
/// `height` is the height consensus is deciding this value at — the stream's
/// `Init`, or the height a synced value answers — and the block's own
/// `height` must be it.
///
/// **Every check that costs less than a signature comes before the first
/// one.** A voter verifies one signature per claimed signer, the proposer
/// signs its own envelopes with its own keys, and a verification stops early
/// only on a BAD signature: asked first, a Byzantine validator's blocks of
/// valid signatures bought every honest node a block's worth of curve
/// operations per stream, whatever the block's height, bytes or parent. So
/// the height, the shape, the clock and, where this node holds the parent,
/// the app hash and the parent's time come first, and the signatures after.
pub(super) fn screen(block: &Block, height: u64, ctx: ScreenCtx<'_>) -> Validity {
    judged(block, height, ctx, ctx.live)
}

/// **`screen` with the age alone set aside**, for a value a polka of this
/// node's own stands behind (`reassemble_proposal_part`). Every other check a
/// live proposal is asked is asked of it, a recovered chain's first day among
/// them: that one is the block's date against the genesis, which every honest
/// voter asked of the value before it prevoted it, so no honest polka stands
/// behind a block that fails it.
pub(super) fn screen_past_its_age(block: &Block, height: u64, ctx: ScreenCtx<'_>) -> Validity {
    judged(block, height, ctx, false)
}

/// The screen, asking the freshness bound where `age` says.
fn judged(block: &Block, height: u64, ctx: ScreenCtx<'_>, age: bool) -> Validity {
    // **What a certificate cannot make true**, and what this node can
    // therefore say about any block whatever its height: it is the block for
    // the height it is proposed at, it carries no more transactions, bytes or
    // signatures than a block may (`block::shape_validity`), it does not claim
    // a time out of the future, and its transactions are signed for THIS
    // chain. All but the clock are pure functions of the block, and no block
    // failing one can commit at that height (`Replica::commit_block_unchecked`
    // refuses a height gap, `block::deterministic_validity` the shape and
    // `Block::verify_txs` the signatures). The clock is this node's: the one
    // local judgement a vote may make and a commit may not (see above).
    //
    // The height is the one that matters most. Every parent-state check below
    // is asked only of `ctx.at + 1`, so a block whose own `height` field names
    // another height would skip all of them while consensus decides it at the
    // stream's height — a vote for a block every honest commit then refuses.
    if block.height != height
        || crate::block::shape_validity(block).is_err()
        || !crate::block::time_is_plausible(block.time_secs, ctx.now_secs)
    {
        return Validity::Invalid;
    }
    // The parent's commitment, where this node holds the parent: a block for
    // the next height claiming a state this node does not hold is refused
    // whatever its signatures say (below for why only there).
    if block.height == ctx.at + 1 && block.app_hash != ctx.expected_app_hash {
        return Validity::Invalid;
    }
    // **A live block is dated within the window of this node's clock**, the
    // bound from below beside the one from above (`block::time_is_fresh`),
    // or the blocks resuming a halt are dated inside it and run the days it
    // paused. Asked where the vote is cast — a live proposal for the next
    // height, here or when a held one is promoted — and nowhere else: a
    // value already held is re-proposed unscreened, so a value this node
    // voted for never turns invalid by waiting, a value a polka stands behind
    // is not asked (`screen_past_its_age`), and a synced one is decided.
    // Logged, since a clock running fast refuses every live block no polka
    // stands behind and votes for none in silence while it follows by sync.
    if age && block.height == ctx.at + 1 && !crate::block::time_is_fresh(block.time_secs, ctx.now_secs) {
        let id = block.hash().map(|h| crate::block::hex32(&h)).unwrap_or_default();
        say!(
            "proposal refused: height {} value {id} is dated {}, {} s before this node's clock, past the {} s a \
             live block may trail it: this node's clock is fast, or the value was proposed while it was away \
             (doc/runbook.md, \"Clocks\")",
            block.height,
            block.time_secs,
            ctx.now_secs - block.time_secs,
            crate::block::MAX_PAST_SKEW_SECS
        );
        return Validity::Invalid;
    }
    // **A recovered chain's first block is dated on or after its recovery's
    // day.** The recovery's bar is read off that day (`recovery::quorum`: the
    // lowered bar once the standstill passes three terms), and the genesis can
    // only SAY the day; what makes it true is that the voters' own clocks
    // reached it before the chain began, so a recovery dated three terms past
    // a halt that ran while the old chain was still alive founds nothing until
    // the days have come. Asked of a live proposal alone, a value a polka
    // stands behind among them (`screen_past_its_age`): a synced block is
    // decided and followed whatever its date, and a certified block refused
    // would halt this node. Logged, since a clock running slow refuses every
    // first block in silence.
    if ctx.live && block.height == ctx.at + 1 && block.height == 1 {
        if let Some(day) = ctx.recovery_day {
            if edet_kernel::constants::epoch_at(block.time_secs) < day {
                say!(
                    "proposal refused: height 1 is dated {}, day {}, and this chain is recovered from day {day}: a \
                     recovered chain's first block is dated on or after its recovery's day, and this node's clock \
                     reads {} (doc/runbook.md, section 11)",
                    block.time_secs,
                    edet_kernel::constants::epoch_at(block.time_secs),
                    ctx.now_secs
                );
                return Validity::Invalid;
            }
        }
    }
    // Time never rewinds along a chain, so a block at ANY height above the one
    // this node committed must not claim a time before that commit's. No
    // committable block fails this, however far ahead it is.
    if block.height > ctx.at && !crate::block::time_is_monotonic(block.time_secs, ctx.parent_time) {
        return Validity::Invalid;
    }
    if !block.verify_txs(ctx.chain_id) {
        return Validity::Invalid;
    }
    // **`Invalid` is final for this node, not a vote.** Upstream never
    // decides a value this node screened Invalid. When a quorum decides it
    // anyway, the block and its certificate reach this node by sync, are
    // screened again, and an Invalid there leaves consensus blocked until the
    // process restarts (`core-consensus/src/handle/sync.rs`,
    // `maybe_sync_decision` logs and returns). `engine_halt` reads that line
    // and the node halts and exits (`HaltCause::Diverged`), which is right
    // for a clock ten minutes slow or a diverged ledger and wrong for a
    // verdict this node had no standing to give. Measured on four loopback
    // validators with the parent-state checks asked early: one sat at height
    // 1 while its peers reached 15, asking for 4, 5, 6 and using none of them,
    // because it had answered Invalid for height 2 a millisecond before it
    // committed height 1.
    //
    // So what follows is asked only where this node can answer it. Nothing
    // more is asked of a height it has already committed: consensus drops such
    // a value, and the parent it would be judged against is not the one this
    // node holds.
    if block.height <= ctx.at {
        return Validity::Valid;
    }
    // The app hash and the state-dependent rules are about the block's PARENT,
    // and a proposal or a synced value routinely arrives before this node has
    // committed that parent: sync pipelines by design, and a streamed proposal
    // for the next height overtakes the commit of the current one. Where they
    // cannot be asked they are not skipped but DEFERRED. A synced value
    // arrives with its certificate, and all of it is re-checked at commit
    // against the state the block actually follows
    // (`Replica::commit_block_with_certificate`). A live proposal is not handed
    // to consensus at all until its parent commits: `reassemble_proposal_part`
    // holds it and `promote_deferred` asks the whole screen then, because a
    // value handed over now would be voted on with the verdict given now.
    if block.height != ctx.at + 1 {
        return Validity::Valid;
    }
    // The rules that bound what a block can COST every honest validator — its
    // shape, and no envelope that authorises nothing. All are pure functions
    // of the parent state, and this node has checked above that the block
    // claims the parent state it holds, so every honest voter reaches the
    // same verdict.
    if (ctx.deterministic)(block) {
        Validity::Valid
    } else {
        Validity::Invalid
    }
}

// ---------------------------------------------------------------------------
// A value held without being asked: what a restart takes back from its
// undecided cache
// ---------------------------------------------------------------------------

/// **Why a block held for `height` may not be voted for unasked**, or `None`.
///
/// A value this node holds is voted for again without being judged
/// (`reassemble_proposal_part`), so nothing reaches `pending` from a file
/// without passing here: what a restart asks of every block its undecided
/// cache holds (`reload_undecided`), and what `adopt-undecided` asks of a value
/// it is handed. It is every check a vote asks but the value's age (`screen`
/// with `live` false): the height, an amount the consensus log can write, the
/// parent's commitment, the shape, the time against the parent and this node's
/// clock, the signatures for this chain and the validity on this ledger; and,
/// at the first height of a recovered chain, the recovery's day, which is the
/// block's date against the genesis and no clock's. A block this node judged
/// itself passes: it was screened against the ledger this restart opened.
pub(super) fn unheld_refusal(block: &Block, height: u64, ctx: ScreenCtx<'_>) -> Option<String> {
    if block.height != height {
        return Some(format!("it is a block for height {}, held for height {height}", block.height));
    }
    if height != ctx.at + 1 {
        return Some(format!("it is for height {height}, and this node is deciding height {}", ctx.at + 1));
    }
    if !block.amounts_finite() {
        return Some("it carries an amount that is not a finite number, which the consensus log cannot write".into());
    }
    if block.app_hash != ctx.expected_app_hash {
        return Some(format!(
            "it claims app hash {} and this node's ledger at height {} commits to {}",
            crate::block::hex32(&block.app_hash),
            ctx.at,
            crate::block::hex32(&ctx.expected_app_hash)
        ));
    }
    if let Some(day) = ctx.recovery_day.filter(|_| height == 1) {
        let dated = edet_kernel::constants::epoch_at(block.time_secs);
        if dated < day {
            return Some(format!(
                "it is dated day {dated}, and this chain is recovered from day {day}: its first block is dated on \
                 or after it"
            ));
        }
    }
    if screen(block, height, ScreenCtx { live: false, ..ctx }) == Validity::Invalid {
        return Some(
            "this node's screen refuses it: its shape, its time against the parent or this node's clock, its \
             signatures for this chain or its validity on this ledger"
                .into(),
        );
    }
    None
}

/// **The blocks a restart takes back from its undecided cache**
/// (`store::read_undecided`), each held to what a vote asks but its age
/// (`unheld_refusal`), and a line for each one dropped, naming its value id and
/// why. Every block it keeps is a value this node then votes for unasked; a
/// cache copied in by hand, left by another chain or by a height this node has
/// since committed, or carrying an amount the consensus log cannot write, is a
/// line in the log and nothing in `pending`.
pub(super) fn reload_undecided(cached: Option<(u64, Vec<Block>)>, ctx: ScreenCtx<'_>) -> (Vec<EdetValue>, Vec<String>) {
    let (mut kept, mut dropped) = (Vec::new(), Vec::new());
    let Some((height, blocks)) = cached else { return (kept, dropped) };
    for block in blocks {
        let Ok(value) = EdetValue::from_block(block) else {
            dropped.push("undecided cache: a block that does not encode dropped".to_string());
            continue;
        };
        match unheld_refusal(&value.block, height, ctx) {
            None => kept.push(value),
            Some(why) => dropped.push(format!("undecided cache: value {} dropped: {why}", value.id)),
        }
    }
    (kept, dropped)
}
