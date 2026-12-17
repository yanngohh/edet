//! Tests of commit certificates: their wire form, the authentication gate, and the commit
//! of a certified block.

use std::collections::BTreeMap;

use ed25519_dalek::SigningKey;
use malachitebft_core_types::{CommitCertificate, Round};

use crate::block::{dev_secret, pubkey_of, Block, SignedTx};
use crate::engine_context::{
    EdetAddress, EdetContext, EdetHeight, EdetSignature, EdetSigningProvider, EdetValue, EdetValueId,
};
use crate::engine_malachite::certificate::{
    commit_certified, decode_commit_certificate, encode_commit_certificate, verify_decided,
};
use crate::engine_malachite::streams::PendingValue;
use crate::replica::Replica;

use super::{certificate_from, founded_state, sample_block, sign_precommit};

// --- certificate WAL codec round trip -------------------------------

#[test]
fn commit_certificate_encode_decode_round_trips() {
    let value_id = EdetValueId([3u8; 32]);
    let cert = certificate_from(
        EdetHeight::new(4),
        Round::new(1),
        value_id,
        &[(EdetAddress(0), EdetSignature([9u8; 64])), (EdetAddress(1), EdetSignature([8u8; 64]))],
    );
    let bytes = encode_commit_certificate(&cert);
    let back = decode_commit_certificate(&bytes).expect("decode");
    assert_eq!(back.height, cert.height);
    assert_eq!(back.round, cert.round);
    assert_eq!(back.value_id, cert.value_id);
    assert_eq!(back.commit_signatures.len(), 2);
    assert_eq!(back.commit_signatures[0].address, EdetAddress(0));
    assert_eq!(back.commit_signatures[0].signature, EdetSignature([9u8; 64]));
}

// --- verify_decided is the certificate-authentication gate ------

#[test]
fn verify_decided_commits_a_properly_signed_quorum_certificate() {
    let state = founded_state(4); // total power 4, quorum = 2*4/3+1 = 3
    let replica = Replica::new(state);
    let block = sample_block(1);
    let value = EdetValue::from_block(block.clone()).unwrap();

    let mut pending = BTreeMap::new();
    pending.insert(
        value.id,
        PendingValue { round: Round::new(0), valid_round: Round::Nil, proposer: EdetAddress(0), block: block.clone() },
    );

    let signers: Vec<(EdetAddress, EdetSignature)> = (0..3u8)
        .map(|i| {
            (
                EdetAddress(i as u64),
                sign_precommit(
                    crate::block::dev_consensus_secret(i),
                    EdetHeight::new(1),
                    Round::new(0),
                    value.id,
                    EdetAddress(i as u64),
                ),
            )
        })
        .collect();
    let cert = certificate_from(EdetHeight::new(1), Round::new(0), value.id, &signers);

    let signing =
        EdetSigningProvider::new(SigningKey::from_bytes(&dev_secret(0)), crate::block::DEV_CHAIN_ID.to_string());
    let committed = verify_decided(&replica, &pending, &signing, &cert);
    assert!(committed.is_some(), "3-of-4 real validator signatures must meet quorum and commit");
    assert_eq!(committed.unwrap().height, 1);
}

#[test]
fn verify_decided_rejects_a_below_quorum_certificate() {
    let state = founded_state(4);
    let replica = Replica::new(state);
    let block = sample_block(1);
    let value = EdetValue::from_block(block.clone()).unwrap();
    let mut pending = BTreeMap::new();
    pending.insert(
        value.id,
        PendingValue { round: Round::new(0), valid_round: Round::Nil, proposer: EdetAddress(0), block },
    );

    // Only 2 of 4 signed — below the quorum of 3.
    let signers: Vec<(EdetAddress, EdetSignature)> = (0..2u8)
        .map(|i| {
            (
                EdetAddress(i as u64),
                sign_precommit(
                    crate::block::dev_consensus_secret(i),
                    EdetHeight::new(1),
                    Round::new(0),
                    value.id,
                    EdetAddress(i as u64),
                ),
            )
        })
        .collect();
    let cert = certificate_from(EdetHeight::new(1), Round::new(0), value.id, &signers);

    let signing =
        EdetSigningProvider::new(SigningKey::from_bytes(&dev_secret(0)), crate::block::DEV_CHAIN_ID.to_string());
    assert!(
        verify_decided(&replica, &pending, &signing, &cert).is_none(),
        "2-of-4 power must not meet a 3-of-4 quorum"
    );
}

/// A caller past the perimeter but holding NO validator's
/// private key cannot produce a `Decided`-accepted block — even if they
/// know every validator's address and claim to sign for 3 of 4 of them,
/// each signature must verify against that validator's REGISTERED public
/// key, which the attacker's own (unrelated) key cannot produce.
#[test]
fn verify_decided_rejects_signatures_from_keys_outside_the_validator_set() {
    let state = founded_state(4);
    let replica = Replica::new(state);
    let block = sample_block(1);
    let value = EdetValue::from_block(block.clone()).unwrap();
    let mut pending = BTreeMap::new();
    pending.insert(
        value.id,
        PendingValue { round: Round::new(0), valid_round: Round::Nil, proposer: EdetAddress(0), block },
    );

    // The attacker's own key material — held by nobody in the
    // validator set — "signing" as if it were validators 0, 1, and 2.
    let attacker_secret = [200u8; 32];
    let signers: Vec<(EdetAddress, EdetSignature)> = (0..3u8)
        .map(|i| {
            (
                EdetAddress(i as u64),
                sign_precommit(attacker_secret, EdetHeight::new(1), Round::new(0), value.id, EdetAddress(i as u64)),
            )
        })
        .collect();
    let cert = certificate_from(EdetHeight::new(1), Round::new(0), value.id, &signers);

    let signing =
        EdetSigningProvider::new(SigningKey::from_bytes(&dev_secret(0)), crate::block::DEV_CHAIN_ID.to_string());
    assert!(
        verify_decided(&replica, &pending, &signing, &cert).is_none(),
        "signatures from a key outside the validator set must never verify, however many are presented"
    );
}

#[test]
fn verify_decided_rejects_an_unknown_validator_address() {
    let state = founded_state(4);
    let replica = Replica::new(state);
    let block = sample_block(1);
    let value = EdetValue::from_block(block.clone()).unwrap();
    let mut pending = BTreeMap::new();
    pending.insert(
        value.id,
        PendingValue { round: Round::new(0), valid_round: Round::Nil, proposer: EdetAddress(0), block },
    );

    // Address 9 is not in the (0..4) validator set at all.
    let sig = sign_precommit(
        crate::block::dev_consensus_secret(9),
        EdetHeight::new(1),
        Round::new(0),
        value.id,
        EdetAddress(9),
    );
    let cert = certificate_from(EdetHeight::new(1), Round::new(0), value.id, &[(EdetAddress(9), sig)]);

    let signing =
        EdetSigningProvider::new(SigningKey::from_bytes(&dev_secret(0)), crate::block::DEV_CHAIN_ID.to_string());
    assert!(verify_decided(&replica, &pending, &signing, &cert).is_none());
}

#[test]
fn verify_decided_returns_none_for_a_value_never_observed_locally() {
    let state = founded_state(4);
    let replica = Replica::new(state);
    let value_id = EdetValueId([42u8; 32]);
    let pending = BTreeMap::new(); // never populated — this node never saw the value

    let signers: Vec<(EdetAddress, EdetSignature)> = (0..3u8)
        .map(|i| {
            (
                EdetAddress(i as u64),
                sign_precommit(
                    crate::block::dev_consensus_secret(i),
                    EdetHeight::new(1),
                    Round::new(0),
                    value_id,
                    EdetAddress(i as u64),
                ),
            )
        })
        .collect();
    let cert = certificate_from(EdetHeight::new(1), Round::new(0), value_id, &signers);

    let signing =
        EdetSigningProvider::new(SigningKey::from_bytes(&dev_secret(0)), crate::block::DEV_CHAIN_ID.to_string());
    assert!(
        verify_decided(&replica, &pending, &signing, &cert).is_none(),
        "a fully valid certificate for a value never seen locally must still yield None (nothing to commit)"
    );
}

/// A validator suspended at height H cannot help decide H+1.
///
/// The half that the ledger already covers is its
/// (`replication.rs::suspended_validator_absent_from_next_height`: the
/// per-height history stops listing them). This is the half that
/// matters to an attacker — that the certificate path actually consults
/// that history, so a member the community has just removed cannot keep
/// signing blocks with the key they still hold.
///
/// Isolated by holding everything else fixed: ONE certificate, one set of
/// real signatures, one value, checked against two replicas that differ
/// only in what they committed at height 1 — a no-op block, or the
/// governance transactions that suspend validator 3. It is accepted by
/// the first and refused by the second, so the refusal cannot be blamed
/// on a malformed certificate, a bad signature, or an address that was
/// never a validator (`verify_decided_rejects_an_unknown_validator_address`
/// covers that separately — here the address was a full validator one
/// block ago, and its signature is genuine).
///
/// Removed by `Suspend`, through a real proposal and real assents, since
/// that is the transition; `Exit` and `ValidatorPower { power: 0 }`
/// reach `state.validators.remove` the same way.
#[test]
fn verify_decided_rejects_a_certificate_signed_by_a_since_suspended_validator() {
    use edet_state::types::ProposalKind;

    /// Unsigned envelope — `commit_block_unchecked` is the trusted local
    /// path (no `verify_txs`), while `apply`'s own `require_signed` still
    /// checks the named key belongs to the acting member.
    fn tx(n: u64, tx: edet_state::Tx, signer: u8) -> SignedTx {
        SignedTx {
            tx,
            nonce: crate::block::counter_nonce(n),
            not_after_epoch: 30,
            signers: vec![pubkey_of(&dev_secret(signer))],
            signatures: vec![],
        }
    }

    // 4 validators at power 1 each: quorum 3 while all four are in, and
    // still 3 once one leaves (⌊2·3/3⌋+1) — so the certificate below is
    // exactly at quorum before the suspension and one short after it.
    //
    // `sigma_est = 0` because `propose` refuses an author whose earned
    // standing has not cleared the cold-start floor, and a fresh genesis
    // founder has none. That gate decides WHO MAY PROPOSE, which is
    // `apply`'s business and separately tested; wiring up settled history
    // for four founders would add a page of fixture between this test and
    // the one line it is about.
    let mut suspended = Replica::new(founded_state(4));
    let mut untouched = Replica::new(founded_state(4));

    let govern = Block {
        height: 1,
        time_secs: 30,
        app_hash: suspended.app_hash(),
        txs: vec![
            tx(0, edet_state::Tx::Propose { author: 0, kind: ProposalKind::Suspend { member: 3 } }, 0),
            // THREE of four founders, because member 3 is a validator and
            // suspending one is a change to who orders the ledger — the
            // bar of two thirds, against a half for
            // everything else. A fourth assent would be refused as an
            // unknown proposal, because by then it has already enacted.
            tx(1, edet_state::Tx::Assent { member: 0, proposal: 0 }, 0),
            tx(2, edet_state::Tx::Assent { member: 1, proposal: 0 }, 1),
            tx(3, edet_state::Tx::Assent { member: 2, proposal: 0 }, 2),
        ],
    };
    let outcomes = suspended.commit_block_unchecked(&govern).expect("the suspension block commits");
    assert!(outcomes.iter().all(|o| o.is_ok()), "every governance transaction must apply: {outcomes:?}");
    untouched
        .commit_block_unchecked(&Block { height: 1, time_secs: 30, app_hash: untouched.app_hash(), txs: Vec::new() })
        .expect("the empty block commits");

    assert!(
        !suspended.state.validators.contains_key(&3),
        "fixture is only meaningful if the suspension actually enacted"
    );
    assert!(untouched.state.validators.contains_key(&3), "the control replica must still hold all four");

    // One certificate for height 2, signed for real by validators 0, 1
    // and 3 — 3 of the 4 that existed a block ago.
    let block = sample_block(2);
    let value = EdetValue::from_block(block.clone()).unwrap();
    let mut pending = BTreeMap::new();
    pending.insert(
        value.id,
        PendingValue { round: Round::new(0), valid_round: Round::Nil, proposer: EdetAddress(0), block },
    );
    let signers: Vec<(EdetAddress, EdetSignature)> = [0u8, 1, 3]
        .iter()
        .map(|&i| {
            (
                EdetAddress(i as u64),
                sign_precommit(
                    crate::block::dev_consensus_secret(i),
                    EdetHeight::new(2),
                    Round::new(0),
                    value.id,
                    EdetAddress(i as u64),
                ),
            )
        })
        .collect();
    let cert = certificate_from(EdetHeight::new(2), Round::new(0), value.id, &signers);
    let signing =
        EdetSigningProvider::new(SigningKey::from_bytes(&dev_secret(0)), crate::block::DEV_CHAIN_ID.to_string());

    assert!(
        verify_decided(&untouched, &pending, &signing, &cert).is_some(),
        "control: while 3 is still a validator, these same three signatures are a quorum"
    );
    assert!(
        verify_decided(&suspended, &pending, &signing, &cert).is_none(),
        "a validator suspended at H must not count toward the quorum deciding H+1"
    );
}

/// **A certified block this node cannot commit stops it; nothing asks
/// consensus to decide the height again.** Upstream's `RestartHeight`
/// resets the consensus WAL, so a retried height is one this node may sign
/// twice. Here the certificate is a genuine quorum of the set the ledger
/// names, over a block whose parent state is not this node's: the commit
/// refuses it, and the answer is an error naming the height, never a set
/// to go on with.
#[test]
fn a_certified_block_this_node_cannot_commit_stops_it() {
    let mut core = crate::serve::NodeCore::new(0, founded_state(4));
    let block = Block { height: 1, time_secs: 30, app_hash: [0x99; 32], txs: Vec::new() };
    let value = EdetValue::from_block(block.clone()).unwrap();
    let mut pending = BTreeMap::new();
    pending.insert(
        value.id,
        PendingValue { round: Round::new(0), valid_round: Round::Nil, proposer: EdetAddress(0), block },
    );
    let signers: Vec<(EdetAddress, EdetSignature)> = [0u8, 1, 2]
        .iter()
        .map(|&i| {
            let at = EdetAddress(i as u64);
            (at, sign_precommit(crate::block::dev_consensus_secret(i), EdetHeight::new(1), Round::new(0), value.id, at))
        })
        .collect();
    let cert = certificate_from(EdetHeight::new(1), Round::new(0), value.id, &signers);
    let signing =
        EdetSigningProvider::new(SigningKey::from_bytes(&dev_secret(0)), crate::block::DEV_CHAIN_ID.to_string());
    assert!(
        verify_decided(&core.replica, &pending, &signing, &cert).is_some(),
        "fixture: the certificate is a quorum of the ledger's set"
    );

    let why = commit_certified(&mut core, &pending, &signing, &cert).expect_err("the node stops");
    assert!(why.contains("height 1"), "the reason names the height: {why}");
    assert_eq!(core.replica.height, 0, "and nothing was committed");
}

/// A block for the first height on `core`'s genesis, held in `pending`,
/// and a quorum certificate of the ledger's set deciding it.
fn decided_first_block(
    core: &crate::serve::NodeCore,
) -> (BTreeMap<EdetValueId, PendingValue>, CommitCertificate<EdetContext>) {
    let block = Block { height: 1, time_secs: 30, app_hash: core.replica.app_hash(), txs: Vec::new() };
    let value = EdetValue::from_block(block.clone()).unwrap();
    let mut pending = BTreeMap::new();
    pending.insert(
        value.id,
        PendingValue { round: Round::new(0), valid_round: Round::Nil, proposer: EdetAddress(0), block },
    );
    let signers: Vec<(EdetAddress, EdetSignature)> = [0u8, 1, 2]
        .iter()
        .map(|&i| {
            let at = EdetAddress(i as u64);
            let secret = crate::block::dev_consensus_secret(i);
            (at, sign_precommit(secret, EdetHeight::new(1), Round::new(0), value.id, at))
        })
        .collect();
    (pending, certificate_from(EdetHeight::new(1), Round::new(0), value.id, &signers))
}

/// **A transition that panics on a certified block halts the node and
/// says so**: the error names the height and the panic, the replica is
/// halted (every read answers 503) and nothing is committed. A release
/// build keeps overflow checks on, and a panic that unwound out of the
/// loop was a lost task: reads served the half-applied ledger with no
/// `HALT:` line until the process ended.
///
/// Mutation that bites: drop the `catch_unwind` around `commit_decided`;
/// the panic escapes `commit_certified`.
#[test]
fn a_transition_that_panics_on_a_certified_block_halts_the_node_and_says_so() {
    let mut core = crate::serve::NodeCore::new(0, founded_state(4));
    let (pending, cert) = decided_first_block(&core);
    let signing =
        EdetSigningProvider::new(SigningKey::from_bytes(&dev_secret(0)), crate::block::DEV_CHAIN_ID.to_string());
    crate::replica::PANIC_IN_APPLY.with(|p| p.set(true));
    let why = commit_certified(&mut core, &pending, &signing, &cert);
    crate::replica::PANIC_IN_APPLY.with(|p| p.set(false));
    let why = why.expect_err("the node stops");
    assert!(why.contains("height 1") && why.contains("panicked (attempt to add with overflow"), "{why}");
    let halt = core.replica.halted().cloned().expect("the replica is halted");
    assert_eq!((halt.cause, halt.height), (crate::replica::HaltCause::Invariant, 1));
    assert_eq!(core.replica.height, 0, "and nothing was committed");
}

/// **A decided value this node does not hold is named as that**, apart
/// from a certificate it cannot verify, with what clears it: one reason
/// covered both, and the runbook could not say which procedure applied.
#[test]
fn a_decided_value_this_node_does_not_hold_is_named_as_that() {
    let mut core = crate::serve::NodeCore::new(0, founded_state(4));
    let (_, cert) = decided_first_block(&core);
    let signing =
        EdetSigningProvider::new(SigningKey::from_bytes(&dev_secret(0)), crate::block::DEV_CHAIN_ID.to_string());
    let why = commit_certified(&mut core, &BTreeMap::new(), &signing, &cert).expect_err("the node stops");
    assert!(why.contains("which this node does not hold") && why.contains("consensus.wal aside"), "{why}");
    let forged = CommitCertificate { commit_signatures: cert.commit_signatures[..1].to_vec(), ..cert };
    let why = commit_certified(&mut core, &BTreeMap::new(), &signing, &forged).expect_err("the node stops");
    assert!(why.contains("cannot verify") && !why.contains("does not hold"), "{why}");
    assert!(core.replica.halted().is_none() && core.replica.height == 0);
}
