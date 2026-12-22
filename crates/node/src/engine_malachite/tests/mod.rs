//! The engine's tests: the helpers they share, and one file for each subject.

use std::collections::BTreeMap;

use ed25519_dalek::SigningKey;
use malachitebft_app_channel::app::engine::host::SyncedValueOutcome;
use malachitebft_app_channel::app::types::{PeerId, ProposedValue};
use malachitebft_core_types::{CommitCertificate, CommitSignature, Context, NilOrVal, Round, ValidatorSet as _};
use malachitebft_signing::Signer as _;

use edet_state::types::Party;
use edet_state::State;

use crate::block::{dev_secret, pubkey_of, Block, SignedTx};
use crate::engine_context::{
    EdetAddress, EdetContext, EdetHeight, EdetSignature, EdetSigningProvider, EdetValidatorSet, EdetValue, EdetValueId,
};
use crate::replica::Replica;

use super::screen::ScreenCtx;
use super::streams::{reassemble_proposal_part, stream_value, PartStreams, PendingValue};

mod certificate;
mod heads;
mod misc;
mod run;
mod screen;
mod snapshot;
mod status;
mod streams;
mod sync;
mod undecided;

/// The value of a synced block this node judged, or a panic naming what it
/// answered instead.
fn verdict(outcome: SyncedValueOutcome<EdetContext>, what: &str) -> ProposedValue<EdetContext> {
    match outcome {
        SyncedValueOutcome::Verdict(v) => v,
        SyncedValueOutcome::PeerFault => panic!("{what}: answered PeerFault"),
        SyncedValueOutcome::LocalTransientError => panic!("{what}: answered LocalTransientError"),
    }
}

/// The value id a commit certificate over `bytes` would name: the id of the
/// block they decode to, or none any block has where they decode to none.
fn covered(bytes: &[u8]) -> EdetValueId {
    Block::decode(bytes)
        .ok()
        .and_then(|b| EdetValue::from_block(b).ok())
        .map_or(EdetValueId([0; 32]), |v| v.id)
}

fn founded_state(n: u8) -> State {
    let mut st = State::default();
    for i in 0..n {
        let key = pubkey_of(&dev_secret(i));
        let id = st.add_seed_member(vec![key], 25_000.0).expect("genesis member");
        st.set_consensus_key(id, crate::block::pubkey_of(&crate::block::dev_consensus_secret(id as u8)))
            .expect("consensus key");
        st.set_genesis_validator(id, 1).expect("genesis validator");
    }
    st
}

fn sample_block(height: u64) -> Block {
    Block { height, time_secs: height * 30, app_hash: TEST_APP_HASH, txs: Vec::new() }
}

/// A "now" for tests that exercise reassembly/decoding and do not care
/// about the clock: every sample block (`sample_block`, `forged_block`,
/// `unsigned_block` all use `height * 30`) is inside both windows of it,
/// no older than `MAX_PAST_SKEW_SECS` and, up to height 40, no further
/// ahead than `MAX_FUTURE_SKEW_SECS`.
const TEST_NOW: u64 = crate::block::MAX_PAST_SKEW_SECS;

/// A fixed app_hash for tests that are about signatures or timing, not
/// the state-commitment rule itself — every helper block below carries this value, and every
/// `screen`/`reassemble_proposal_part`/`process_synced_value` call in
/// this module is given the SAME value as `expected_app_hash`, so those
/// tests exercise exactly the property their name says and nothing about
/// it leaks in as an incidental pass/fail. That property is proven
/// separately (`screen_rejects_a_mismatched_app_hash`).
const TEST_APP_HASH: [u8; 32] = [0x42; 32];

/// The state-dependent half of the screen, granted, so a test named for a
/// buffering or timestamp property fails for that property alone. The two
/// rules it stands in for have their own probes below.
fn permissive(_: &Block) -> bool {
    true
}

/// The screening context every reassembly test below hands in:
/// permissive on timing, matching on chain id and app_hash, so a test
/// named for a buffering property fails for that property alone.
fn test_ctx() -> ScreenCtx<'static> {
    ScreenCtx {
        chain_id: crate::block::DEV_CHAIN_ID,
        // Genesis: a block at height 1 gets the whole screen, which is
        // what the probes asserting a verdict on one need.
        at: 0,
        parent_time: 0,
        now_secs: TEST_NOW,
        expected_app_hash: TEST_APP_HASH,
        live: true,
        recovery_day: None,
        deterministic: &permissive,
    }
}

/// Distinct peer identities for the reassembly tests. An identity
/// multihash (`0x00`, length 4) over four bytes — the same shape
/// `engine_codec`'s tests mint, rather than pulling a libp2p keypair in
/// just to have two peers that differ.
fn test_peer(n: u8) -> PeerId {
    PeerId::from_bytes(&[0x00, 0x04, n, 2, 3, 4]).expect("a 4-byte identity multihash is a valid peer id")
}

/// A buffer that admits every test peer, as a node admits its validators.
fn open_streams() -> PartStreams {
    PartStreams::admitting((0..=u8::MAX).map(test_peer).collect())
}

fn sign_precommit(
    secret: [u8; 32],
    height: EdetHeight,
    round: Round,
    value_id: EdetValueId,
    address: EdetAddress,
) -> EdetSignature {
    let vote = EdetContext::default().new_precommit(height, round, NilOrVal::Val(value_id), address);
    let signing = EdetSigningProvider::new(SigningKey::from_bytes(&secret), crate::block::DEV_CHAIN_ID.to_string());
    futures::executor::block_on(signing.sign_vote(vote))
        .unwrap()
        .expect("a held key never declines")
        .signature
}

fn certificate_from(
    height: EdetHeight,
    round: Round,
    value_id: EdetValueId,
    signers: &[(EdetAddress, EdetSignature)],
) -> CommitCertificate<EdetContext> {
    CommitCertificate {
        height,
        round,
        value_id,
        commit_signatures: signers.iter().map(|&(a, s)| CommitSignature::new(a, s)).collect(),
    }
}

// --- the pre-vote authentication screen (`screen`) ----------------------
//
// The gap these close: BOTH proposal paths can hand consensus
// `Validity::Valid` unconditionally, so a proposer could get honest
// validators to vote for a block carrying forged transactions. The commit
// path would then refuse it on every node and the height would never
// advance — a network-wide halt any validator could trigger on its
// proposer turn. Rejecting before the vote is what keeps that a lost
// round instead.

/// A block carrying one transaction whose signers are claimed but whose
/// signatures are absent — the forgery `SignedTx::verify` catches.
fn forged_block(height: u64) -> Block {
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
            signers: vec![pubkey_of(&dev_secret(0)), pubkey_of(&dev_secret(1))],
            signatures: vec![], // claimed, never signed
        }],
    }
}

/// Stream `block` from `peer` at `round` into `assembling`, as a proposer
/// does, and hand back what reassembly answered at the transport's `Fin`.
fn stream_from_at(
    assembling: &mut PartStreams,
    pending: &mut BTreeMap<EdetValueId, PendingValue>,
    peer: u8,
    round: u32,
    block: &Block,
    ctx: ScreenCtx<'_>,
) -> Option<ProposedValue<EdetContext>> {
    let value = EdetValue::from_block(block.clone()).unwrap();
    let parts =
        stream_value(EdetAddress(1), EdetHeight::new(block.height), Round::new(round), Round::Nil, block, value.id);
    let mut result = None;
    for part in parts {
        result = reassemble_proposal_part(assembling, pending, test_peer(peer), part, ctx);
    }
    result
}

fn unsigned(n: u64, tx: edet_state::Tx, signer: u8) -> SignedTx {
    SignedTx {
        tx,
        nonce: crate::block::counter_nonce(n),
        not_after_epoch: 30,
        signers: vec![pubkey_of(&dev_secret(signer))],
        signatures: vec![],
    }
}

fn commit_all(r: &mut Replica, txs: Vec<SignedTx>) {
    let height = r.height + 1;
    let block = Block { height, time_secs: height * 30, app_hash: r.app_hash(), txs };
    let outcomes = r.commit_block_unchecked(&block).expect("the block commits");
    assert!(outcomes.iter().all(|o| o.is_ok()), "height {height}: {outcomes:?}");
}

/// The registration of `secret`'s key for `member`, with the proof the
/// secret gives for this ledger and the member's address.
fn registering(st: &State, member: u64, secret: &[u8; 32]) -> edet_state::Tx {
    let address = st.members[&member].address.expect("a keyed row has an address");
    edet_state::Tx::SetConsensusKey {
        member,
        key: Some(pubkey_of(secret)),
        proof: edet_state::possession::prove_consensus_key(secret, &st.chain_id, &address),
    }
}

fn named_key(set: &EdetValidatorSet, id: u64) -> Option<edet_state::types::Key> {
    set.get_by_address(&EdetAddress(id)).map(|v| v.public_key.to_bytes())
}
