//! Tests of the pre-vote screen: its clock bounds, the values held without being asked, and
//! the undecided cache a restart reloads.

use std::collections::BTreeMap;

use malachitebft_app_channel::app::engine::host::SyncedValueOutcome;
use malachitebft_app_channel::app::types::ProposedValue;
use malachitebft_core_types::{Round, Validity};

use edet_state::types::Party;

use crate::block::{dev_secret, Block, SignedTx};
use crate::engine_context::{EdetAddress, EdetContext, EdetHeight, EdetValue, EdetValueId};
use crate::engine_malachite::screen::{reload_undecided, screen, ScreenCtx};
use crate::engine_malachite::streams::{reassemble_proposal_part, stream_value, PartStreams, PendingValue};
use crate::engine_malachite::sync::process_synced_value;
use crate::engine_malachite::POLKA_ASKS_PER_SOURCE;
use crate::replica::Replica;

use super::{
    covered, forged_block, founded_state, open_streams, permissive, sample_block, stream_from_at, test_ctx, test_peer,
    verdict, TEST_APP_HASH, TEST_NOW,
};

/// A block whose transaction names NO signer at all: only the
/// permissionless cranks may do that, and `Sale` is not one.
fn unsigned_block(height: u64) -> Block {
    Block {
        height,
        time_secs: height * 30,
        app_hash: TEST_APP_HASH,
        txs: vec![crate::block::SignedTx {
            tx: edet_state::tx::Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Member(0),
                amount: 40.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            nonce: crate::block::counter_nonce(height),
            not_after_epoch: 30,
            signers: vec![],
            signatures: vec![],
        }],
    }
}

/// Drive a whole proposal stream through reassembly, as `run` does.
/// `(parent_time, now_secs)` fixed at `(0, TEST_NOW)` — comfortably
/// permissive on the timestamp checks, since these tests are about
/// signature authentication, not timing.
fn stream_through(
    block: &Block,
    pending: &mut BTreeMap<EdetValueId, PendingValue>,
) -> Option<ProposedValue<EdetContext>> {
    let value = EdetValue::from_block(block.clone()).unwrap();
    let msgs = stream_value(EdetAddress(0), EdetHeight::new(block.height), Round::new(0), Round::Nil, block, value.id);
    let mut assembling = open_streams();
    let mut result = None;
    for msg in msgs {
        if let Some(r) = reassemble_proposal_part(&mut assembling, pending, test_peer(1), msg, test_ctx()) {
            result = Some(r);
        }
    }
    result
}

#[test]
fn a_proposal_carrying_a_forged_transaction_is_voted_invalid_not_valid() {
    let block = forged_block(1);
    let mut pending = BTreeMap::new();
    let proposed = stream_through(&block, &mut pending)
        .expect("the stream still reassembles — it is authentic bytes from the proposer, just not valid");
    assert_eq!(
        proposed.validity,
        Validity::Invalid,
        "an honest validator must never vote for a block whose transactions are not signed",
    );
    assert!(
        pending.is_empty(),
        "a rejected block must not be retained: nothing to restream, and `verify_decided` must miss it",
    );
}

#[test]
fn a_proposal_with_no_signers_on_a_non_crank_transaction_is_voted_invalid() {
    let mut pending = BTreeMap::new();
    let proposed = stream_through(&unsigned_block(1), &mut pending).expect("reassembles");
    assert_eq!(
        proposed.validity,
        Validity::Invalid,
        "the empty-signer rule must hold on the consensus path, not just at ingress"
    );
    assert!(pending.is_empty());
}

#[test]
fn a_properly_signed_proposal_is_still_voted_valid_and_retained() {
    let signed = crate::block::sign_tx(
        crate::block::DEV_CHAIN_ID,
        edet_state::tx::Tx::Sale {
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
    .expect("sign");
    let block = Block { height: 1, time_secs: 30, app_hash: TEST_APP_HASH, txs: vec![signed] };
    let mut pending = BTreeMap::new();
    let proposed = stream_through(&block, &mut pending).expect("reassembles");
    assert_eq!(proposed.validity, Validity::Valid);
    assert_eq!(pending.len(), 1, "a valid block is retained for the Decided lookup");
}

/// **A proposal carrying an amount that is not a number never reaches
/// consensus**: a seed member's own key signs `DeclareSeed { seed: NaN }`,
/// the signature verifies, and the screen refuses it on its shape before
/// any signature; the reassembly hands consensus nothing at all, since
/// upstream writes every value it is handed to a JSON log that cannot read
/// one back, `Invalid` included; the sync path answers it as the serving
/// peer's fault; the commit path refuses it.
///
/// Mutation that bites: drop the `amounts_finite` refusal from the
/// transport's `Fin` arm; the stream yields a value (`Invalid`), which
/// is the WAL entry no restart decodes.
#[test]
fn a_proposal_carrying_an_amount_that_is_not_a_number_never_reaches_consensus() {
    let stx = crate::block::sign_tx(
        crate::block::DEV_CHAIN_ID,
        edet_state::Tx::DeclareSeed { member: 0, seed: f64::NAN },
        crate::block::counter_nonce(1),
        30,
        &[dev_secret(0)],
    )
    .expect("sign");
    assert!(stx.is_authenticated(crate::block::DEV_CHAIN_ID), "a genuine signature");
    let block = Block { height: 1, time_secs: 30, app_hash: TEST_APP_HASH, txs: vec![stx] };

    let before = verified();
    assert_eq!(screen(&block, 1, test_ctx()), Validity::Invalid);
    assert_eq!(verified(), before, "refused on its shape, before its signature");
    let mut pending = BTreeMap::new();
    assert!(stream_through(&block, &mut pending).is_none(), "nothing is handed to consensus");
    assert!(pending.is_empty());
    let synced = process_synced_value(
        &mut pending,
        EdetHeight::new(1),
        Round::new(0),
        EdetAddress(1),
        &block.encode().unwrap(),
        covered(&block.encode().unwrap()),
        test_ctx(),
    );
    assert!(matches!(synced, SyncedValueOutcome::PeerFault), "the serving peer's fault");
    assert_eq!(
        crate::block::deterministic_validity(&block, &founded_state(4)),
        Err(crate::block::BlockRefusal::Envelope(0, crate::block::EnvelopeRefusal::NotFinite))
    );
}

/// One envelope genuinely signed by `signers` keys over a guardian
/// listing of `ids` ids, which weighs eight bytes an id: a Byzantine
/// proposer signs its own envelopes, so every signature in it verifies.
fn genuinely_signed(signers: u8, ids: usize) -> SignedTx {
    let secrets: Vec<[u8; 32]> = (0..signers).map(|i| dev_secret(100 + i)).collect();
    let tx = edet_state::Tx::RegisterGuardians {
        member: 0,
        guardians: (0..ids as u64).map(|i| 1 + i % 4).collect(),
        threshold: 2,
        veto_window_epochs: edet_kernel::constants::VETO_WINDOW_EPOCHS,
    };
    crate::block::sign_tx(crate::block::DEV_CHAIN_ID, tx, crate::block::counter_nonce(7), 30, &secrets).expect("sign")
}

/// The same, as the re-proposal of a value: the stream names `pol_round` as
/// the round of the polka behind it.
fn stream_reproposal(
    assembling: &mut PartStreams,
    pending: &mut BTreeMap<EdetValueId, PendingValue>,
    peer: u8,
    round: u32,
    pol_round: Round,
    block: &Block,
    ctx: ScreenCtx<'_>,
) -> Option<ProposedValue<EdetContext>> {
    let value = EdetValue::from_block(block.clone()).unwrap();
    let parts =
        stream_value(EdetAddress(1), EdetHeight::new(block.height), Round::new(round), pol_round, block, value.id);
    let mut result = None;
    for part in parts {
        result = reassemble_proposal_part(assembling, pending, test_peer(peer), part, ctx);
    }
    result
}

fn verified() -> usize {
    crate::block::VERIFIED.with(|n| n.get())
}

/// **A block no voter takes is refused before one signature is
/// verified**: 512 envelopes of 32 valid signatures, over 4 MB,
/// refused by the stream at its ninth chunk and by the screen on its
/// shape; a legal block claiming a parent this node does not hold refused
/// on its app hash. Checked first, the signatures cost every honest node
/// 16,384 curve operations per stream, all of them valid, so nothing
/// stopped early.
///
/// Mutation that bites: put `block.verify_txs` back before the shape and
/// the app hash in `screen`; the direct screen and the wrong parent verify.
#[test]
fn a_block_no_voter_takes_is_refused_before_one_signature_is_verified() {
    let heavy = genuinely_signed(32, 600);
    let block = Block { height: 1, time_secs: 30, app_hash: TEST_APP_HASH, txs: vec![heavy.clone(); 512] };
    let bytes = block.encode().unwrap().len();
    assert!(bytes > 4_000_000, "a block of {bytes} bytes");

    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    let before = verified();
    assert!(stream_from_at(&mut assembling, &mut pending, 1, 0, &block, test_ctx()).is_none());
    assert_eq!(screen(&block, 1, test_ctx()), Validity::Invalid);
    assert_eq!(verified(), before, "neither the stream nor the screen verified a signature");

    let legal = Block { txs: vec![heavy; 10], ..block.clone() };
    assert_eq!(crate::block::shape_validity(&legal), Ok(()));
    let elsewhere = ScreenCtx { expected_app_hash: [0x99; 32], ..test_ctx() };
    assert_eq!(screen(&legal, 1, elsewhere), Validity::Invalid, "a parent this node does not hold");
    assert_eq!(verified(), before, "is refused on its app hash alone");
    assert_eq!(screen(&legal, 1, test_ctx()), Validity::Valid, "and the same block on its parent is taken");
    assert_eq!(verified() - before, 320, "after its 320 signatures are verified");
}

/// **A source has at most its allowance screened at a height**: complete
/// streams of blocks the screen refuses, from one source, are screened up
/// to two blocks' worth of bytes and one more for each round started
/// there, and refused beyond it before a signature; another source keeps
/// its own; a value this node already holds, re-proposed in a later
/// round, is taken without a second screening. Unbounded, a source
/// refilled its streams as each one closed refused.
///
/// Mutation that bites: skip `screen_allowed` in the transport's `Fin`
/// arm; the fourth block is screened. Drop the `known` shortcut; the
/// re-proposal is screened again.
#[test]
fn a_source_has_at_most_its_allowance_screened_at_a_height() {
    let envelope = genuinely_signed(1, 1_000);
    let block =
        |n: u64| Block { height: 1, time_secs: 30 + n, app_hash: TEST_APP_HASH, txs: vec![envelope.clone(); 40] };
    let bytes = block(0).encode().unwrap().len();
    assert!((300_000..crate::block::MAX_BLOCK_BYTES).contains(&bytes), "{bytes} bytes a block");
    let refuse = |_: &Block| false;
    let refusing = ScreenCtx { deterministic: &refuse, ..test_ctx() };

    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    for n in 0..3 {
        let before = verified();
        let proposed = stream_from_at(&mut assembling, &mut pending, 1, n as u32, &block(n), refusing);
        assert_eq!(proposed.map(|p| p.validity), Some(Validity::Invalid), "block {n} is screened and refused");
        assert!(verified() > before, "block {n} had its signatures verified");
    }
    let before = verified();
    assert!(stream_from_at(&mut assembling, &mut pending, 1, 3, &block(3), refusing).is_none());
    assert_eq!(verified(), before, "the fourth is past two blocks of bytes and is not screened");
    assert!(
        stream_from_at(&mut assembling, &mut pending, 2, 0, &block(4), refusing).is_some(),
        "another source keeps its own allowance"
    );
    assembling.started(1, Round::new(0));
    assert!(
        stream_from_at(&mut assembling, &mut pending, 1, 4, &block(5), refusing).is_some(),
        "a round started is one block more"
    );

    let taken = stream_from_at(&mut assembling, &mut pending, 3, 0, &block(6), test_ctx()).expect("reassembles");
    assert_eq!(taken.validity, Validity::Valid);
    let before = verified();
    for round in 1..8 {
        let again = stream_from_at(&mut assembling, &mut pending, 3, round, &block(6), test_ctx());
        assert_eq!(again.map(|p| p.validity), Some(Validity::Valid), "round {round}");
    }
    assert_eq!(verified(), before, "a value this node holds is re-proposed without a second screening");
}

#[test]
fn a_synced_block_carrying_a_forged_transaction_is_rejected_too() {
    let bytes = forged_block(9).encode().unwrap();
    let mut pending = BTreeMap::new();
    let proposed = verdict(
        process_synced_value(
            &mut pending,
            EdetHeight::new(9),
            Round::new(0),
            EdetAddress(1),
            &bytes,
            covered(&bytes),
            ScreenCtx {
                chain_id: crate::block::DEV_CHAIN_ID,
                at: 8,
                parent_time: 0,
                now_secs: TEST_NOW,
                expected_app_hash: TEST_APP_HASH,
                live: true,
                recovery_day: None,
                deterministic: &permissive,
            },
        ),
        "it decodes — decoding is not the question",
    );
    assert_eq!(
        proposed.validity,
        Validity::Invalid,
        "arriving with a certificate does not make an unsigned transaction authentic",
    );
    assert!(pending.is_empty());
}

// --- the pre-vote screen's timestamp checks -------------------------

/// The bound is against THIS node's clock, not a fixed constant: the same
/// block is Invalid when `now_secs` is far behind it and Valid once
/// `now_secs` has caught up.
#[test]
fn screen_rejects_a_block_far_in_the_future_and_accepts_it_once_the_clock_catches_up() {
    let block = Block { height: 1, time_secs: 10_000, app_hash: TEST_APP_HASH, txs: Vec::new() };
    assert_eq!(
        screen(
            &block,
            block.height,
            ScreenCtx {
                chain_id: crate::block::DEV_CHAIN_ID,
                at: 0,
                parent_time: 0,
                now_secs: 100,
                expected_app_hash: TEST_APP_HASH,
                live: true,
                recovery_day: None,
                deterministic: &permissive
            }
        ),
        Validity::Invalid,
        "a block far ahead of this node's clock must not be voted Valid"
    );
    assert_eq!(
        screen(
            &block,
            block.height,
            ScreenCtx {
                chain_id: crate::block::DEV_CHAIN_ID,
                at: 0,
                parent_time: 0,
                now_secs: 10_000,
                expected_app_hash: TEST_APP_HASH,
                live: true,
                recovery_day: None,
                deterministic: &permissive
            }
        ),
        Validity::Valid,
        "the identical block must become Valid once now_secs reaches it"
    );
}

/// A block just within the skew bound is Valid; one second past it is
/// Invalid — the bound is exact, not approximate.
#[test]
fn screen_is_exact_at_the_future_skew_boundary() {
    let now = 1_000;
    let at_bound = Block {
        height: 1,
        time_secs: now + crate::block::MAX_FUTURE_SKEW_SECS,
        app_hash: TEST_APP_HASH,
        txs: Vec::new(),
    };
    assert_eq!(
        screen(
            &at_bound,
            at_bound.height,
            ScreenCtx {
                chain_id: crate::block::DEV_CHAIN_ID,
                at: 0,
                parent_time: 0,
                now_secs: now,
                expected_app_hash: TEST_APP_HASH,
                live: true,
                recovery_day: None,
                deterministic: &permissive
            }
        ),
        Validity::Valid
    );
    let past_bound = Block {
        height: 1,
        time_secs: now + crate::block::MAX_FUTURE_SKEW_SECS + 1,
        app_hash: TEST_APP_HASH,
        txs: Vec::new(),
    };
    assert_eq!(
        screen(
            &past_bound,
            past_bound.height,
            ScreenCtx {
                chain_id: crate::block::DEV_CHAIN_ID,
                at: 0,
                parent_time: 0,
                now_secs: now,
                expected_app_hash: TEST_APP_HASH,
                live: true,
                recovery_day: None,
                deterministic: &permissive
            }
        ),
        Validity::Invalid
    );
}

/// A block that would rewind the clock relative to `parent_time` is
/// Invalid, however plausible it is against this node's own clock.
#[test]
fn screen_rejects_a_block_that_rewinds_before_parent_time() {
    let block = Block { height: 1, time_secs: 50, app_hash: TEST_APP_HASH, txs: Vec::new() };
    assert_eq!(
        screen(
            &block,
            block.height,
            ScreenCtx {
                chain_id: crate::block::DEV_CHAIN_ID,
                at: 0,
                parent_time: 100,
                now_secs: TEST_NOW,
                expected_app_hash: TEST_APP_HASH,
                live: true,
                recovery_day: None,
                deterministic: &permissive
            }
        ),
        Validity::Invalid
    );
    assert_eq!(
        screen(
            &block,
            block.height,
            ScreenCtx {
                chain_id: crate::block::DEV_CHAIN_ID,
                at: 0,
                parent_time: 50,
                now_secs: TEST_NOW,
                expected_app_hash: TEST_APP_HASH,
                live: true,
                recovery_day: None,
                deterministic: &permissive
            }
        ),
        Validity::Valid,
        "an equal timestamp is not a rewind"
    );
}

// --- the bound from below: a halt's days are not run by backdating ----

const DAY: u64 = edet_kernel::constants::EPOCH_SECS;

/// The screen of a node that committed height 4 at `parent_time` and
/// reads `now_secs` on its clock, judging a live proposal for height 5.
fn after_a_halt(parent_time: u64, now_secs: u64) -> ScreenCtx<'static> {
    ScreenCtx { at: 4, parent_time, now_secs, ..test_ctx() }
}

fn empty_block_at(height: u64, time_secs: u64) -> Block {
    Block { height, time_secs, app_hash: TEST_APP_HASH, txs: Vec::new() }
}

/// **The block resuming a halt is dated now, not inside the halt.** The
/// chain stopped at height 4; two days on, a proposer dates height 5 a day
/// after its parent, turning the halt's first day into one the ledger ran.
/// A voter refuses it live; dated now, the same height is taken and both
/// days are paused. A node syncing past the halt takes even the backdated
/// block, had a quorum decided it: a synced block is decided, and refused
/// for its age it would halt that node (`HaltCause::Diverged`) — here
/// handed a context that says live, which a synced value never is.
///
/// Mutation that bites: drop the `time_is_fresh` clause from `screen`;
/// the backdated block is Valid live. Drop `live: false` from
/// `process_synced_value`, or `ctx.live` from the clause; the synced block
/// is Invalid.
#[test]
fn the_block_resuming_a_halt_is_refused_dated_inside_it_and_taken_dated_now() {
    let parent = edet_kernel::constants::epoch_start(20_000) + 3_600;
    let now = parent + 2 * DAY;
    let ctx = after_a_halt(parent, now);
    let backdated = empty_block_at(5, parent + DAY);
    assert_eq!(screen(&backdated, 5, ctx), Validity::Invalid, "a day after its parent, a day behind this voter");
    assert_eq!(screen(&empty_block_at(5, now), 5, ctx), Validity::Valid, "the same height dated now");

    let mut pending = BTreeMap::new();
    let bytes = backdated.encode().unwrap();
    let synced = verdict(
        process_synced_value(
            &mut pending,
            EdetHeight::new(5),
            Round::new(0),
            EdetAddress(0),
            &bytes,
            covered(&bytes),
            ctx,
        ),
        "a synced block a day behind this node",
    );
    assert_eq!(synced.validity, Validity::Valid, "decided, so followed whatever its age");
}

/// **Nor is a halt walked through in small steps.** A block a second after
/// its parent, both a day behind the voter: monotonic, plausible, an
/// ordinary gap, and refused, or proposers holding consecutive heights (a
/// validator's power is that many of them in the rotation) date each block
/// minutes after the last and run the halt's days a block at a time. The
/// bound is on the block's age, never on its gap from the parent.
///
/// Mutation that bites: ask the clause only of a block more than ten
/// minutes after its parent (`block.time_secs - ctx.parent_time > 600`);
/// the small step is Valid.
#[test]
fn a_small_step_inside_a_halt_is_refused_whatever_its_gap() {
    let parent = edet_kernel::constants::epoch_start(20_000) + 3_600;
    let ctx = after_a_halt(parent, parent + 2 * DAY);
    assert_eq!(screen(&empty_block_at(5, parent + 1), 5, ctx), Validity::Invalid, "a second after its parent");
    assert_eq!(screen(&empty_block_at(5, parent), 5, ctx), Validity::Invalid, "nor at the parent's own second");
}

/// **A recovered chain's first block is dated on or after the recovery's
/// day, asked of a live proposal alone.** A recovery dated three terms
/// past its halt, with the voters' clocks still at the halt, founds
/// nothing: height 1 dated inside any earlier day is refused live, the
/// same height dated on the day is taken, a synced one is followed
/// whatever its date, a chain no recovery founded asks nothing, and a
/// block above height 1 follows its parent's date only.
///
/// Mutation that bites: drop the `recovery_day` clause from `screen`; the
/// block dated the day before is Valid live. Drop `ctx.live` from it; the
/// synced block is Invalid. Read `<=` for `<`; the block dated the
/// recovery's own first second is refused.
#[test]
fn a_recovered_chains_first_block_is_refused_live_dated_before_the_recovery_day() {
    let halt = 20_000;
    let day = halt + 91;
    let recovered =
        ScreenCtx { recovery_day: Some(day), now_secs: edet_kernel::constants::epoch_start(halt), ..test_ctx() };
    let early = empty_block_at(1, edet_kernel::constants::epoch_start(halt) + 5);
    assert_eq!(screen(&early, 1, recovered), Validity::Invalid, "dated at the halt, 91 days before the recovery");
    let eve = empty_block_at(1, edet_kernel::constants::epoch_start(day) - 1);
    assert_eq!(screen(&eve, 1, recovered), Validity::Invalid, "a second before the recovery's day opens");
    let ahead = ScreenCtx { now_secs: edet_kernel::constants::epoch_start(day), ..recovered };
    let opening = empty_block_at(1, edet_kernel::constants::epoch_start(day));
    assert_eq!(screen(&opening, 1, ahead), Validity::Valid, "the recovery's own first second");
    assert_eq!(screen(&early, 1, ScreenCtx { recovery_day: None, ..recovered }), Validity::Valid, "no recovery");
    let mut pending = BTreeMap::new();
    let synced = verdict(
        process_synced_value(
            &mut pending,
            EdetHeight::new(1),
            Round::new(0),
            EdetAddress(0),
            &early.encode().unwrap(),
            covered(&early.encode().unwrap()),
            ScreenCtx { live: false, ..recovered },
        ),
        "a synced first block",
    );
    assert_eq!(synced.validity, Validity::Valid, "decided, so followed whatever its date");
    let second = empty_block_at(2, edet_kernel::constants::epoch_start(halt) + 6);
    assert_eq!(screen(&second, 2, ScreenCtx { at: 1, ..recovered }), Validity::Valid, "height 2 asks the date of none");
}

/// The bound is exact: a block `MAX_PAST_SKEW_SECS` behind the voter is
/// taken, a second more is refused.
///
/// Mutation that bites: `>` for `>=` in `block::time_is_fresh`; the block
/// at the bound is refused.
#[test]
fn screen_is_exact_at_the_past_skew_boundary() {
    let now = 1_000_000;
    let ctx = after_a_halt(0, now);
    let at_bound = empty_block_at(5, now - crate::block::MAX_PAST_SKEW_SECS);
    assert_eq!(screen(&at_bound, 5, ctx), Validity::Valid);
    let past_bound = empty_block_at(5, now - crate::block::MAX_PAST_SKEW_SECS - 1);
    assert_eq!(screen(&past_bound, 5, ctx), Validity::Invalid);
}

/// **A value held never turns invalid by waiting; one never held is judged
/// by its age.** A proposal taken fresh is re-proposed in round 5 an hour
/// on, past the window, and its holder takes it unscreened, so a round
/// dragging on never strands the validators that hold the value. A voter
/// that never held it, judging it an hour after it was proposed, refuses
/// it unless a polka stands behind it (the case below this one): the cost
/// the bound carries, named in §Security.
///
/// Mutation that bites: drop the `known` shortcut in
/// `reassemble_proposal_part`; the holder refuses its own value an hour on.
#[test]
fn a_value_held_is_taken_however_late_it_comes_again_and_judged_by_its_age_where_not_held() {
    let made = 1_000_000;
    let block = empty_block_at(1, made);
    let fresh = ScreenCtx { now_secs: made, ..test_ctx() };
    let hour_on = ScreenCtx { now_secs: made + 3_600, ..test_ctx() };

    let (mut assembling, mut holder) = (open_streams(), BTreeMap::new());
    let first = stream_from_at(&mut assembling, &mut holder, 1, 0, &block, fresh).expect("it completes");
    assert_eq!(first.validity, Validity::Valid, "taken fresh");
    let again = stream_from_at(&mut assembling, &mut holder, 1, 5, &block, hour_on).expect("it completes");
    assert_eq!(again.validity, Validity::Valid, "re-proposed an hour on to a node that holds it");

    let (mut elsewhere, mut stranger) = (open_streams(), BTreeMap::new());
    let late = stream_from_at(&mut elsewhere, &mut stranger, 1, 5, &block, hour_on).expect("it completes");
    assert_eq!(late.validity, Validity::Invalid, "never held, judged an hour after it was proposed");
    assert!(stranger.is_empty(), "and kept out of what this node holds");
}

/// **A value more than two thirds of the power prevoted is taken past its
/// age, on the polka this node's own vote keeper holds and on nothing
/// less.** A validator away while a value was proposed has never held it,
/// and an hour on it is the re-proposal of a value the others locked: the
/// polka stands for it at the round the stream names, found in the keeper
/// (`PartStreams::justify`), and only then is the age set aside.
///
/// Not the keeper's word for a round, a value or a height other than the
/// stream's; not a stream that names no polka, whatever the keeper holds
/// for the value (its proposal may be a fresh one); not a block refused for
/// any other reason.
///
/// Mutation that bites: `justified` always false in
/// `reassemble_proposal_part` (the second case is Invalid); `polka_holds`
/// keyed on the value and the height alone (another round is Valid), or on
/// the value and the round alone (another height is Valid); the age waived
/// by returning `Valid` before the rest of the screen (the block naming
/// another parent is Valid).
#[test]
fn a_value_never_held_is_taken_past_its_age_on_a_polka_the_vote_keeper_holds_and_on_nothing_less() {
    let made = 1_000_000;
    let block = empty_block_at(1, made);
    let id = EdetValue::from_block(block.clone()).unwrap().id;
    let hour_on = ScreenCtx { now_secs: made + 3_600, ..test_ctx() };
    let polka = Round::new(3);
    let judged = |found: &[(u64, Round, EdetValueId)], names: Round, ctx: ScreenCtx<'_>| {
        let (mut assembling, mut pending) = (open_streams(), BTreeMap::new());
        for &(height, round, id) in found {
            assembling.justify(height, round, id);
        }
        let answer = stream_reproposal(&mut assembling, &mut pending, 1, 5, names, &block, ctx).expect("it completes");
        (answer.validity, pending.contains_key(&id))
    };

    assert_eq!(judged(&[], polka, hour_on), (Validity::Invalid, false), "no polka found: judged by its age");
    assert_eq!(judged(&[(1, polka, id)], polka, hour_on), (Validity::Valid, true), "the polka stands at round 3");
    for (what, found) in [
        ("another round", (1, Round::new(2), id)),
        ("another value", (1, polka, EdetValueId([9; 32]))),
        ("another height", (2, polka, id)),
    ] {
        assert_eq!(judged(&[found], polka, hour_on), (Validity::Invalid, false), "a polka for {what}");
    }
    assert_eq!(
        judged(&[(1, polka, id)], Round::Nil, hour_on),
        (Validity::Invalid, false),
        "a stream naming no polka is a fresh proposal, whatever the keeper holds for its value"
    );
    let elsewhere = ScreenCtx { expected_app_hash: [0x99; 32], ..hour_on };
    assert_eq!(
        judged(&[(1, polka, id)], polka, elsewhere),
        (Validity::Invalid, false),
        "only the age is set aside: a block that names another parent is refused"
    );
    let fresh = ScreenCtx { now_secs: made, ..test_ctx() };
    assert_eq!(judged(&[], polka, fresh), (Validity::Valid, true), "a fresh value needs no polka");
}

/// **A polka sets aside the age and not a recovered chain's first day.**
/// Height 1 of a chain recovered from `day`, dated the second before the
/// day opens, re-proposed an hour on with the polka the vote keeper holds
/// for it: refused, as it is refused fresh. The check is the block's date
/// against the genesis, so no honest voter prevoted it and no honest polka
/// stands behind it. The same polka takes the block dated on the day.
///
/// Mutation that bites: hand the polka-backed value the screen with `live`
/// set aside (`ScreenCtx { live: false, ..ctx }`) in
/// `reassemble_proposal_part`; the block dated the eve is Valid.
#[test]
fn a_polka_sets_aside_the_age_and_not_a_recovered_chains_first_day() {
    let day = 20_091;
    let opens = edet_kernel::constants::epoch_start(day);
    let polka = Round::new(3);
    let judged = |made: u64| {
        let block = empty_block_at(1, made);
        let id = EdetValue::from_block(block.clone()).unwrap().id;
        let hour_on = ScreenCtx { recovery_day: Some(day), now_secs: made + 3_600, ..test_ctx() };
        let (mut assembling, mut pending) = (open_streams(), BTreeMap::new());
        assembling.justify(1, polka, id);
        let answer =
            stream_reproposal(&mut assembling, &mut pending, 1, 5, polka, &block, hour_on).expect("it completes");
        (answer.validity, pending.contains_key(&id))
    };
    assert_eq!(judged(opens - 1), (Validity::Invalid, false), "dated the eve of the recovery's day");
    assert_eq!(judged(opens), (Validity::Valid, true), "dated the recovery's own first second");
}

/// **Only a re-proposal of a value this node does not hold asks the vote
/// keeper**, and only at the transport's `Fin`, which closes the stream:
/// not a fresh proposal, not a polka of its own round or after it, not
/// another height than the one being decided, not a value this node voted
/// for (it is never asked its age), not a stream another source opened.
///
/// Mutation that bites: drop `!held` (a value held asks); drop the
/// `pol_round < round` clause (the stream naming its own round asks); drop
/// the `StreamContent::Fin` test (the opening part asks).
#[test]
fn only_the_closing_part_of_a_reproposal_of_a_value_not_held_asks_the_vote_keeper() {
    let block = empty_block_at(1, 1_000_000);
    let value = EdetValue::from_block(block.clone()).unwrap();
    let held = {
        let mut held = BTreeMap::new();
        held.insert(
            value.id,
            PendingValue {
                round: Round::new(0),
                valid_round: Round::Nil,
                proposer: EdetAddress(1),
                block: block.clone(),
            },
        );
        held
    };
    // What the node asks of the transport's last part of a stream opened
    // by source 1 at `round` naming `pol_round`.
    let asks = |round: u32, pol_round: Round, at: u64, source: u8, holds: &BTreeMap<_, _>| {
        let mut parts =
            stream_value(EdetAddress(1), EdetHeight::new(1), Round::new(round), pol_round, &block, value.id);
        let (fin, init) = (parts.pop().unwrap(), parts[0].clone());
        let (mut assembling, mut scratch) = (open_streams(), BTreeMap::new());
        for part in parts {
            reassemble_proposal_part(&mut assembling, &mut scratch, test_peer(1), part, test_ctx());
        }
        assert!(
            assembling.reproposal_closing(test_peer(source), &init, at, holds).is_none(),
            "the opening part closes nothing"
        );
        assembling.reproposal_closing(test_peer(source), &fin, at, holds)
    };
    let none = BTreeMap::new();
    let polka = Round::new(3);
    assert_eq!(asks(5, polka, 0, 1, &none), Some((1, polka, value.id)), "a re-proposal at round 5 of a value not held");
    assert_eq!(asks(5, Round::Nil, 0, 1, &none), None, "a fresh proposal names no polka");
    assert_eq!(asks(3, polka, 0, 1, &none), None, "a polka of its own round is no polka before it");
    assert_eq!(asks(5, polka, 1, 1, &none), None, "not the height being decided");
    assert_eq!(asks(5, polka, 0, 2, &none), None, "another source's stream");
    assert_eq!(asks(5, polka, 0, 1, &held), None, "a value this node voted for is never asked its age");
}

/// **A source buys a bounded number of readings of the vote keeper a
/// height**, `POLKA_ASKS_PER_SOURCE` and one more for every round this node
/// has started there, each source its own: a stream a few bytes long is
/// enough to ask for one, and the keeper is the consensus actor's state
/// cloned.
///
/// Mutation that bites: drop the allowance from `reproposal_closing`; the
/// source asks past it. Drop the `asked` line from `evict_decided`; the
/// readings of a settled height are kept.
#[test]
fn a_source_buys_a_bounded_number_of_readings_of_the_vote_keeper_a_height() {
    let block = empty_block_at(1, 1_000_000);
    let value = EdetValue::from_block(block.clone()).unwrap();
    let (mut assembling, mut scratch) = (open_streams(), BTreeMap::new());
    let none = BTreeMap::new();
    // A re-proposal at `round` naming the polka of round 3, closed by
    // `source`'s transport `Fin`.
    let mut asks = |assembling: &mut PartStreams, source: u8, round: u32| {
        let mut parts =
            stream_value(EdetAddress(1), EdetHeight::new(1), Round::new(round), Round::new(3), &block, value.id);
        let fin = parts.pop().unwrap();
        for part in parts {
            reassemble_proposal_part(assembling, &mut scratch, test_peer(source), part, test_ctx());
        }
        assembling.reproposal_closing(test_peer(source), &fin, 0, &none).is_some()
    };
    for round in 4..4 + POLKA_ASKS_PER_SOURCE as u32 {
        assert!(asks(&mut assembling, 1, round), "round {round}: inside the allowance");
    }
    assert!(!asks(&mut assembling, 1, 20), "past the allowance");
    assert!(asks(&mut assembling, 2, 20), "another source's allowance is its own");
    assembling.started(1, Round::new(20));
    assert!(asks(&mut assembling, 1, 21), "a round started buys another");
    assembling.evict_decided(1);
    assert!(assembling.asked.is_empty(), "a commit forgets the readings bought for the heights it settled");
}

/// A commit forgets the polkas it found for the heights it settled, and
/// none for a height still being decided.
///
/// Mutation that bites: drop the `justified` line from `evict_decided`.
#[test]
fn a_commit_forgets_the_polkas_of_the_heights_it_settled() {
    let (id, round) = (EdetValueId([4; 32]), Round::new(1));
    let mut assembling = open_streams();
    assembling.justify(2, round, id);
    assembling.justify(3, round, id);
    assembling.evict_decided(2);
    assert!(!assembling.polka_holds(2, round, &id), "height 2 is settled");
    assert!(assembling.polka_holds(3, round, &id), "height 3 is still ahead");
}

/// The core property at the screen layer — a block whose `app_hash`
/// does not match what this validator expects is voted Invalid, which is
/// what stops an honest validator from ever certifying a block a diverged
/// (or lying) proposer built on top of a different state than this node's
/// own.
#[test]
fn screen_rejects_a_mismatched_app_hash() {
    let block = Block { height: 1, time_secs: 30, app_hash: [0x11; 32], txs: Vec::new() };
    assert_eq!(
        screen(
            &block,
            block.height,
            ScreenCtx {
                chain_id: crate::block::DEV_CHAIN_ID,
                at: 0,
                parent_time: 0,
                now_secs: TEST_NOW,
                expected_app_hash: [0x22; 32],
                live: true,
                recovery_day: None,
                deterministic: &permissive
            }
        ),
        Validity::Invalid,
        "a block whose app_hash doesn't match what this validator expects must not be voted Valid"
    );
    assert_eq!(
        screen(
            &block,
            block.height,
            ScreenCtx {
                chain_id: crate::block::DEV_CHAIN_ID,
                at: 0,
                parent_time: 0,
                now_secs: TEST_NOW,
                expected_app_hash: [0x11; 32],
                live: true,
                recovery_day: None,
                deterministic: &permissive
            }
        ),
        Validity::Valid,
        "the identical block is Valid once its app_hash matches"
    );
}

/// The backstop is still a backstop: even if a Byzantine quorum decided a
/// forged block AND this node somehow held it, the commit path refuses.
#[test]
fn the_commit_path_still_refuses_a_forged_block_independently_of_the_screen() {
    let mut replica = Replica::new(founded_state(2));
    assert!(
        replica.commit_block(&forged_block(1)).is_err(),
        "commit_block must reject a forged block regardless of what any pre-vote screen did",
    );
    assert!(
        replica.commit_block(&unsigned_block(1)).is_err(),
        "commit_block must reject an unsigned non-crank transaction too",
    );
    assert_eq!(replica.height, 0, "nothing may be applied from a rejected block");
}

// --- a restart holds only the cached blocks it would vote for ---------

/// **A restart holds only the cached blocks it would vote for unasked, and
/// names each one it drops**: a value held is voted for without being
/// judged again, so a cache copied in by hand or left behind is judged at
/// boot as a vote judges a value, its age aside. The node's own block
/// passes; a block claiming another chain's state, one carrying an amount
/// that is not a number, one whose signatures were never made, one naming
/// another height than its cache, and a whole cache left by an earlier
/// height are each dropped with a line naming the value and why.
///
/// Mutation that bites: keep every block of the cache whose height is the
/// cache's (the reload this replaced): the foreign, the non-finite and the
/// forged blocks are held, and the stale cache too. Drop the app-hash
/// check from `unheld_refusal`: the foreign block is still dropped, by the
/// screen, and its line no longer names the commitment it claims.
#[test]
fn a_restart_holds_only_the_cached_blocks_it_would_vote_for_and_names_each_it_drops() {
    let ctx = ScreenCtx { live: false, ..test_ctx() };
    let own = sample_block(1);
    let foreign = Block { app_hash: [0x13; 32], ..sample_block(1) };
    let stx = crate::block::sign_tx(
        crate::block::DEV_CHAIN_ID,
        edet_state::Tx::DeclareSeed { member: 0, seed: f64::NAN },
        crate::block::counter_nonce(1),
        30,
        &[dev_secret(0)],
    )
    .expect("sign");
    let not_a_number = Block { txs: vec![stx], ..sample_block(1) };
    let forged = forged_block(1);
    let elsewhere = sample_block(2);
    let id = |b: &Block| EdetValueId(b.hash().unwrap());
    let cache = vec![own.clone(), foreign.clone(), not_a_number.clone(), forged.clone(), elsewhere.clone()];
    let (kept, dropped) = reload_undecided(Some((1, cache)), ctx);
    assert_eq!(kept.iter().map(|v| v.id).collect::<Vec<_>>(), vec![id(&own)], "only the node's own block is held");
    let line = |b: &Block| {
        dropped
            .iter()
            .find(|l| l.contains(&format!("value {}", id(b))))
            .cloned()
            .unwrap_or_else(|| panic!("no line names {}: {dropped:?}", id(b)))
    };
    assert!(line(&foreign).contains(&format!("claims app hash {}", crate::block::hex32(&[0x13; 32]))));
    assert!(line(&not_a_number).contains("not a finite number"));
    assert!(line(&forged).contains("screen refuses it"));
    assert!(line(&elsewhere).contains("a block for height 2, held for height 1"));
    assert_eq!(dropped.len(), 4, "one line each: {dropped:?}");

    let (kept, dropped) = reload_undecided(Some((3, vec![sample_block(3)])), ctx);
    assert!(kept.is_empty(), "a cache left by another height holds nothing");
    assert_eq!(dropped.len(), 1);
    assert!(dropped[0].contains("it is for height 3, and this node is deciding height 1"), "{dropped:?}");
    assert_eq!(reload_undecided(None, ctx), (Vec::new(), Vec::new()), "no cache, nothing to say");
}
