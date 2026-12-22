//! Tests of synced values, the polka reading, and the validator set live at a height.

use std::collections::BTreeMap;
use std::time::Duration;

use bytes::Bytes;
use malachitebft_app_channel::app::engine::consensus::state_dump::types::VotePerRound;
use malachitebft_app_channel::app::engine::host::SyncedValueOutcome;
use malachitebft_app_channel::app::types::sync::RawDecidedValue;
use malachitebft_core_types::{
    Context, ExtendedCommitCertificate, NilOrVal, Round, SignedVote, ThresholdParam, ValidatorSet as _, Validity,
    VoteExtensions,
};

use edet_state::State;

use crate::block::{dev_secret, pubkey_of, Block, SignedTx};
use crate::engine_context::{EdetAddress, EdetContext, EdetHeight, EdetSignature, EdetValue, EdetValueId};
use crate::engine_malachite::screen::ScreenCtx;
use crate::engine_malachite::sync::{next_validator_set, polka_held, polka_in, process_synced_value, promote_deferred};
use crate::replica::Replica;

use super::{
    certificate_from, commit_all, covered, forged_block, founded_state, named_key, open_streams, permissive,
    registering, sample_block, stream_from_at, test_ctx, unsigned, verdict, TEST_APP_HASH, TEST_NOW,
};

/// **A sync response names its own heights, and this node's height
/// arithmetic must survive whatever it names.** Upstream increments from a
/// response's `start_height` (`end_height`, the contiguity walk); the
/// pinned revision compares that start with the request first, but a
/// plain `+` turns any path that does not into a panicked actor under the
/// release profile's `overflow-checks`, and a node whose sync actor is
/// gone never catches up again. This walks a response at `u64::MAX`.
#[test]
fn a_sync_response_at_the_last_height_is_walked_without_overflowing() {
    use malachitebft_core_types::Height as _;
    let top = EdetHeight::new(u64::MAX);
    let value = |h| RawDecidedValue {
        value_bytes: Bytes::new(),
        certificate: ExtendedCommitCertificate::from_commit_certificate_and_extensions(
            certificate_from(h, Round::new(0), EdetValueId([1; 32]), &[]),
            VoteExtensions::default(),
        ),
    };
    let response = malachitebft_sync::ValueResponse::new(top, vec![value(top), value(top)]);
    let end = response.end_height().expect("two values");
    let mut current = response.start_height;
    for v in &response.values {
        assert_eq!(v.certificate.height, current);
        current = current.increment();
    }
    assert_eq!((end, current), (top, top), "saturated; the range check then refuses it");
}

// --- ProcessSyncedValue ---------------------------------------------

#[test]
fn process_synced_value_decodes_a_valid_block_and_rejects_garbage() {
    let block = sample_block(9);
    let bytes = block.encode().unwrap();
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
        "a validly encoded block must decode",
    );
    assert_eq!(proposed.height, EdetHeight::new(9));
    assert_eq!(proposed.value.block.height, 9);
    assert_eq!(pending.len(), 1);

    let garbage = process_synced_value(
        &mut pending,
        EdetHeight::new(9),
        Round::new(0),
        EdetAddress(1),
        b"not a block",
        covered(b"not a block"),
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
    );
    assert!(
        matches!(garbage, SyncedValueOutcome::PeerFault),
        "undecodable bytes are the serving peer's fault, which sync answers by asking another: {garbage:?}"
    );
    assert_eq!(pending.len(), 1, "and nothing enters `pending`");
}

/// **Bytes the certificate does not decide are the serving peer's fault.**
/// A peer can serve a real certificate (any certificate is public) beside
/// the bytes of another block that would pass the screen on its own; judged,
/// that block would be voted for as the decided one. Here a valid block of
/// height 9 arrives beside a certificate naming another value: `PeerFault`,
/// and `pending` stays empty.
///
/// Mutation that bites: drop the id comparison in `process_synced_value`
/// and the block is judged `Valid` and held.
#[test]
fn a_synced_value_its_certificate_does_not_decide_is_the_peers_fault() {
    let bytes = sample_block(9).encode().unwrap();
    let mut pending = BTreeMap::new();
    let outcome = process_synced_value(
        &mut pending,
        EdetHeight::new(9),
        Round::new(0),
        EdetAddress(1),
        &bytes,
        EdetValueId([7; 32]),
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
    );
    assert_ne!(covered(&bytes), EdetValueId([7; 32]), "the certificate names another value");
    assert!(
        matches!(outcome, SyncedValueOutcome::PeerFault),
        "a block the certificate does not decide is the serving peer's fault: {outcome:?}"
    );
    assert!(pending.is_empty(), "and nothing enters `pending`");
}

/// **Sync pipelines, and a value about a height this node has not reached
/// must not be judged against the parent state it does hold.**
///
/// A node at height 1 asks for 2 and 3 in one breath; the answer to 3
/// arrives while its state is still at 1. Screened against the current
/// `app_hash` that block is Invalid — and sync does not re-request a
/// height it has already answered, so the node stops there for good.
/// Measured on four loopback validators: one sat at `height.tip=2
/// height.sync=3` while its peers reached 21, asking for 4, 5, 6, 7 and
/// using none of them.
///
/// Mutation that bites: screen every synced value with the full `screen`.
/// This block then reads Invalid and the pipelined catch-up dies.
#[test]
fn a_synced_value_for_a_height_past_the_next_one_is_not_judged_on_this_state() {
    let bytes = sample_block(9).encode().unwrap();
    let ctx = |at: u64| ScreenCtx {
        chain_id: crate::block::DEV_CHAIN_ID,
        at,
        parent_time: 0,
        now_secs: TEST_NOW,
        // The parent this node holds is NOT block 9's parent, so this is
        // the wrong hash to judge block 9 by — which is exactly the
        // situation, not a contrivance.
        expected_app_hash: [0x99; 32],
        live: true,
        recovery_day: None,
        deterministic: &|_: &Block| false,
    };

    let mut pending = BTreeMap::new();
    let ahead = verdict(
        process_synced_value(
            &mut pending,
            EdetHeight::new(9),
            Round::new(0),
            EdetAddress(1),
            &bytes,
            covered(&bytes),
            ctx(5),
        ),
        "it decodes",
    );
    assert_eq!(
        ahead.validity,
        Validity::Valid,
        "a value four heights ahead is screened on what a certificate cannot make true, not on a parent this \
         node does not have"
    );

    // And at the NEXT height the full screen applies, because there the
    // parent is by construction the one this node holds.
    let mut pending = BTreeMap::new();
    let next = verdict(
        process_synced_value(
            &mut pending,
            EdetHeight::new(9),
            Round::new(0),
            EdetAddress(1),
            &bytes,
            covered(&bytes),
            ctx(8),
        ),
        "it decodes",
    );
    assert_eq!(next.validity, Validity::Invalid, "the app hash is checkable here, and it does not match");
}

/// What the relaxed screen does NOT relax: a certificate does not make an
/// unsigned transaction authentic, however far ahead the block is.
#[test]
fn a_synced_value_ahead_still_has_its_transactions_verified() {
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
        "it decodes",
    );
    assert_eq!(proposed.validity, Validity::Invalid);
    assert!(pending.is_empty());
}

fn prevote_of(round: u32, value: NilOrVal<EdetValueId>, from: u64) -> (Round, SignedVote<EdetContext>) {
    let round = Round::new(round);
    let vote = EdetContext::default().new_prevote(EdetHeight::new(1), round, value, EdetAddress(from));
    (round, SignedVote::new(vote, EdetSignature([0; 64])))
}

/// **A polka is more than two thirds of the power's prevotes for the value
/// at the round**, read off the weights the keeper tallied: the engine's
/// own quorum, not a count; nil prevotes, another value, another round and
/// a round the keeper holds nothing for are none.
///
/// Mutation that bites: `weight >= total` for `is_met` (or any threshold
/// but the engine's): two of four is a polka; count nil prevotes with the
/// value's: round 5 is a polka.
#[test]
fn a_polka_is_more_than_two_thirds_of_the_power_prevoting_the_value_at_the_round() {
    let (id, other) = (EdetValueId([7; 32]), EdetValueId([8; 32]));
    let val = NilOrVal::Val;
    let mut keeper: BTreeMap<Round, VotePerRound<EdetContext>> = BTreeMap::new();
    for (round, vote) in [
        prevote_of(2, val(id), 0),
        prevote_of(2, val(id), 1),
        prevote_of(2, val(id), 2),
        prevote_of(3, val(id), 0),
        prevote_of(3, val(id), 1),
        prevote_of(4, val(id), 0),
        prevote_of(4, val(other), 1),
        prevote_of(4, val(other), 2),
        prevote_of(5, val(id), 0),
        prevote_of(5, val(id), 1),
        prevote_of(5, NilOrVal::Nil, 2),
    ] {
        assert!(keeper.entry(round).or_default().add(vote, 1, false).is_ok());
    }
    let quorum = ThresholdParam::TWO_F_PLUS_ONE;
    assert!(polka_in(&keeper, quorum, 4, Round::new(2), &id), "three of four");
    assert!(!polka_in(&keeper, quorum, 4, Round::new(3), &id), "two of four is not more than two thirds");
    assert!(!polka_in(&keeper, quorum, 4, Round::new(4), &id), "split between two values");
    assert!(!polka_in(&keeper, quorum, 4, Round::new(5), &id), "a nil prevote is not the value's");
    assert!(!polka_in(&keeper, quorum, 4, Round::new(2), &other), "another value");
    assert!(!polka_in(&keeper, quorum, 4, Round::new(9), &id), "a round the keeper holds nothing for");
}

/// **A vote keeper that cannot be asked is no polka, and the wait for it
/// ends.** The consensus actor can be waiting on this loop for the reply
/// to `StartedRound` while this loop waits on its dump: the wait is
/// bounded, and a closed channel is no wait at all.
///
/// Mutation that bites: drop the `tokio::time::timeout` from
/// `polka_held`; the silent keeper is waited on for ever (the outer bound
/// here fails the test instead of hanging it).
#[tokio::test]
async fn a_vote_keeper_that_cannot_be_asked_is_no_polka_and_the_wait_ends() {
    let id = EdetValueId([7; 32]);
    let bound = Duration::from_secs(10);
    let (closed, gone) = tokio::sync::mpsc::channel(1);
    drop(gone);
    let asked = tokio::time::timeout(bound, polka_held(&closed, 1, Round::new(0), &id, bound)).await;
    assert_eq!(asked, Ok(false), "no consensus to ask");
    let (silent, _listening) = tokio::sync::mpsc::channel(1);
    let asked =
        tokio::time::timeout(bound, polka_held(&silent, 1, Round::new(0), &id, Duration::from_millis(50))).await;
    assert_eq!(asked, Ok(false), "a keeper that never answers is waited on for the bound and no longer");
}

/// **A held proposal is judged by its age when its parent commits**, not
/// when it arrived: a proposal for the height after next is held unjudged,
/// and promoted once its parent commits it is taken within the window of
/// the clock then and dropped past it — never answered Invalid, so no
/// verdict on it stands at that height before the vote.
///
/// Mutation that bites: drop the `time_is_fresh` clause from `screen`; the
/// proposal promoted a second past the window is kept.
#[test]
fn a_held_proposal_is_judged_by_its_age_when_its_parent_commits() {
    let made = 1_000_000;
    let block = Block { height: 2, time_secs: made, app_hash: TEST_APP_HASH, txs: Vec::new() };
    let id = EdetValue::from_block(block.clone()).unwrap().id;
    let window = crate::block::MAX_PAST_SKEW_SECS;
    for (wait, kept) in [(window, true), (window + 1, false)] {
        let (mut assembling, mut pending) = (open_streams(), BTreeMap::new());
        let early = ScreenCtx { now_secs: made, ..test_ctx() };
        assert!(stream_from_at(&mut assembling, &mut pending, 1, 0, &block, early).is_none(), "held");
        let committed = ScreenCtx { at: 1, now_secs: made + wait, ..test_ctx() };
        assert_eq!(promote_deferred(&mut assembling, &mut pending, 2, committed), kept, "{wait} s on");
        assert_eq!(pending.contains_key(&id), kept);
        assert!(assembling.deferred.is_empty(), "taken or dropped, never left");
    }
}

/// **A validator readmitted after changing its key outside the set is
/// named with the key the ledger holds**, by a node that has run all along
/// and by one that resumed from a snapshot alike. A per-height key record
/// written only when a SITTING validator rotates keeps the old key in its
/// last full map: the long-running node names the key the member replaced,
/// possibly because it leaked, the resumed one the new key, and two honest
/// nodes verify votes against different sets.
#[test]
fn a_validator_readmitted_after_changing_its_key_outside_the_set_is_named_with_the_ledgers_key() {
    use edet_state::types::ProposalKind;
    let mut a = Replica::new(founded_state(4));
    let (s0, s3) = (crate::block::dev_consensus_secret(40), crate::block::dev_consensus_secret(43));
    let k3 = pubkey_of(&s3);
    // A sitting validator changes its key: every other validator's key is
    // recorded beside it, 3's old one included.
    let register0 = registering(&a.state, 0, &s0);
    commit_all(&mut a, vec![unsigned(1, register0, 0)]);
    commit_all(
        &mut a,
        vec![
            unsigned(
                2,
                edet_state::Tx::Propose { author: 0, kind: ProposalKind::ValidatorPower { member: 3, power: 0 } },
                0,
            ),
            unsigned(3, edet_state::Tx::Assent { member: 0, proposal: 0 }, 0),
            unsigned(4, edet_state::Tx::Assent { member: 1, proposal: 0 }, 1),
            unsigned(5, edet_state::Tx::Assent { member: 2, proposal: 0 }, 2),
        ],
    );
    assert!(!a.state.validators.contains_key(&3), "fixture: 3 has left the set");
    let register3 = registering(&a.state, 3, &s3);
    commit_all(&mut a, vec![unsigned(6, register3, 3)]);
    commit_all(
        &mut a,
        vec![
            unsigned(
                7,
                edet_state::Tx::Propose { author: 0, kind: ProposalKind::ValidatorPower { member: 3, power: 1 } },
                0,
            ),
            unsigned(8, edet_state::Tx::Assent { member: 0, proposal: 1 }, 0),
            unsigned(9, edet_state::Tx::Assent { member: 1, proposal: 1 }, 1),
            unsigned(10, edet_state::Tx::Assent { member: 2, proposal: 1 }, 2),
        ],
    );
    assert!(a.state.validators.contains_key(&3), "fixture: 3 is back");

    let running = next_validator_set(&a).expect("the running node builds a set");
    let resumed = Replica::new(a.state.clone());
    let resumed = next_validator_set(&resumed).expect("the resumed node builds a set");
    assert_eq!(named_key(&running, 3), Some(k3), "the running node names the key the ledger holds");
    assert_eq!(named_key(&resumed, 3), Some(k3), "and so does a node that resumed from this state");
}

/// **A validator set changed at an epoch boundary reaches consensus as one
/// changed by an assent in a block does.** Five founders validate; 3 has
/// signed nothing for twelve terms, and a proposal removing 4 carries on
/// 75,000 of the 100,000 live seed by 3's silence alone, its three terms
/// up at the next day. An empty block dated that day enacts it at the
/// boundary (`apply::wait_on_silence`), inside `begin_block`; a replica
/// where 3 assents in a block at the same height enacts it there. Both
/// name the same set for the next height, the one consensus starts it
/// with (`next_validator_set`), as the set is read off the ledger the
/// block left and nothing kept beside it.
///
/// Mutation that bites: drop `wait_on_silence` from `apply::sweep_cranks`;
/// the empty block leaves five validators.
#[test]
fn a_validator_set_changed_at_a_boundary_reaches_consensus_as_one_changed_in_a_block() {
    use edet_state::types::{Proposal, ProposalKind};
    let day = 1_000u64;
    let wait = edet_kernel::constants::LEVY_FRANCHISE_TERMS * State::default().params.min_maturity_epochs;
    let scene = |waits: bool| {
        let mut st = founded_state(5);
        st.epoch = day;
        st.last_begin_secs = edet_kernel::constants::epoch_start(day);
        for id in 0..5u64 {
            st.members.get_mut(&id).expect("a founder").last_signed_epoch = if id == 3 { 1 } else { day - 10 };
        }
        assert!(st.vote_lapsed(3) && !st.vote_lapsed(4), "fixture: 3 is silent, 4 is not");
        st.proposals.insert(
            0,
            Proposal {
                id: 0,
                kind: ProposalKind::ValidatorPower { member: 4, power: 0 },
                author: 0,
                assents: [0u64, 1, 2].into_iter().collect(),
                enacted: false,
                opened_epoch: day - wait,
                waits_from: waits.then_some(day + 1 - wait),
            },
        );
        st.next_proposal = 1;
        Replica::new(st)
    };
    let next_day = edet_kernel::constants::epoch_start(day + 1);
    let commit = |r: &mut Replica, txs: Vec<SignedTx>| {
        let block = Block { height: r.height + 1, time_secs: next_day, app_hash: r.app_hash(), txs };
        let outcomes = r.commit_block_unchecked(&block).expect("the block commits");
        assert!(outcomes.iter().all(|o| o.is_ok()), "{outcomes:?}");
    };

    let mut boundary = scene(true);
    assert_eq!(next_validator_set(&boundary).expect("a set").count(), 5);
    commit(&mut boundary, Vec::new());
    assert_eq!(boundary.state.epoch, day + 1);
    assert!(boundary.state.proposals[&0].enacted, "the empty block's boundary enacted it");

    let mut assent = scene(false);
    let tx = SignedTx {
        tx: edet_state::Tx::Assent { member: 3, proposal: 0 },
        nonce: crate::block::counter_nonce(1),
        not_after_epoch: day + 5,
        signers: vec![pubkey_of(&dev_secret(3))],
        signatures: vec![],
    };
    commit(&mut assent, vec![tx]);
    assert!(assent.state.proposals[&0].enacted, "3's assent enacted it in the block");

    let (by_boundary, by_assent) = (
        next_validator_set(&boundary).expect("the boundary's set builds"),
        next_validator_set(&assent).expect("the assent's set builds"),
    );
    assert_eq!(by_boundary.count(), 4, "4 is out of the set consensus starts the next height with");
    assert!(named_key(&by_boundary, 4).is_none());
    assert_eq!(boundary.live_validator_set(), assent.live_validator_set(), "the same keys and powers");
    for id in 0..4u64 {
        assert_eq!(named_key(&by_boundary, id), named_key(&by_assent, id), "member {id}");
    }
}

/// **A node that stopped between writing a block and anything after it
/// comes back on the set its replayed ledger holds.** The block that changes
/// the set is fsynced first; any record of the set written after it and
/// read back at open in place of the replay leaves a node that dies between
/// the two verifying every later height against the set that block
/// replaced.
#[test]
fn a_node_that_stops_right_after_writing_a_block_resumes_on_the_set_that_block_left() {
    let dir = std::env::temp_dir().join(format!("edet-test-set-after-crash-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // Member 3 asked to leave long enough ago that its exit falls due
    // (`apply::exit`): the `Exit` below is the second act.
    let genesis = || {
        let mut st = founded_state(4);
        st.members.get_mut(&3).expect("member 3").exit_at = Some(0);
        st
    };
    let mut r = Replica::open(&dir, genesis(), 1_000).expect("open");
    commit_all(
        &mut r,
        vec![
            unsigned(1, edet_state::Tx::DeclareSeed { member: 3, seed: 0.0 }, 3),
            unsigned(2, edet_state::Tx::Exit { member: 3 }, 3),
        ],
    );
    assert!(!r.state.validators.contains_key(&3), "fixture: 3 has left the set");
    drop(r);
    // What a crash right after the block's fsync leaves: the block and its
    // certificate, and nothing written after them.
    for entry in std::fs::read_dir(&dir).expect("the store") {
        let path = entry.expect("an entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        if name != "wal.bin" && name != "certificates.bin" {
            let _ = std::fs::remove_file(&path);
        }
    }

    let reopened = Replica::open(&dir, genesis(), 1_000).expect("reopen");
    assert_eq!(reopened.height, 1);
    let set = next_validator_set(&reopened).expect("a set");
    assert_eq!(set.count(), 3, "the set the replayed ledger holds, not the one the block replaced");
    assert!(named_key(&set, 3).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
