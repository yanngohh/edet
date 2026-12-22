//! **Seeds: real encodings a fuzzer starts from**, one directory a target
//! under `seeds/`, written by `cargo run --example seeds` (`just fuzz-seeds`).
//!
//! A decoder fed random bytes is refused at its first field, so each seed is a
//! message the node itself writes: a block of signed transactions, an envelope
//! as JSON, a state in each shape this build reads, the engine's messages from
//! their own codec, a sealed envelope, the headers of a valid credential, the
//! pages a corridor partner serves. The two targets whose input is a stream of
//! drawn choices (`apply_sequence`, and the evidence cases of `corridor`) have
//! no encoding a node writes; theirs are fixed pseudo-random streams, a
//! starting point and no more. The third, `apply_structured`, has the draws of
//! seeded runs of the generator it drives, written as the bytes that decode to
//! them (`structured::record`).
//!
//! `accepted` is the claim a seed makes: that its target's first decoder takes
//! it. `tests/corpus.rs` holds the committed files to it, so a seed that went
//! stale under a change of format fails there rather than seeding nothing.

use std::path::Path;

use bytes::Bytes;
use ed25519_dalek::{Signer as _, SigningKey};
use malachitebft_app_channel::app::consensus::LivenessMsg;
use malachitebft_app_channel::app::streaming::{StreamContent, StreamId, StreamMessage};
use malachitebft_app_channel::app::types::codec::Codec;
use malachitebft_app_channel::app::types::sync::{RawDecidedValue, Request, Response, Status};
use malachitebft_app_channel::app::types::{ProposedValue, SignedConsensusMsg};
use malachitebft_core_types::{
    CommitCertificate, ExtendedCommitCertificate, NilOrVal, PolkaCertificate, Round, RoundCertificate,
    RoundCertificateType, SignedMessage, ValidatorProof, Validity, VoteExtensions, VoteType,
};
use malachitebft_peer::PeerId;
use malachitebft_signing::Signer as _;
use malachitebft_sync::{ValueRequest, ValueResponse};
use sha2::{Digest, Sha256};

use edet_node::block::{counter_nonce, dev_consensus_secret, dev_secret, pubkey_of, sign_tx, Block, SignedTx};
use edet_node::engine_codec::EdetCodec;
use edet_node::engine_context::{
    EdetAddress, EdetContext, EdetHeight, EdetProposal, EdetProposalPart, EdetSignature, EdetSigningProvider,
    EdetValue, EdetValueId, EdetVote,
};
use edet_node::serve::sealed::seal_with;
use edet_node::serve::{body_digest, dev_genesis, viewer_auth_message_for};
use edet_state::codec::{self, STATE_SHAPE_STAMP};
use edet_state::corridor::{
    mirrors_page_path, sends_page_path, MirrorRow, MirrorsPage, SendRow, SendsPage, UnitBody, WireMirrorStatus,
    WireSendStatus, UNIT_PATH,
};
use edet_state::shape::{self, s16, s17, s20};
use edet_state::tx::Tx;
use edet_state::types::{ArbTermsWire, Evidence, Key, Party, ProposalKind};

use crate::scene::{self, OURS, PEER};
use crate::wire::CHAIN;
use crate::{engine, parsers, sequence, structured};

/// One seed file.
pub struct Seed {
    pub target: &'static str,
    pub name: String,
    pub bytes: Vec<u8>,
}

fn seed(target: &'static str, name: &str, bytes: Vec<u8>) -> Seed {
    Seed { target, name: name.to_string(), bytes }
}

/// Every seed, in a fixed order, all deterministic.
pub fn all() -> Vec<Seed> {
    let mut out = Vec::new();
    out.extend(blocks());
    out.extend(envelopes());
    out.extend(states());
    out.extend(messages());
    out.extend(streams());
    out.extend(corridors());
    out.extend(sequences());
    out.extend(structured_runs());
    out.extend(sealed());
    out.extend(credentials());
    out.extend(passes());
    out
}

/// Write every seed under `root/<target>/<name>`, replacing what is there.
pub fn write_all(root: &Path) -> std::io::Result<usize> {
    let seeds = all();
    for target in crate::TARGETS.iter().map(|t| t.0) {
        let dir = root.join(target);
        if dir.is_dir() {
            std::fs::remove_dir_all(&dir)?;
        }
        std::fs::create_dir_all(&dir)?;
    }
    for s in &seeds {
        std::fs::write(root.join(s.target).join(&s.name), &s.bytes)?;
    }
    Ok(seeds.len())
}

/// Whether the target's first decoder takes `bytes`: the claim a seed makes.
/// Targets whose input is a stream of drawn choices accept any bytes.
pub fn accepted(target: &str, bytes: &[u8]) -> bool {
    match target {
        "block_decode" => Block::decode(bytes).is_ok(),
        "tx_json" => serde_json::from_slice::<SignedTx>(bytes).is_ok(),
        "state_decode" => {
            shape::RETIRED
                .iter()
                .chain([&STATE_SHAPE_STAMP])
                .any(|&s| shape::read(s, bytes).is_ok())
                || edet_node::fuzzing::snapshot_bytes(bytes).is_ok()
        }
        "engine_codec" => engine_accepts(bytes),
        "corridor" => corridor_accepts(bytes),
        "pass_bytes" => {
            edet_node::pass::Pass::from_bytes(bytes).is_ok()
                || (bytes.len() >= 96 && edet_node::pass::Pass::from_bytes(&bytes[96..]).is_ok())
        }
        "sealed_open" => {
            let sk = SigningKey::from_bytes(&[7u8; 32]);
            edet_node::serve::sealed::open_with(CHAIN, bytes, &sk).is_ok() || bytes.len() >= 60
        }
        "viewer_credential" => {
            let headers = header_lines(bytes);
            let [first, _] = edet_node::fuzzing::viewer_credential(
                scene::dev_state(),
                Some(scene::dev_node_key()),
                &headers,
                scene::CREDENTIAL_METHOD,
                scene::CREDENTIAL_TARGET,
                b"",
                scene::CREDENTIAL_NOW,
            );
            use edet_node::serve::ViewerAuthError::{StaleTimestamp, UnattributedKey};
            // Admitted, or read to the end and refused for a reason that is the
            // credential's and not its bytes'.
            matches!(first, Ok(_) | Err(UnattributedKey(_) | StaleTimestamp))
        }
        _ => true,
    }
}

fn header_lines(data: &[u8]) -> Vec<(&[u8], &[u8])> {
    data.split(|&b| b == b'\n')
        .filter_map(|line| {
            let at = line.iter().position(|&b| b == b':')?;
            let value = &line[at + 1..];
            Some((&line[..at], value.strip_prefix(b" ").unwrap_or(value)))
        })
        .collect()
}

fn engine_accepts(bytes: &[u8]) -> bool {
    use malachitebft_core_types::PolkaCertificate as Polka;
    let Some((&which, rest)) = bytes.split_first() else { return false };
    let b = || Bytes::copy_from_slice(rest);
    let c = EdetCodec;
    match which % engine::KINDS {
        0 => Codec::<SignedConsensusMsg<EdetContext>>::decode(&c, b()).is_ok(),
        1 => Codec::<EdetProposalPart>::decode(&c, b()).is_ok(),
        2 => Codec::<StreamMessage<EdetProposalPart>>::decode(&c, b()).is_ok(),
        3 => Codec::<Status<EdetContext>>::decode(&c, b()).is_ok(),
        4 => Codec::<Request<EdetContext>>::decode(&c, b()).is_ok(),
        5 => Codec::<Response<EdetContext>>::decode(&c, b()).is_ok(),
        6 => Codec::<LivenessMsg<EdetContext>>::decode(&c, b()).is_ok(),
        7 => Codec::<Polka<EdetContext>>::decode(&c, b()).is_ok(),
        8 => Codec::<ValidatorProof<EdetContext>>::decode(&c, b()).is_ok(),
        9 => Codec::<ProposedValue<EdetContext>>::decode(&c, b()).is_ok(),
        _ => edet_node::fuzzing::commit_certificate(rest).is_ok(),
    }
}

fn corridor_accepts(bytes: &[u8]) -> bool {
    use edet_state::corridor::{parse_mirrors_page_path, parse_sends_page_path, MirrorsPage, SendsPage};
    let Some((&which, rest)) = bytes.split_first() else { return false };
    let text = String::from_utf8_lossy(rest);
    match which % parsers::CORRIDOR_KINDS {
        0 => parse_sends_page_path(&text).is_some(),
        1 => parse_mirrors_page_path(&text).is_some(),
        6 => serde_json::from_slice::<SendsPage>(rest).is_ok(),
        7 => serde_json::from_slice::<MirrorsPage>(rest).is_ok(),
        8 => edet_node::corridor::served_unit(rest, PEER).is_ok(),
        9 => edet_node::corridor::served_set(rest, PEER).is_ok(),
        10 => edet_node::corridor::served_rate(rest, OURS).is_ok(),
        12 => edet_node::fuzzing::parse_attest(&text).is_some(),
        13 => edet_node::attest::parse_nonce(&text).is_some(),
        14 => edet_node::attest::parse_recovery_request(&text).is_some(),
        15 => edet_node::attest::parse_recovery_assent(&text).is_some(),
        _ => true,
    }
}

// ----------------------------------------------------------------- blocks --

/// A transaction of dev member `i`'s, signed by it and, where the transition
/// asks, by the others.
fn signed(tx: Tx, n: u64, by: &[u8]) -> SignedTx {
    let secrets: Vec<[u8; 32]> = by.iter().map(|&i| dev_secret(i)).collect();
    sign_tx(CHAIN, tx, counter_nonce(n), 20, &secrets).expect("a transaction signs")
}

/// The dev community's own acts: what a block carries on the ledger the node
/// writes in its tests.
fn dev_txs() -> Vec<SignedTx> {
    let dev = |i: u8| pubkey_of(&dev_secret(i));
    vec![
        signed(
            Tx::Sale {
                seller: Party::Member(0),
                buyer: Party::Key(dev(5)),
                amount: 100.0,
                maturity_epochs: 30,
                arb: Some(ArbTermsWire { arbiters: [1, 2].into(), quorum: 2, window_epochs: 20, award_cap: 50.0 }),
                offline: None,
            },
            1,
            &[0, 5],
        ),
        signed(Tx::DeclareSeed { member: 1, seed: 20_000.0 }, 2, &[1]),
        signed(Tx::Propose { author: 2, kind: ProposalKind::SeedAmendment { amount: 100.5 } }, 3, &[2]),
        signed(Tx::Assent { member: 0, proposal: 0 }, 4, &[0]),
        signed(Tx::MarkExpired { contract: 0 }, 5, &[]),
        signed(
            Tx::CorridorMirror {
                partner: PEER.to_string(),
                n: 0,
                evidence: Evidence {
                    path: sends_page_path(OURS, 0, 1),
                    body: b"{}".to_vec(),
                    nonce: [7u8; 16],
                    attestations: vec![([1u8; 32], 12, [2u8; 64])],
                },
                seller: Party::Member(1),
                maturity_epochs: 30,
                rate_ppb: 1_000_000_000,
            },
            6,
            &[1],
        ),
    ]
}

fn blocks() -> Vec<Seed> {
    let txs = dev_txs();
    let block = |height, txs: Vec<SignedTx>| Block { height, time_secs: 1_800_000_000, app_hash: [3u8; 32], txs };
    vec![
        seed("block_decode", "empty", block(1, vec![]).encode().expect("encodes")),
        seed("block_decode", "one_sale", block(2, txs[..1].to_vec()).encode().expect("encodes")),
        seed("block_decode", "governance", block(3, txs[1..5].to_vec()).encode().expect("encodes")),
        seed("block_decode", "corridor_mirror", block(4, txs[5..].to_vec()).encode().expect("encodes")),
        seed("block_decode", "every_kind", block(5, txs).encode().expect("encodes")),
    ]
}

fn envelopes() -> Vec<Seed> {
    dev_txs()
        .into_iter()
        .enumerate()
        .map(|(i, stx)| seed("tx_json", &format!("envelope_{i}.json"), serde_json::to_vec(&stx).expect("writes")))
        .collect()
}

// ----------------------------------------------------------------- states --

/// The digest a snapshot of `shape` carries: the shape, the height and the
/// state (`store::shaped_snapshot_digest`), written out here so a file can be
/// built round a payload. `accepted` holds it to the store's own reading.
fn snapshot_file(shape: u32, height: u64, payload: &[u8]) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(shape.to_le_bytes());
    h.update(height.to_le_bytes());
    h.update(payload);
    let digest: [u8; 32] = h.finalize().into();
    [&b"EDETSNP3"[..], &shape.to_le_bytes(), &height.to_le_bytes(), &digest, payload].concat()
}

fn states() -> Vec<Seed> {
    let dev = dev_genesis(3);
    let founded = sequence::founded_state(true);
    let now = STATE_SHAPE_STAMP;
    let mut out = vec![
        seed("state_decode", &format!("dev_genesis_shape_{now}"), codec::encode(&dev).expect("encodes")),
        seed("state_decode", "dev_genesis_shape_20", codec::encode(&s20::State::from(&dev)).expect("encodes")),
        seed("state_decode", "dev_genesis_shape_17", codec::encode(&s17::State::from(&dev)).expect("encodes")),
        seed("state_decode", "dev_genesis_shape_16", codec::encode(&s16::State::from(&dev)).expect("encodes")),
        seed("state_decode", &format!("founded_shape_{now}"), codec::encode(&founded).expect("encodes")),
        seed("state_decode", "founded_shape_20", codec::encode(&s20::State::from(&founded)).expect("encodes")),
        seed("state_decode", "founded_shape_17", codec::encode(&s17::State::from(&founded)).expect("encodes")),
        seed("state_decode", "founded_shape_16", codec::encode(&s16::State::from(&founded)).expect("encodes")),
    ];
    let payload = codec::encode(&dev).expect("encodes");
    out.push(seed("state_decode", &format!("snapshot_file_shape_{now}"), snapshot_file(now, 40, &payload)));
    let old = codec::encode(&s20::State::from(&dev)).expect("encodes");
    out.push(seed("state_decode", "snapshot_file_shape_20", snapshot_file(20, 40, &old)));
    let old = codec::encode(&s17::State::from(&dev)).expect("encodes");
    out.push(seed("state_decode", "snapshot_file_shape_17", snapshot_file(17, 40, &old)));
    let old = codec::encode(&s16::State::from(&dev)).expect("encodes");
    out.push(seed("state_decode", "snapshot_file_shape_16", snapshot_file(16, 40, &old)));
    out
}

// ---------------------------------------------------------------- engine --

fn provider(i: u8) -> EdetSigningProvider {
    EdetSigningProvider::new(SigningKey::from_bytes(&dev_secret(i)), CHAIN.to_string())
}

fn vote(kind: VoteType, height: u64, round: u32, value: NilOrVal<EdetValueId>, who: u64) -> EdetVote {
    EdetVote {
        vote_type: kind,
        height: EdetHeight::new(height),
        round: Round::new(round),
        value_id: value,
        address: EdetAddress(who),
        extension: None,
    }
}

fn signed_vote(v: EdetVote) -> SignedMessage<EdetContext, EdetVote> {
    futures::executor::block_on(provider(v.address.0 as u8).sign_vote(v))
        .expect("a vote signs")
        .expect("a held key never declines")
}

fn prefixed<T>(which: u8, message: &T) -> Vec<u8>
where
    EdetCodec: Codec<T>,
{
    let mut out = vec![which];
    out.extend_from_slice(&EdetCodec.encode(message).expect("a message encodes"));
    out
}

/// The messages the engine's codec carries, each behind its selector byte.
fn messages() -> Vec<Seed> {
    let value_id = EdetValueId([5u8; 32]);
    let block = Block { height: 5, time_secs: 1_800_000_000, app_hash: [0u8; 32], txs: dev_txs()[1..2].to_vec() };
    let value = EdetValue::from_block(block.clone()).expect("a value");
    let proposal = EdetProposal {
        height: EdetHeight::new(5),
        round: Round::new(0),
        value: value.clone(),
        pol_round: Round::Nil,
        address: EdetAddress(1),
    };
    let signed_proposal = futures::executor::block_on(provider(1).sign_proposal(proposal))
        .expect("a proposal signs")
        .expect("a held key never declines");
    let precommit = |who: u64| signed_vote(vote(VoteType::Precommit, 4, 0, NilOrVal::Val(value_id), who));
    let prevote = |who: u64| signed_vote(vote(VoteType::Prevote, 2, 1, NilOrVal::Val(value_id), who));
    let nil = |who: u64| signed_vote(vote(VoteType::Precommit, 2, 1, NilOrVal::Nil, who));

    let certificate =
        CommitCertificate::new(EdetHeight::new(4), Round::new(0), value_id, (0..3).map(precommit).collect());
    let polka = PolkaCertificate::new(EdetHeight::new(2), Round::new(1), value_id, (0..2).map(prevote).collect());
    let skip = RoundCertificate::new_from_votes(
        EdetHeight::new(2),
        Round::new(1),
        RoundCertificateType::Skip,
        (0..2).map(nil).collect(),
    );
    let peer_id = PeerId::from_bytes(&[0x00, 0x04, 1, 2, 3, 4]).expect("an identity multihash");
    let response = Response::ValueResponse(ValueResponse::new(
        EdetHeight::new(5),
        vec![RawDecidedValue::new(
            Bytes::from(block.encode().expect("encodes")),
            ExtendedCommitCertificate::from_commit_certificate_and_extensions(certificate, VoteExtensions::default()),
        )],
    ));
    let proposed = ProposedValue {
        height: EdetHeight::new(5),
        round: Round::new(0),
        valid_round: Round::Nil,
        proposer: EdetAddress(1),
        value,
        validity: Validity::Valid,
    };
    let proof = ValidatorProof::<EdetContext>::new(
        pubkey_of(&dev_consensus_secret(0)).to_vec(),
        vec![0x00, 0x04, 1, 2, 3, 4],
        EdetSignature(SigningKey::from_bytes(&dev_consensus_secret(0)).sign(b"validator").to_bytes()),
    );
    // What the store keeps of a certificate: height, round, value id and each
    // signature with its address, in the consensus encoding.
    let stored = (
        EdetHeight::new(4),
        Round::new(0),
        value_id,
        (0..3u64)
            .map(|who| (EdetAddress(who), precommit(who).signature.0.to_vec()))
            .collect::<Vec<(EdetAddress, Vec<u8>)>>(),
    );
    let mut stored_bytes = vec![10u8];
    stored_bytes.extend(codec::encode(&stored).expect("a certificate encodes"));

    vec![
        seed("engine_codec", "vote", prefixed(0, &SignedConsensusMsg::Vote(precommit(0)))),
        seed("engine_codec", "proposal", prefixed(0, &SignedConsensusMsg::Proposal(signed_proposal))),
        seed(
            "engine_codec",
            "status",
            prefixed(
                3,
                &Status::<EdetContext> {
                    peer_id,
                    tip_height: EdetHeight::new(10),
                    history_min_height: EdetHeight::new(1),
                },
            ),
        ),
        seed(
            "engine_codec",
            "value_request",
            prefixed(
                4,
                &Request::<EdetContext>::ValueRequest(ValueRequest::new(EdetHeight::new(9)..=EdetHeight::new(12))),
            ),
        ),
        seed("engine_codec", "value_response", prefixed(5, &response)),
        seed("engine_codec", "liveness_vote", prefixed(6, &LivenessMsg::Vote(prevote(1)))),
        seed("engine_codec", "liveness_polka", prefixed(6, &LivenessMsg::PolkaCertificate(polka.clone()))),
        seed("engine_codec", "liveness_skip", prefixed(6, &LivenessMsg::<EdetContext>::SkipRoundCertificate(skip))),
        seed("engine_codec", "polka_certificate", prefixed(7, &polka)),
        seed("engine_codec", "validator_proof", prefixed(8, &proof)),
        seed("engine_codec", "proposed_value", prefixed(9, &proposed)),
        seed("engine_codec", "stored_certificate", stored_bytes),
    ]
}

/// The proposal parts a proposer streams, each as a stream message.
fn streams() -> Vec<Seed> {
    let id = StreamId::new(Bytes::from_static(b"stream-42"));
    let part = |n: u64, content: StreamContent<EdetProposalPart>| StreamMessage::new(id.clone(), n, content);
    let init = EdetProposalPart::Init {
        height: EdetHeight::new(7),
        round: Round::new(0),
        pol_round: Round::Nil,
        proposer: EdetAddress(0),
    };
    let block = Block { height: 7, time_secs: 1_800_000_000, app_hash: [0u8; 32], txs: dev_txs()[..2].to_vec() };
    let chunk = EdetProposalPart::Chunk { seq: 0, bytes: block.encode().expect("encodes") };
    let fin = EdetProposalPart::Fin { block_hash: block.hash().expect("hashes") };
    vec![
        seed("engine_codec", "stream_init", prefixed(2, &part(0, StreamContent::Data(init.clone())))),
        seed("engine_codec", "stream_chunk", prefixed(2, &part(1, StreamContent::Data(chunk.clone())))),
        seed("engine_codec", "stream_fin", prefixed(2, &part(2, StreamContent::Data(fin.clone())))),
        seed("engine_codec", "stream_end", prefixed(2, &part(3, StreamContent::<EdetProposalPart>::Fin))),
        seed("engine_codec", "part_init", prefixed(1, &init)),
        seed("engine_codec", "part_chunk", prefixed(1, &chunk)),
        seed("engine_codec", "part_fin", prefixed(1, &fin)),
    ]
}

// --------------------------------------------------------------- corridor --

fn selected(which: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![which];
    out.extend_from_slice(body);
    out
}

/// A pseudo-random stream of `n` bytes, fixed by `salt`: what a target whose
/// input is a sequence of drawn choices starts from.
pub fn stream(salt: u64, n: usize) -> Vec<u8> {
    let mut x = salt.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

fn corridors() -> Vec<Seed> {
    let beneficiary: String = scene::partner().public(0).iter().map(|b| format!("{b:02x}")).collect();
    let page = SendsPage {
        partner: OURS.into(),
        chain_id: PEER.into(),
        from: 0,
        next_send: 2,
        sends: (0..2)
            .map(|n| SendRow {
                n,
                sender: 4,
                beneficiary: beneficiary.clone(),
                amount_minor: 5_000 + n,
                day: 0,
                status: WireSendStatus::Sent,
                route: vec![],
                forwarded_from: None,
            })
            .collect(),
        protocol: codec::PROTOCOL_VERSION,
    };
    let mirrors = MirrorsPage {
        partner: OURS.into(),
        chain_id: PEER.into(),
        from: 0,
        next_mirror: 1,
        rows: vec![
            MirrorRow { n: 0, status: WireMirrorStatus::Mirrored },
            MirrorRow { n: 1, status: WireMirrorStatus::Pending },
        ],
        protocol: codec::PROTOCOL_VERSION,
    };
    let validators = serde_json::json!({
        "chain_id": PEER,
        "validators": scene::partner().set().iter().map(|(k, p)| {
            serde_json::json!({ "consensus_key": k.iter().map(|b| format!("{b:02x}")).collect::<String>(), "power": p })
        }).collect::<Vec<_>>(),
    });
    let row =
        serde_json::json!({ "partner": OURS, "status": "open", "rate_ppb": 1_000_000_000u64, "forwarding": true });
    let attest = {
        let digest = edet_state::attest::attest_digest(PEER, 12, "GET", UNIT_PATH, &[7u8; 16], b"{}");
        let signature: String = scene::partner().sign(0, &digest).iter().map(|b| format!("{b:02x}")).collect();
        let key: String = scene::partner().public(0).iter().map(|b| format!("{b:02x}")).collect();
        format!("12.{key}.{signature}")
    };
    // The set the request carries, its powers one and two LEB128 bytes long,
    // and the fingerprint it hashes to: a request reads only where they agree.
    let set = vec![([2u8; 32], 1), ([3u8; 32], 300)];
    let request = edet_node::attest::recovery_request_code(&edet_node::attest::RecoveryRequest {
        from_chain_id: "edet old".into(),
        height: 9,
        app_hash: [1u8; 32],
        to_chain_id: "edet-new".into(),
        fingerprint: edet_node::attest::set_fingerprint(&set),
        set,
        day: 20_000,
    });
    let assent = edet_node::attest::recovery_assent_code(&edet_node::attest::RecoveryAssent {
        member: 1,
        key: pubkey_of(&dev_secret(1)),
        signature: [9u8; 64],
        to_chain_id: "edet-new".into(),
    });
    let nonce: String = [0xAB; 16].iter().map(|b| format!("{b:02x}")).collect();
    vec![
        seed("corridor", "sends_path", selected(0, sends_page_path(OURS, 40, 128).as_bytes())),
        seed("corridor", "mirrors_path", selected(1, mirrors_page_path(OURS, 3, 7).as_bytes())),
        seed("corridor", "evidence_a", selected(2, &stream(1, 96))),
        seed("corridor", "evidence_b", selected(3, &stream(2, 160))),
        seed("corridor", "evidence_c", selected(4, &stream(3, 96))),
        seed("corridor", "evidence_d", selected(5, &stream(4, 200))),
        seed("corridor", "sends_page", selected(6, &serde_json::to_vec(&page).expect("writes"))),
        seed("corridor", "mirrors_page", selected(7, &serde_json::to_vec(&mirrors).expect("writes"))),
        seed(
            "corridor",
            "unit",
            selected(
                8,
                &serde_json::to_vec(&UnitBody { chain_id: PEER.into(), v_base_minor: 100_000 }).expect("writes"),
            ),
        ),
        seed("corridor", "validators", selected(9, &serde_json::to_vec(&validators).expect("writes"))),
        seed("corridor", "row", selected(10, &serde_json::to_vec(&row).expect("writes"))),
        seed("corridor", "assemble_a", selected(11, &stream(5, 300))),
        seed("corridor", "assemble_b", selected(11, &stream(6, 600))),
        seed("corridor", "attest_header", selected(12, attest.as_bytes())),
        seed("corridor", "nonce", selected(13, nonce.as_bytes())),
        seed("corridor", "recovery_request", selected(14, request.as_bytes())),
        seed("corridor", "recovery_assent", selected(15, assent.as_bytes())),
        seed("corridor", "runs", selected(16, &stream(7, 40))),
        seed("corridor", "send_row", selected(16, &serde_json::to_vec(&page.sends[0]).expect("writes"))),
    ]
}

// -------------------------------------------------------------- sequences --

/// Streams of drawn choices for the transition function: of a hundred and
/// twenty fixed streams, the six that get the most transactions accepted, the
/// refusals breaking ties. A stream that screens or refuses everything is a
/// poor place to start a search from, and the harness is deterministic, so the
/// choice is too.
fn sequences() -> Vec<Seed> {
    let mut streams: Vec<(sequence::Reach, u64, Vec<u8>)> = (0..120u64)
        .map(|salt| {
            let bytes = stream(1_000 + salt, 3_000);
            (sequence::apply_sequence_reach(&bytes), salt, bytes)
        })
        .collect();
    streams.sort_by_key(|(reach, salt, _)| (std::cmp::Reverse((reach.accepted, reach.refused)), *salt));
    streams
        .into_iter()
        .take(6)
        .enumerate()
        .map(|(i, (_, _, bytes))| seed("apply_sequence", &format!("stream_{i}"), bytes))
        .collect()
}

/// The draws of seeded runs of the adversarial generator, as `apply_structured`
/// reads them: of the first forty, the six whose runs drove the most facts into
/// rows (the accepted breaking ties), among those whose shapes stream fits the
/// input. A fuzz run starts from scenes that already hold a default, a levy, a
/// panel and a re-denomination, and is not asked to find them in zeros.
fn structured_runs() -> Vec<Seed> {
    let mut runs: Vec<(usize, u64, u64, Vec<u8>)> = (0..40u64)
        .filter_map(|index| structured::record(index).map(|(bytes, t)| (t.breadth(), t.accepted(), index, bytes)))
        .collect();
    runs.sort_by_key(|(breadth, accepted, index, _)| {
        (std::cmp::Reverse(*breadth), std::cmp::Reverse(*accepted), *index)
    });
    runs.into_iter()
        .take(6)
        .map(|(_, _, index, bytes)| seed("apply_structured", &format!("seed_{index}"), bytes))
        .collect()
}

// ----------------------------------------------------------------- sealed --

fn sealed() -> Vec<Seed> {
    let to = SigningKey::from_bytes(&[7u8; 32]).verifying_key().to_bytes();
    let envelope = seal_with(CHAIN, &to, br#"{"id":0,"debt":120.5}"#, [0x11; 32], [0x22; 24]).expect("seals");
    // The layout the second half of the target reads: the ephemeral secret, the
    // nonce, the field to change, the change, where, and the plaintext.
    let mut layout = Vec::new();
    layout.extend_from_slice(&[0x33; 32]);
    layout.extend_from_slice(&[0x44; 24]);
    layout.extend_from_slice(&[3, 0x10, 5, 0]);
    layout.extend_from_slice(br#"{"members":[0,1,2]}"#);
    vec![seed("sealed_open", "envelope.json", envelope), seed("sealed_open", "layout", layout)]
}

// ----------------------------------------------------------------- passes --

/// A pass as a node writes it, one naming every key an account may hold at
/// the count's end, and a stranger's answer: a validator's key, its signature
/// and the pass.
fn passes() -> Vec<Seed> {
    use edet_node::pass::{digest, Pass, MAX_PASS_KEYS};

    let pass = Pass {
        chain_id: CHAIN.to_string(),
        member: 7,
        keys: vec![[0x21; 32]],
        read_epoch: 40,
        good_until: 43,
        top: 12_000,
        ceiling: 20_192,
    };
    let full = Pass {
        keys: (1..=MAX_PASS_KEYS as u8).map(|i| [i; 32]).collect(),
        good_until: 40 + edet_kernel::constants::MAX_PASS_LIFE_EPOCHS,
        top: edet_state::count::MAX_COUNT,
        ceiling: edet_state::count::MAX_COUNT,
        ..pass.clone()
    };
    let signer = SigningKey::from_bytes(&[0x55; 32]);
    let bytes = pass.to_bytes();
    let mut answer = signer.verifying_key().to_bytes().to_vec();
    answer.extend_from_slice(&signer.sign(&digest(&bytes)).to_bytes());
    answer.extend_from_slice(&bytes);
    vec![
        seed("pass_bytes", "pass", bytes),
        seed("pass_bytes", "full", full.to_bytes()),
        seed("pass_bytes", "answer", answer),
    ]
}

// ------------------------------------------------------------ credentials --

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The headers of a credential `secret` signs for a read of the target the
/// credential target asks over, at `ts`, naming the member or the key.
fn credential(secret: &[u8; 32], by: Option<u64>, node: Option<&Key>, ts: u64) -> Vec<u8> {
    let sk = SigningKey::from_bytes(secret);
    let nonce = hex(&[0x5A; 16]);
    let message = viewer_auth_message_for(
        scene::OURS,
        node,
        scene::CREDENTIAL_METHOD,
        scene::CREDENTIAL_TARGET,
        &body_digest(b""),
        ts,
        &nonce,
    );
    let signature = sk.sign(&message).to_bytes();
    let mut lines = vec![
        match by {
            Some(id) => format!("x-edet-viewer: {id}"),
            None => format!("x-edet-viewer-key: {}", hex(&sk.verifying_key().to_bytes())),
        },
        format!("x-edet-viewer-sig: {}", hex(&signature)),
        format!("x-edet-viewer-ts: {ts}"),
        format!("x-edet-viewer-nonce: {nonce}"),
    ];
    if let Some(node) = node {
        lines.push(format!("x-edet-viewer-node: {}", hex(node)));
    }
    lines.join("\n").into_bytes()
}

fn credentials() -> Vec<Seed> {
    let now = scene::CREDENTIAL_NOW;
    let node = scene::dev_node_key();
    vec![
        seed("viewer_credential", "member", credential(&dev_secret(1), Some(1), None, now)),
        seed("viewer_credential", "member_for_this_node", credential(&dev_secret(0), Some(0), Some(&node), now - 5)),
        seed("viewer_credential", "key", credential(&dev_secret(2), None, None, now + 20)),
        seed("viewer_credential", "stranger_key", credential(&[0x42; 32], None, None, now)),
        seed("viewer_credential", "stale", credential(&dev_secret(1), Some(1), None, now - 3_600)),
    ]
}
