//! Tests of proposal parts: a block chunk-streamed and reassembled, and the bounds on what
//! one peer can make this node hold.

use std::collections::BTreeMap;

use bytes::Bytes;
use malachitebft_app_channel::app::streaming::{StreamContent, StreamId, StreamMessage};
use malachitebft_app_channel::app::types::sync::RawDecidedValue;
use malachitebft_app_channel::app::types::{PeerId, ProposedValue};
use malachitebft_core_types::{ExtendedCommitCertificate, Round, Validity, VoteExtensions};

use edet_state::types::Party;

use crate::block::{dev_secret, Block, SignedTx};
use crate::engine_context::{
    EdetAddress, EdetContext, EdetHeight, EdetProposalPart, EdetSignature, EdetValue, EdetValueId,
};
use crate::engine_malachite::screen::{screen, ScreenCtx};
use crate::engine_malachite::streams::{
    conflicting_block, conflicting_stream_id_for, reassemble_proposal_part, receive_part, stream_id_for, stream_value,
    stream_value_as, PartStreams, PendingValue,
};
use crate::engine_malachite::sync::promote_deferred;
use crate::engine_malachite::{
    honest_stream_sequences_bound, MAX_CHUNKS_PER_STREAM, MAX_DEFER_AHEAD, MAX_PARTS_PER_STREAM,
    MAX_PENDING_PER_SOURCE, MAX_SOURCE_BYTES, MAX_STREAMS_PER_PEER, MAX_STREAM_BYTES, PROPOSAL_CHUNK_BYTES,
};

use super::{certificate_from, open_streams, sample_block, test_ctx, test_peer, TEST_APP_HASH};

// --- GetValue's chunk stream reassembles back to the same block -

#[test]
fn stream_value_and_reassemble_round_trip_a_multi_chunk_block() {
    // A block whose encoding is comfortably larger than one chunk, so
    // the stream carries more than one `Chunk` part (the acceptance
    // criterion's ">1 chunk-worth" case).
    // Genuinely signed: `reassemble_proposal_part` now screens what it
    // reassembles (`screen`), so a stream of placeholder signatures would
    // come back `Invalid` and prove nothing about chunking.
    let big_tx_count = 50;
    let secrets: Vec<[u8; 32]> = (0..4).map(dev_secret).collect();
    let mut block = sample_block(3);
    for i in 0..big_tx_count {
        block.txs.push(
            crate::block::sign_tx(
                crate::block::DEV_CHAIN_ID,
                edet_state::tx::Tx::MarkExpired { contract: i },
                crate::block::counter_nonce(i),
                30,
                &secrets,
            )
            .expect("sign"),
        );
    }
    let encoded_len = block.encode().unwrap().len();
    assert!(encoded_len > PROPOSAL_CHUNK_BYTES / 4, "test block should be a meaningful multi-chunk size");

    let value = EdetValue::from_block(block.clone()).unwrap();
    let proposer = EdetAddress(2);
    let msgs = stream_value(proposer, EdetHeight::new(3), Round::new(0), Round::Nil, &block, value.id);

    // Init, at least one Chunk, business Fin, transport Fin.
    assert!(msgs.len() >= 4);

    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    let mut result = None;
    // This node has committed height 2, so a proposal for 3 is the next
    // height and is judged now rather than held back.
    let ctx = ScreenCtx { at: 2, ..test_ctx() };
    for msg in msgs {
        let r = reassemble_proposal_part(&mut assembling, &mut pending, test_peer(1), msg, ctx);
        if r.is_some() {
            result = r;
        }
    }

    let proposed = result.expect("a complete, correctly-ordered stream must reassemble");
    assert_eq!(proposed.height, EdetHeight::new(3));
    assert_eq!(proposed.proposer, proposer);
    assert_eq!(proposed.value.id, value.id);
    assert_eq!(proposed.value.block.txs.len(), block.txs.len());
    assert_eq!(proposed.validity, Validity::Valid);
    assert_eq!(pending.get(&value.id).map(|pv| pv.block.height), Some(3));
    assert_eq!(assembling.len(), 0, "a completed stream must not linger in the reassembly map");
}

/// **A proposer's second value for a round is a whole second value**: its
/// own stream id, a block that screens `Valid` as the first does, and a
/// stream that assembles beside the first even when their parts arrive
/// interleaved, each handed to consensus with the same round and proposer
/// and held in `pending` under its own id. This is what
/// `EDET_CONFLICTING_PROPOSALS` streams.
///
/// Mutation that bites: give the second stream the first's id
/// (`conflicting_stream_id_for` returning `stream_id_for`). The parts of
/// the two streams collide on their transport sequences, the interleaving
/// refuses the second's, and one value comes back, not two.
#[test]
fn a_proposers_second_value_for_a_round_assembles_beside_the_first() {
    let first = sample_block(3);
    let second = conflicting_block(&first);
    let (first, second) = (EdetValue::from_block(first).unwrap(), EdetValue::from_block(second).unwrap());
    assert_ne!(first.id, second.id, "a second value is another value");
    assert_ne!(
        conflicting_stream_id_for(EdetHeight::new(3), Round::new(0)),
        stream_id_for(EdetHeight::new(3), Round::new(0)),
        "and another stream"
    );
    let (height, round, proposer) = (EdetHeight::new(3), Round::new(0), EdetAddress(2));
    let one = stream_value(proposer, height, round, Round::Nil, &first.block, first.id);
    let two = stream_value_as(
        conflicting_stream_id_for(height, round),
        proposer,
        height,
        round,
        Round::Nil,
        &second.block,
        second.id,
    );
    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    let ctx = ScreenCtx { at: 2, ..test_ctx() };
    let mut heard = Vec::new();
    for (a, b) in one.into_iter().zip(two) {
        for part in [a, b] {
            if let Some(value) = reassemble_proposal_part(&mut assembling, &mut pending, test_peer(1), part, ctx) {
                heard.push(value);
            }
        }
    }
    assert_eq!(heard.len(), 2, "both values reach consensus");
    assert!(heard
        .iter()
        .all(|v| v.validity == Validity::Valid && v.proposer == proposer && v.round == round));
    assert_ne!(heard[0].value.id, heard[1].value.id);
    assert_eq!(pending.len(), 2, "and both are held, each under its own id");
    assert_eq!(assembling.len(), 0, "and neither stream lingers");
}

/// The envelopes a voter takes that weigh most in JSON against their
/// canonical bytes: every key, nonce and signature byte 255 (four
/// characters there, one here), every integer at its widest, every amount
/// the longest an `f64` prints, and each list at the most one envelope may
/// name. Their signatures verify nothing; the shape rules and the JSON
/// read none.
fn heaviest_in_json() -> Vec<(&'static str, SignedTx)> {
    use edet_state::types::{ArbTermsWire, ParamKey, ProposalKind};
    use edet_state::Tx;
    let wide = |tx| SignedTx { tx, nonce: [0xFF; 16], not_after_epoch: u64::MAX, signers: vec![], signatures: vec![] };
    let signed = |tx, n| SignedTx { signers: vec![[0xFF; 32]; n], signatures: vec![vec![0xFF; 64]; n], ..wide(tx) };
    let arb = ArbTermsWire {
        arbiters: (0..16).map(|i| u64::MAX - i).collect(),
        quorum: u32::MAX,
        window_epochs: u64::MAX,
        award_cap: -f64::MAX,
    };
    vec![
        ("a crank", wide(Tx::MarkExpired { contract: u64::MAX })),
        ("a crank with a signer", signed(Tx::ForfeitBonds { member: u64::MAX }, 1)),
        (
            "a sale of 32 signers with a panel",
            signed(
                Tx::Sale {
                    seller: Party::Key([0xFF; 32]),
                    buyer: Party::Key([0xFF; 32]),
                    amount: -f64::MAX,
                    maturity_epochs: u64::MAX,
                    arb: Some(arb),
                    offline: None,
                },
                32,
            ),
        ),
        (
            "a listing of 64",
            signed(
                Tx::ListBeneficiaries {
                    supporter: u64::MAX,
                    entries: (0..64).map(|i| (u64::MAX - i, -f64::MAX)).collect(),
                },
                1,
            ),
        ),
        ("an assent", signed(Tx::Assent { member: u64::MAX, proposal: u64::MAX }, 1)),
        (
            "a dial",
            signed(
                Tx::Propose {
                    author: u64::MAX,
                    kind: ProposalKind::ParamChange { key: ParamKey::StakeDecay, value: -f64::MAX },
                },
                2,
            ),
        ),
        ("a rotation", signed(Tx::RotateRequest { member: u64::MAX, new_keys: vec![[0xFF; 32]; 8] }, 1)),
    ]
}

/// **A block at the bound fits every cap the engine carries it under**:
/// the gossiped `Proposal`, which embeds the block as JSON, under the
/// consensus topic's cap with half of it to spare; a sync answer for it
/// under the answer cap; and its stream within the chunks a voter holds,
/// each part a message on the parts topic, under that topic's cap. Each
/// topic's cap is read off the config every home is written with
/// (`engine_node::transport_caps`), so a cap set on one topic is a cap
/// this measures. For every envelope above, a block of as
/// many as the count and the bytes allow. This pins the margin
/// `block::MAX_BLOCK_BYTES` is sized by: 512 sales of 32 signers were
/// 5,777,069 bytes of `Proposal`, above the 4 MiB cap, and were never
/// published.
///
/// Mutation that bites: raise `MAX_BLOCK_BYTES` to 2 MiB; the sale of 32
/// signers fails the gossip cap.
#[test]
fn a_worst_case_block_fits_every_cap_the_engine_carries_it_under() {
    use crate::block::{envelope_bytes, shape_validity, BLOCK_HEADER_BYTES, MAX_BLOCK_BYTES, MAX_TXS_PER_BLOCK};
    use crate::engine_codec::EdetCodec;
    use crate::engine_context::EdetProposal;
    use malachitebft_app_channel::app::types::codec::Codec;
    use malachitebft_app_channel::app::types::sync::Response;
    use malachitebft_app_channel::app::types::SignedConsensusMsg;
    use malachitebft_core_types::SignedMessage;

    let caps = crate::engine_node::transport_caps();
    let (gossip_cap, parts_cap, answer_cap) = (caps.consensus, caps.proposal_parts, caps.answer);
    assert_eq!(
        (gossip_cap, parts_cap, answer_cap),
        (4 << 20, 4 << 20, 10 << 20),
        "the caps this margin is measured against"
    );
    let mut heaviest = 0usize;
    let mut worst_ratio = 0f64;
    for (what, stx) in heaviest_in_json() {
        let size = envelope_bytes(&stx).unwrap_or_else(|e| panic!("{what}: {e}"));
        let ratio = serde_json::to_vec(&stx).unwrap().len() as f64 / size as f64;
        worst_ratio = worst_ratio.max(ratio);
        let by_signatures = crate::block::MAX_SIGNATURES_PER_BLOCK / crate::block::signature_work(&stx).max(1);
        let n = ((MAX_BLOCK_BYTES - BLOCK_HEADER_BYTES) / size)
            .min(MAX_TXS_PER_BLOCK)
            .min(by_signatures);
        let block = Block { height: u64::MAX, time_secs: u64::MAX, app_hash: [0xFF; 32], txs: vec![stx; n] };
        assert_eq!(shape_validity(&block), Ok(()), "{what}: a block a voter takes");
        let bytes = block.encode().unwrap();
        let value = EdetValue::from_block(block.clone()).unwrap();

        let proposal = SignedConsensusMsg::Proposal(SignedMessage::new(
            EdetProposal {
                height: EdetHeight::new(u64::MAX),
                round: Round::new(u32::MAX - 1),
                value: value.clone(),
                pol_round: Round::new(u32::MAX - 1),
                address: EdetAddress(u64::MAX),
            },
            EdetSignature([0xFF; 64]),
        ));
        let gossiped = EdetCodec.encode(&proposal).unwrap().len();

        let signers: Vec<(EdetAddress, EdetSignature)> = (0..128)
            .map(|i| (EdetAddress(u64::MAX - i), EdetSignature([0xFF; 64])))
            .collect();
        let certificate = certificate_from(EdetHeight::new(u64::MAX), Round::new(0), value.id, &signers);
        let answer = Response::ValueResponse(malachitebft_sync::ValueResponse::new(
            EdetHeight::new(u64::MAX),
            vec![RawDecidedValue {
                value_bytes: Bytes::from(bytes.clone()),
                certificate: ExtendedCommitCertificate::from_commit_certificate_and_extensions(
                    certificate,
                    VoteExtensions::default(),
                ),
            }],
        ));
        let answered = EdetCodec.encode(&answer).unwrap().len();

        let parts =
            stream_value(EdetAddress(u64::MAX), EdetHeight::new(u64::MAX), Round::new(0), Round::Nil, &block, value.id);
        let chunks = parts
            .iter()
            .filter(|p| matches!(p.content, StreamContent::Data(EdetProposalPart::Chunk { .. })))
            .count();
        let largest_part = parts.iter().map(|p| EdetCodec.encode(p).unwrap().len()).max().unwrap();

        say!(
            "{what}: {size} B an envelope, {ratio:.2}x in JSON; {n} of them, {} B: proposal {gossiped} B, \
             sync answer {answered} B, {chunks} chunks of at most {largest_part} B",
            bytes.len()
        );
        assert!(2 * gossiped <= gossip_cap, "{what}: the proposal is {gossiped} B, past half of {gossip_cap}");
        assert!(2 * answered <= answer_cap, "{what}: the answer is {answered} B, past half of {answer_cap}");
        assert!(chunks <= MAX_CHUNKS_PER_STREAM, "{what}: {chunks} chunks");
        assert!(2 * largest_part <= parts_cap, "{what}: a part is {largest_part} B, past half of {parts_cap}");
        heaviest = heaviest.max(gossiped);
    }
    assert!(heaviest > MAX_BLOCK_BYTES, "the JSON form is the one that binds: {heaviest}");
    // Any block mixing them: the JSON of its envelopes is at most the
    // worst ratio times its bytes, beside a header and a signed wrapper
    // under 4 KiB; a sync answer carries the bytes at four characters
    // each at most, beside a certificate.
    let bound = (worst_ratio * MAX_BLOCK_BYTES as f64) as usize + 4096;
    say!("worst ratio {worst_ratio:.2}: any block at the bound is under {bound} B of proposal");
    assert!(2 * bound <= gossip_cap, "a mixed block may reach {bound} B");
    assert!(2 * (4 * MAX_BLOCK_BYTES + 64 * 1024) <= answer_cap);
}

#[test]
fn reassemble_rejects_a_tampered_chunk_via_the_fin_hash_check() {
    let block = sample_block(1);
    let value = EdetValue::from_block(block.clone()).unwrap();
    let mut msgs = stream_value(EdetAddress(0), EdetHeight::new(1), Round::new(0), Round::Nil, &block, value.id);

    // Tamper with a Chunk's bytes after streaming — the Fin hash the
    // proposer actually signed no longer matches what gets reassembled.
    for msg in &mut msgs {
        if let StreamContent::Data(EdetProposalPart::Chunk { bytes, .. }) = &mut msg.content {
            bytes.push(0xFF);
        }
    }

    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    let mut result = None;
    for msg in msgs {
        let r = reassemble_proposal_part(&mut assembling, &mut pending, test_peer(1), msg, test_ctx());
        if r.is_some() {
            result = r;
        }
    }
    assert!(result.is_none(), "a tampered chunk must fail the Fin hash check, not silently reassemble");
}

/// **A value is the block's own encoding and nothing more.** The decoder
/// ignores what follows a block, so a proposer can append bytes and put
/// THEIR hash in the `Fin`; without the check every step here passes and
/// consensus decides an id no node re-encoding the block can derive:
/// sync, `GetDecidedValues` and the restream all hash the re-encoding.
#[test]
fn a_block_with_bytes_appended_is_refused_even_when_the_fin_covers_them() {
    let block = sample_block(1);
    let value = EdetValue::from_block(block.clone()).unwrap();
    let mut msgs = stream_value(EdetAddress(0), EdetHeight::new(1), Round::new(0), Round::Nil, &block, value.id);
    let mut raw = block.encode().unwrap();
    raw.extend_from_slice(b"junk");
    assert!(Block::decode(&raw).is_ok(), "the decoder must tolerate the tail, or this measures decoding");
    let covering = crate::block::sha256(&raw);
    for msg in &mut msgs {
        match &mut msg.content {
            StreamContent::Data(EdetProposalPart::Chunk { bytes, .. }) => bytes.extend_from_slice(b"junk"),
            StreamContent::Data(EdetProposalPart::Fin { block_hash }) => *block_hash = covering,
            _ => {}
        }
    }

    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    let mut result = None;
    for msg in msgs {
        if let Some(r) = reassemble_proposal_part(&mut assembling, &mut pending, test_peer(1), msg, test_ctx()) {
            result = Some(r);
        }
    }
    assert!(result.is_none(), "a value id that is not the block's own hash must never reach consensus");
    assert!(pending.is_empty());
}

/// **A block is the block for the height it is proposed at.** Every
/// parent-state check is asked of the next height only, so without this a
/// stream for the next height carrying a block whose own `height` names
/// another one skips all of them and is voted Valid — a certificate for a
/// block every honest commit refuses with a height gap.
#[test]
fn a_block_naming_another_height_than_its_stream_is_invalid() {
    let mislabelled = Block { height: 2, time_secs: 60, app_hash: [0x99; 32], txs: Vec::new() };
    let value = EdetValue::from_block(mislabelled.clone()).unwrap();
    let msgs = stream_value(EdetAddress(0), EdetHeight::new(1), Round::new(0), Round::Nil, &mislabelled, value.id);
    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    let mut result = None;
    for msg in msgs {
        if let Some(r) = reassemble_proposal_part(&mut assembling, &mut pending, test_peer(1), msg, test_ctx()) {
            result = Some(r);
        }
    }
    let proposed = result.expect("it reassembles");
    assert_eq!(proposed.validity, Validity::Invalid);
    assert!(pending.is_empty());
}

/// **A proposal whose parent this node has not committed is held, and
/// judged in full once it has.** Consensus keeps a value for a height it
/// has not reached with the validity it was handed and replays it there
/// without asking again, so a proposal handed over a commit early is voted
/// on with its app hash, its parent's time and the state-dependent rules
/// never asked — and a Byzantine proposer streaming early collects honest
/// votes for a block every honest commit then refuses.
#[test]
fn a_proposal_whose_parent_is_not_committed_is_held_and_judged_when_it_is() {
    let bogus = Block { height: 2, time_secs: 60, app_hash: [0x99; 32], txs: Vec::new() };
    let good = Block { height: 2, time_secs: 61, app_hash: TEST_APP_HASH, txs: Vec::new() };
    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    for (peer, block) in [(1u8, &bogus), (2, &good)] {
        let value = EdetValue::from_block(block.clone()).unwrap();
        for msg in
            stream_value(EdetAddress(peer as u64), EdetHeight::new(2), Round::new(0), Round::Nil, block, value.id)
        {
            // This node has committed nothing: height 2's parent is ahead of it.
            let r = reassemble_proposal_part(&mut assembling, &mut pending, test_peer(peer), msg, test_ctx());
            assert!(r.is_none(), "nothing is handed to consensus before its parent commits");
        }
    }
    assert!(pending.is_empty());
    assert_eq!(assembling.deferred.len(), 2, "both are held");

    // Asked before the parent commits, nothing moves.
    assert!(!promote_deferred(&mut assembling, &mut pending, 2, test_ctx()));
    assert_eq!(assembling.deferred.len(), 2);

    // Height 1 commits, leaving the state `TEST_APP_HASH` names.
    let committed = ScreenCtx { at: 1, ..test_ctx() };
    assert!(promote_deferred(&mut assembling, &mut pending, 2, committed));
    let good_id = EdetValue::from_block(good).unwrap().id;
    assert_eq!(pending.keys().copied().collect::<Vec<_>>(), vec![good_id], "only the block that follows it");
    assert!(assembling.deferred.is_empty());
}

/// What a block far ahead is still held to: everything that needs no
/// parent. The batch ceiling and a time before this node's own last commit
/// are refusals no later commit can overturn, whatever lies in between.
#[test]
fn a_block_ahead_is_still_held_to_what_needs_no_parent() {
    let ctx = ScreenCtx { parent_time: 100, ..test_ctx() };
    let fine = Block { height: 5, time_secs: 150, app_hash: [0x99; 32], txs: Vec::new() };
    assert_eq!(screen(&fine, 5, ctx), Validity::Valid, "not judged on a parent this node does not hold");

    let mut crowded = fine.clone();
    for i in 0..=crate::block::MAX_TXS_PER_BLOCK as u64 {
        crowded.txs.push(SignedTx {
            tx: edet_state::tx::Tx::MarkExpired { contract: i },
            nonce: crate::block::counter_nonce(i),
            not_after_epoch: 30,
            signers: vec![],
            signatures: vec![],
        });
    }
    assert_eq!(screen(&crowded, 5, ctx), Validity::Invalid, "over the batch ceiling at any height");

    let rewound = Block { time_secs: 10, ..fine };
    assert_eq!(screen(&rewound, 5, ctx), Validity::Invalid, "before this node's last commit at any height");
}

#[test]
fn reassemble_returns_none_for_an_incomplete_stream() {
    let block = sample_block(1);
    let value = EdetValue::from_block(block.clone()).unwrap();
    let msgs = stream_value(EdetAddress(0), EdetHeight::new(1), Round::new(0), Round::Nil, &block, value.id);

    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    // Drop the transport Fin envelope (the last message) — the stream
    // never "closes".
    let without_fin = msgs.len() - 1;
    for msg in msgs.into_iter().take(without_fin) {
        assert!(reassemble_proposal_part(&mut assembling, &mut pending, test_peer(1), msg, test_ctx()).is_none());
    }
    assert_eq!(assembling.len(), 1, "an unfinished stream stays buffered, not silently discarded");
}

// --- the reassembly buffer is bounded and peer-segregated ----------
//
// The attack these close: `assembling` was keyed on an attacker-chosen
// stream id and attacker-chosen chunk seq, never capped, never evicted,
// and shrunk only by a transport `Fin` the attacker withholds. One
// Byzantine validator gossiping chunks under fresh stream ids drove every
// honest node out of memory — gossipsub dedups byte-identical messages
// only, so one changed byte per part passes straight through. Unit-tested
// against the buffer directly rather than by standing up a malicious
// libp2p node: every bound is a property of this function, and a real
// peer only decides which parts arrive.

/// One `Chunk` part, as a hostile sender emits them: any stream id, any
/// transport sequence, any chunk seq, `bytes` of whatever size.
fn chunk_part(stream: u64, sequence: u64, seq: u32, len: usize) -> StreamMessage<EdetProposalPart> {
    StreamMessage::new(
        StreamId::new(Bytes::from(stream.to_be_bytes().to_vec())),
        sequence,
        StreamContent::Data(EdetProposalPart::Chunk { seq, bytes: vec![0xAB; len] }),
    )
}

/// A flood of chunks under ever-fresh stream ids, never finished, must
/// not grow the buffer without limit. One peer is held to its own
/// allowance and nothing else.
#[test]
fn one_peer_flooding_fresh_stream_ids_is_capped_at_its_own_allowance() {
    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    for stream in 0..10_000u64 {
        reassemble_proposal_part(
            &mut assembling,
            &mut pending,
            test_peer(7),
            chunk_part(stream, 0, 0, 1024),
            test_ctx(),
        );
    }
    assert_eq!(
        assembling.len(),
        MAX_STREAMS_PER_PEER,
        "10 000 unfinished streams from one peer must occupy exactly its per-peer allowance"
    );
    assert!(assembling.buffered_bytes() <= MAX_STREAMS_PER_PEER * MAX_STREAM_BYTES);
}

/// **A stream keeps no more sequence numbers than a proposal has parts**
/// (`PartStreams::sequences`, published as `edet_engine_stream_sequences`),
/// each counted once: a peer that sends more of them than a proposal has
/// parts is refused before the number is kept, so the count stays within
/// what honest peers can reach (`honest_stream_sequences_bound`), and a
/// commit that passes the stream's height gives them back.
///
/// Mutation that bites: drop the `MAX_PARTS_PER_STREAM` check from
/// `PartStreams::accept` (every one of the twenty-eight is kept).
#[test]
fn a_stream_keeps_no_more_sequence_numbers_than_a_proposal_has_parts() {
    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    assert_eq!(assembling.sequences(), 0);
    let more = MAX_CHUNKS_PER_STREAM as u64 + 20;
    for sequence in 0..more {
        reassemble_proposal_part(
            &mut assembling,
            &mut pending,
            test_peer(7),
            chunk_part(1, sequence, sequence as u32, 16),
            test_ctx(),
        );
    }
    // Sent again, a sequence number is refused and counted once.
    reassemble_proposal_part(&mut assembling, &mut pending, test_peer(7), chunk_part(1, 0, 0, 16), test_ctx());
    assert_eq!(assembling.sequences(), MAX_PARTS_PER_STREAM, "the parts a proposal has, each once, and no more");
    assert_eq!(honest_stream_sequences_bound(4), (3 * MAX_STREAMS_PER_PEER * MAX_PARTS_PER_STREAM) as u64);
    assembling.evict_decided(u64::MAX);
    assert_eq!(assembling.sequences(), 0, "and a commit that passes the stream's height gives them back");
}

/// **A source this node does not know streams nothing.** A source is
/// whoever signed a gossip message, and anyone can mint a key, so a flood
/// under fresh identities would otherwise be bounded by nothing.
#[test]
fn a_source_the_node_does_not_know_streams_nothing() {
    let mut assembling = PartStreams::admitting([test_peer(1)].into_iter().collect());
    let mut pending = BTreeMap::new();
    for peer in 2..250u8 {
        for stream in 0..8u64 {
            reassemble_proposal_part(
                &mut assembling,
                &mut pending,
                test_peer(peer),
                chunk_part(stream, 0, 0, PROPOSAL_CHUNK_BYTES),
                test_ctx(),
            );
        }
    }
    assert_eq!(assembling.len(), 0, "nothing is held for a stranger");
    assert_eq!(assembling.buffered_bytes(), 0);
}

/// **A part is its publisher's, whichever peer relays it.** Every node
/// relays what it receives, so the parts of one proposal reach this node
/// through several peers. Filed under the peer that delivered each, they
/// split and the value never reassembles, a validator's part relayed first
/// by a stranger is refused (and gossipsub delivers no second copy), and a
/// stranger's parts relayed by a validator are admitted on that
/// validator's allowance.
///
/// Mutation that bites: hand `reassemble_proposal_part` `from` where
/// `receive_part` hands it the publisher; the relayed proposal never
/// reassembles and the stranger's is held.
#[test]
fn a_part_is_its_publishers_whichever_peer_relays_it() {
    let (publisher, relay, stranger) = (test_peer(1), test_peer(2), test_peer(9));
    let mut assembling = PartStreams::admitting([publisher, relay].into_iter().collect());
    let mut pending = BTreeMap::new();
    let block = sample_block(1);
    let value = EdetValue::from_block(block.clone()).unwrap();
    let msgs = stream_value(EdetAddress(0), EdetHeight::new(1), Round::new(0), Round::Nil, &block, value.id);
    assert!(msgs.len() >= 4, "a stream of several parts");
    let mut result = None;
    for (n, msg) in msgs.into_iter().enumerate() {
        // Delivered in turn by a validator that relays and by a stranger.
        let from = if n % 2 == 0 { relay } else { stranger };
        if let Some(r) = receive_part(&mut assembling, &mut pending, from, Some(publisher), msg, test_ctx()) {
            result = Some(r);
        }
    }
    assert_eq!(result.map(|r| r.validity), Some(Validity::Valid), "the publisher's proposal reassembles");

    // The stranger's own proposal, relayed by the validator, is the stranger's.
    let own = Block { time_secs: block.time_secs + 1, ..block.clone() };
    let own_value = EdetValue::from_block(own.clone()).unwrap();
    for msg in stream_value(EdetAddress(9), EdetHeight::new(1), Round::new(1), Round::Nil, &own, own_value.id) {
        let r = receive_part(&mut assembling, &mut pending, relay, Some(stranger), msg, test_ctx());
        assert!(r.is_none(), "a stranger's proposal is refused whoever relays it");
    }
    assert_eq!(assembling.len(), 0, "nothing is held for the stranger, nor on the relay's allowance");

    // A part naming no publisher is filed under nobody.
    let r = receive_part(&mut assembling, &mut pending, relay, None, init_part(5, 1), test_ctx());
    assert!(r.is_none());
    assert_eq!(assembling.len(), 0, "a part with no publisher opens no stream");
    assert!(!pending.contains_key(&own_value.id));
}

fn init_part(stream: u64, height: u64) -> StreamMessage<EdetProposalPart> {
    StreamMessage::new(
        StreamId::new(Bytes::from(stream.to_be_bytes().to_vec())),
        0,
        StreamContent::Data(EdetProposalPart::Init {
            height: EdetHeight::new(height),
            round: Round::new(0),
            pol_round: Round::Nil,
            proposer: EdetAddress(0),
        }),
    )
}

/// Stream `block` from `peer` through `assembling`.
fn stream_from(
    assembling: &mut PartStreams,
    pending: &mut BTreeMap<EdetValueId, PendingValue>,
    peer: PeerId,
    block: &Block,
) -> Option<ProposedValue<EdetContext>> {
    let value = EdetValue::from_block(block.clone()).unwrap();
    let msgs = stream_value(EdetAddress(0), EdetHeight::new(block.height), Round::new(0), Round::Nil, block, value.id);
    let mut result = None;
    for msg in msgs {
        if let Some(r) = reassemble_proposal_part(assembling, pending, peer, msg, test_ctx()) {
            result = Some(r);
        }
    }
    result
}

/// **One source cannot starve another.** Source 7 leaves as many
/// unfinished proposals for the next height as it may, at the largest a
/// stream carries, and never finishes them; source 8's proposal still
/// reassembles. Under one ceiling shared by every source, 7 filled it and
/// every honest proposal on every node was refused until nothing ever
/// committed again.
#[test]
fn one_source_cannot_starve_another() {
    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    for stream in 0..MAX_STREAMS_PER_PEER as u64 {
        reassemble_proposal_part(&mut assembling, &mut pending, test_peer(7), init_part(stream, 1), test_ctx());
        for seq in 0..MAX_CHUNKS_PER_STREAM as u32 {
            reassemble_proposal_part(
                &mut assembling,
                &mut pending,
                test_peer(7),
                chunk_part(stream, 1 + seq as u64, seq, PROPOSAL_CHUNK_BYTES),
                test_ctx(),
            );
        }
    }
    assert!(assembling.source_bytes(&test_peer(7)) <= MAX_SOURCE_BYTES, "7 holds at most its allowance");
    assert!(
        stream_from(&mut assembling, &mut pending, test_peer(8), &sample_block(1)).is_some(),
        "and 8's proposal reassembles beside it"
    );
}

/// **A stream names a height this node could vote on.** One naming a far
/// height outlived every commit and held its source's slots for ever.
#[test]
fn a_stream_naming_a_height_past_the_next_few_is_refused() {
    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    for (stream, height) in [(0u64, 1_000_000_000u64), (1, 0), (2, 1 + 1 + MAX_DEFER_AHEAD)] {
        reassemble_proposal_part(&mut assembling, &mut pending, test_peer(7), init_part(stream, height), test_ctx());
    }
    assert_eq!(assembling.len(), 0, "no height outside the window opens a stream (at = 0)");
    reassemble_proposal_part(&mut assembling, &mut pending, test_peer(7), init_part(3, 1), test_ctx());
    assert_eq!(assembling.len(), 1, "the next height does");
}

/// **One source adds at most its share of completed proposals before a
/// commit.** Every distinct empty block for the next height screens valid,
/// and each one used to enter `pending` and rewrite the undecided cache
/// in full: without a bound, the writes grew with the square of what one
/// source sent inside one height.
#[test]
fn one_source_adds_at_most_its_share_of_completed_proposals() {
    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    let mut valid = 0;
    for t in 0..10u64 {
        let block = Block { height: 1, time_secs: 30 + t, app_hash: TEST_APP_HASH, txs: Vec::new() };
        if let Some(v) = stream_from(&mut assembling, &mut pending, test_peer(7), &block) {
            assert_eq!(v.validity, Validity::Valid, "fixture: each block screens valid");
            valid += 1;
        }
    }
    assert_eq!(pending.len(), MAX_PENDING_PER_SOURCE, "7 completes {valid} and holds its share");
    let eights = Block { height: 1, time_secs: 25, app_hash: TEST_APP_HASH, txs: Vec::new() };
    assert!(
        stream_from(&mut assembling, &mut pending, test_peer(8), &eights).is_some(),
        "another source is not charged for it"
    );
    assembling.evict_decided(1);
    let again = Block { height: 2, time_secs: 60, app_hash: TEST_APP_HASH, txs: Vec::new() };
    let mut next = BTreeMap::new();
    let ctx = ScreenCtx { at: 1, parent_time: 30, ..test_ctx() };
    let value = EdetValue::from_block(again.clone()).unwrap();
    let mut done = false;
    for msg in stream_value(EdetAddress(0), EdetHeight::new(2), Round::new(0), Round::Nil, &again, value.id) {
        done |= reassemble_proposal_part(&mut assembling, &mut next, test_peer(7), msg, ctx).is_some();
    }
    assert!(done && next.len() == 1, "and a commit gives 7 its share again");
}

/// Within one stream, fresh chunk `seq`s are bounded too — the other
/// unbounded axis, since a single stream id with 2^32 distinct sequence
/// numbers was just as effective as fresh stream ids.
#[test]
fn fresh_chunk_sequences_within_one_stream_are_bounded() {
    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    for seq in 0..5_000u32 {
        reassemble_proposal_part(
            &mut assembling,
            &mut pending,
            test_peer(3),
            chunk_part(0, seq as u64, seq, PROPOSAL_CHUNK_BYTES),
            test_ctx(),
        );
    }
    assert_eq!(assembling.len(), 1);
    assert!(
        assembling.buffered_bytes() <= MAX_STREAM_BYTES,
        "one stream retained {} bytes",
        assembling.buffered_bytes()
    );
}

/// The vendored `PartStreamsMap`'s other restored property: a transport
/// sequence already folded in is dropped. Without it, one slot can be
/// re-sent forever with a byte changed each time — every re-send a
/// distinct gossipsub message that reaches this handler.
#[test]
fn a_repeated_transport_sequence_is_dropped() {
    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    for round in 0..100u32 {
        // Same stream, same transport sequence, different chunk slot each
        // time: only the first may ever be folded in.
        reassemble_proposal_part(
            &mut assembling,
            &mut pending,
            test_peer(4),
            chunk_part(0, 9, round, 4096),
            test_ctx(),
        );
    }
    assert_eq!(assembling.buffered_bytes(), 4096, "only the first part at a given sequence may be retained");
}

/// The censorship half. `stream_id_for` is a pure function of
/// `(height, round)`, so any peer can compute the stream id an honest
/// proposer will use. Sharing one entry per stream id, an injected chunk
/// overwrote the proposer's bytes (last writer wins) and every honest
/// node failed the `Fin` hash check — the round stalls, for as long as
/// the attacker keeps sending. Segregated by peer, the injection lands in
/// the attacker's own entry.
#[test]
fn a_peer_injecting_into_the_proposers_stream_id_cannot_break_the_honest_reassembly() {
    let block = sample_block(1);
    let value = EdetValue::from_block(block.clone()).unwrap();
    let msgs = stream_value(EdetAddress(0), EdetHeight::new(1), Round::new(0), Round::Nil, &block, value.id);
    let stream_id = msgs[0].stream_id.clone();

    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    let mut result = None;
    for msg in msgs {
        // Before each honest part, the attacker writes garbage into every
        // chunk slot of the SAME stream id, from its own peer identity.
        for seq in 0..4u32 {
            reassemble_proposal_part(
                &mut assembling,
                &mut pending,
                test_peer(99),
                StreamMessage::new(
                    stream_id.clone(),
                    seq as u64,
                    StreamContent::Data(EdetProposalPart::Chunk { seq, bytes: vec![0xFF; 64] }),
                ),
                test_ctx(),
            );
        }
        if let Some(r) = reassemble_proposal_part(&mut assembling, &mut pending, test_peer(1), msg, test_ctx()) {
            result = Some(r);
        }
    }

    let proposed = result.expect("the honest stream must still reassemble under a colliding-stream-id injection");
    assert_eq!(proposed.value.id, value.id);
    assert_eq!(proposed.validity, Validity::Valid);
    assert_eq!(pending.len(), 1, "and the honest value is retained for the Decided lookup");
}

/// A commit is what makes a reassembly buffer dead. Before this, only a
/// transport `Fin` ever removed an entry, so a stream for a height that
/// has since been decided — or one that never named a height at all —
/// sat there for the process's life.
#[test]
fn a_commit_evicts_the_streams_it_made_irrelevant() {
    let mut assembling = open_streams();
    let mut pending = BTreeMap::new();
    // Deciding height 5.
    let ctx = ScreenCtx { at: 4, ..test_ctx() };

    // One stream for the height about to be decided, one for the height
    // after it, and one that never sent an Init.
    for (peer, height) in [(1u8, 5u64), (2, 6)] {
        reassemble_proposal_part(
            &mut assembling,
            &mut pending,
            test_peer(peer),
            StreamMessage::new(
                StreamId::new(Bytes::from(vec![peer])),
                0,
                StreamContent::Data(EdetProposalPart::Init {
                    height: EdetHeight::new(height),
                    round: Round::new(0),
                    pol_round: Round::Nil,
                    proposer: EdetAddress(0),
                }),
            ),
            ctx,
        );
    }
    reassemble_proposal_part(&mut assembling, &mut pending, test_peer(3), chunk_part(77, 0, 0, 512), ctx);
    assert_eq!(assembling.len(), 3);

    assembling.evict_decided(5);
    assert_eq!(assembling.len(), 1, "only the stream naming a height ABOVE the one just decided may survive a commit");
    assert_eq!(assembling.buffered_bytes(), 0, "and the unattributable chunk buffer is released");
}
