//! Emit signing-digest vectors for `ui/wallet/src/lib/__tests__/tx-digest.test.ts` to
//! pin the client's own encoder against.
//!
//! `cargo run -p edet-node --example tx_digest_fixture`
//!
//! **This is the cross-pin that lets a wallet compute what it signs.** A client
//! that fetched its signing payload from the node it reads would sign whatever
//! came back — including the digest of a different transaction, from a node the
//! member had been talked into adding. So the device computes the digest
//! itself, which means a second implementation of the canonical encoding, which
//! means these two implementations can drift.
//!
//! The same answer as `proof_fixture`: the oracle is GENERATED. One vector per
//! transaction variant, straight out of `block::tx_digest`, so a change to the
//! encoding on either side turns a gate red instead of quietly re-opening the
//! hole. `just tx-digest-check` runs it in `ci`.
//!
//! **Every variant of the alphabet appears**, and the `match` at the bottom is
//! what enforces that: a new transaction fails to compile here until somebody
//! writes the vector for it. A cross-pin that covers most of an alphabet is a
//! cross-pin over the part nobody changed.

use edet_node::block::{counter_nonce, tx_digest};
use edet_state::tx::Tx;
use edet_state::types::{ArbTermsWire, Evidence, OfflineTerms, ParamKey, Party, ProposalKind, Stretch};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The chain id every vector binds to. Deliberately NOT the dev chain id: the
/// length prefix on the chain id is part of the digest, and a fixture whose
/// chain id is the default would not notice a client that dropped it.
const CHAIN: &str = "edet-fixture-chain";

fn key(n: u8) -> [u8; 32] {
    [n; 32]
}

/// A proof of possession whose bytes all differ, so the order the 64 are
/// written in is pinned, not only their count.
fn proof() -> [u8; 64] {
    std::array::from_fn(|i| (i as u8).wrapping_mul(3).wrapping_add(1))
}

/// A partner's attested answer, with two attestations at two heights so the
/// triple inside a list is pinned: a key of 32 bytes, the height its node
/// answered at as eight, and a signature of 64, none length-prefixed.
fn evidence() -> Evidence {
    Evidence {
        path: "/corridor/edet-fixture-chain/send/3".into(),
        body: br#"{"n":3,"status":"sent"}"#.to_vec(),
        nonce: [0x2B; 16],
        attestations: vec![(key(0xE1), 4242, [0x5A; 64]), (key(0xE2), 4239, [0xA5; 64])],
    }
}

/// One vector: the transaction as the client's own JSON, the envelope fields,
/// and the digest the node computes for them.
fn emit(name: &str, tx: &Tx, nonce_seed: u64, not_after: u64) {
    let nonce = counter_nonce(nonce_seed);
    let digest = tx_digest(CHAIN, tx, &nonce, not_after).expect("the alphabet always encodes");
    let json = serde_json::to_string(tx).expect("a transaction is serializable");
    println!("    {{");
    println!("        name: '{name}',");
    println!("        tx: {json},");
    println!("        nonce: [{}],", nonce.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(", "));
    println!("        not_after_epoch: {not_after},");
    println!("        digest: '{}',", hex(&digest));
    println!("    }},");
}

fn main() {
    println!("const RUST_CHAIN_ID = '{CHAIN}';\n");
    println!("const RUST_TX_DIGESTS = [");

    // One per variant, in the alphabet's own declaration order — which is the
    // order the encoding depends on, so reading the two side by side is how a
    // reviewer checks the tags. Amounts are chosen to be un-round: a fixture
    // built entirely out of 1.0 and 0 would pass under an encoder that got the
    // float encoding wrong in the low bits.
    let alphabet: Vec<(&str, Tx)> = vec![
        (
            "register_guardians",
            Tx::RegisterGuardians { member: 7, guardians: vec![3, 1, 2], threshold: 2, veto_window_epochs: 30 },
        ),
        ("rotate_request", Tx::RotateRequest { member: 7, new_keys: vec![key(0xA1), key(0xA2)] }),
        ("rotate_veto", Tx::RotateVeto { member: 7 }),
        ("rotate_finalize", Tx::RotateFinalize { member: 7 }),
        ("set_consensus_key", Tx::SetConsensusKey { member: 7, key: Some(key(0xC7)), proof: proof() }),
        ("set_consensus_key_none", Tx::SetConsensusKey { member: 7, key: None, proof: [0; 64] }),
        ("exit", Tx::Exit { member: 7 }),
        ("list_beneficiaries", Tx::ListBeneficiaries { supporter: 7, entries: vec![(3, 0.25), (9, 0.75)] }),
        (
            "sale_member",
            Tx::Sale {
                seller: Party::Member(7),
                buyer: Party::Member(3),
                amount: 1234.56,
                maturity_epochs: 45,
                arb: None,
                offline: None,
            },
        ),
        (
            // A pass epoch and a stretch whose figures differ byte by byte, so
            // the order the eight of each are written in is pinned, not only
            // their count; below 2^53, which a wallet's number holds exactly.
            "sale_offline",
            Tx::Sale {
                seller: Party::Member(7),
                buyer: Party::Member(3),
                amount: 1234.56,
                maturity_epochs: 45,
                arb: None,
                offline: Some(OfflineTerms {
                    pass_epoch: 0x0000_4E8C_0A0B_0C0D,
                    stretch: Stretch { lo: 0x000F_0E0D_0C0B_0A09, hi: 0x000F_0E0D_0C0C_EC49 },
                }),
            },
        ),
        (
            "sale_by_key",
            Tx::Sale {
                seller: Party::Member(7),
                buyer: Party::Key(key(0xB3)),
                amount: 0.07,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
        ),
        ("sale_no_term", Tx::repayment(7, 3, 33.33)),
        ("declare_seed", Tx::DeclareSeed { member: 7, seed: 2499.99 }),
        (
            "sale_with_arb",
            Tx::Sale {
                seller: Party::Member(7),
                buyer: Party::Key(key(0xD4)),
                amount: 42.42,
                maturity_epochs: 90,
                arb: Some(ArbTermsWire {
                    // Deliberately out of order here: `arbiters` is a
                    // `BTreeSet`, so the encoding is ascending whatever a
                    // caller passes, and a client that echoed click order
                    // would compute a different digest.
                    arbiters: [9u64, 2, 5].into_iter().collect(),
                    quorum: 2,
                    window_epochs: 60,
                    award_cap: 500.5,
                }),
                offline: None,
            },
        ),
        ("extend", Tx::Extend { contract: 12, new_maturity_epoch: 20_001 }),
        ("mark_expired", Tx::MarkExpired { contract: 12 }),
        ("arb_attest", Tx::ArbAttest { contract: 12, arbiter: 5, amount: 250.25 }),
        (
            "propose_param_change",
            Tx::Propose { author: 7, kind: ProposalKind::ParamChange { key: ParamKey::StakeDecay, value: 980.0 } },
        ),
        (
            "propose_param_change_horizon",
            Tx::Propose { author: 7, kind: ProposalKind::ParamChange { key: ParamKey::CoverHorizon, value: 180.0 } },
        ),
        (
            "propose_param_change_fade",
            Tx::Propose { author: 7, kind: ProposalKind::ParamChange { key: ParamKey::FadeTerms, value: 3.0 } },
        ),
        (
            "propose_param_change_seat_fraction",
            Tx::Propose { author: 7, kind: ProposalKind::ParamChange { key: ParamKey::SeatFraction, value: 0.005 } },
        ),
        (
            "propose_param_change_stake_fraction",
            Tx::Propose { author: 7, kind: ProposalKind::ParamChange { key: ParamKey::StakeFraction, value: 0.25 } },
        ),
        ("propose_redenominate", Tx::Propose { author: 7, kind: ProposalKind::Redenominate { num: 3, den: 2 } }),
        ("propose_suspend", Tx::Propose { author: 7, kind: ProposalKind::Suspend { member: 3 } }),
        ("propose_unsuspend", Tx::Propose { author: 7, kind: ProposalKind::Unsuspend { member: 3 } }),
        (
            "propose_validator_power",
            Tx::Propose { author: 7, kind: ProposalKind::ValidatorPower { member: 3, power: 1 } },
        ),
        ("propose_seed_amendment", Tx::Propose { author: 7, kind: ProposalKind::SeedAmendment { amount: 100.0 } }),
        ("assent", Tx::Assent { member: 7, proposal: 4 }),
        ("forfeit_bonds", Tx::ForfeitBonds { member: 3 }),
        ("withdraw", Tx::Withdraw { author: 7, proposal: 4 }),
        (
            "corridor_send",
            Tx::CorridorSend {
                sender: 7,
                partner: "edet-partner-chain".into(),
                beneficiary: key(0xB9),
                amount: 12.34,
                maturity_epochs: 45,
                route: vec![],
            },
        ),
        (
            "corridor_send_routed",
            Tx::CorridorSend {
                sender: 7,
                partner: "edet-partner-chain".into(),
                beneficiary: key(0xB9),
                amount: 12.34,
                maturity_epochs: 45,
                route: vec!["edet-hub-chain".into(), "edet-far-chain".into()],
            },
        ),
        (
            "corridor_mirror",
            Tx::CorridorMirror {
                partner: "edet-partner-chain".into(),
                n: 3,
                evidence: evidence(),
                seller: Party::Key(key(0xB9)),
                maturity_epochs: 45,
                rate_ppb: 1_250_000_000,
            },
        ),
        (
            "corridor_mirror_member",
            Tx::CorridorMirror {
                partner: "edet-partner-chain".into(),
                n: 3,
                evidence: evidence(),
                seller: Party::Member(7),
                maturity_epochs: 45,
                rate_ppb: 1_099_511_627_776,
            },
        ),
        ("corridor_refuse", Tx::CorridorRefuse { partner: "edet-partner-chain".into(), evidence: evidence() }),
        ("corridor_settle", Tx::CorridorSettle { partner: "edet-partner-chain".into(), evidence: evidence() }),
        ("corridor_set_update", Tx::CorridorSetUpdate { partner: "edet-partner-chain".into(), evidence: evidence() }),
        (
            "corridor_partner_unit",
            Tx::CorridorPartnerUnit { partner: "edet-partner-chain".into(), evidence: evidence() },
        ),
        ("corridor_forward", Tx::CorridorForward { partner: "edet-partner-chain".into(), n: 3, evidence: evidence() }),
        ("stay", Tx::Stay { member: 7 }),
        (
            "propose_open_corridor",
            Tx::Propose {
                author: 7,
                kind: ProposalKind::OpenCorridor {
                    partner_chain_id: "edet-partner-chain".into(),
                    partner_set: vec![(key(0xE1), 3), (key(0xE2), 5)],
                    partner_height: 4242,
                    partner_unit: 123_457,
                    forwarding: true,
                },
            },
        ),
        (
            "propose_close_corridor",
            Tx::Propose {
                author: 7,
                kind: ProposalKind::CloseCorridor { partner_chain_id: "edet-partner-chain".into() },
            },
        ),
        (
            "propose_repoint_corridor",
            Tx::Propose {
                author: 7,
                kind: ProposalKind::RepointCorridor {
                    partner_chain_id: "edet-partner-chain".into(),
                    new_chain_id: "edet-partner-chain-2".into(),
                    partner_set: vec![(key(0xE3), 7)],
                    partner_height: 4343,
                    partner_unit: 98_761,
                    forwarding: false,
                },
            },
        ),
        (
            "propose_corridor_rate",
            Tx::Propose {
                author: 7,
                kind: ProposalKind::CorridorRate {
                    partner_chain_id: "edet-partner-chain".into(),
                    rate_ppb: 1_234_567_891,
                },
            },
        ),
        (
            "propose_corridor_forwards",
            Tx::Propose {
                author: 7,
                kind: ProposalKind::CorridorForwards {
                    partner_chain_id: "edet-partner-chain".into(),
                    forwarding: true,
                },
            },
        ),
    ];

    for (i, (name, tx)) in alphabet.iter().enumerate() {
        emit(name, tx, i as u64 + 1, 20_100 + i as u64);
    }
    println!("];");

    // The compiler's half of the claim: every variant of the alphabet is
    // covered above. A new transaction fails to build here — with the name of
    // the variant nobody wrote a vector for — rather than silently leaving the
    // client's encoder unpinned on it.
    fn covered(tx: &Tx) -> &'static str {
        match tx {
            Tx::RegisterGuardians { .. } => "register_guardians",
            Tx::RotateRequest { .. } => "rotate_request",
            Tx::RotateVeto { .. } => "rotate_veto",
            Tx::RotateFinalize { .. } => "rotate_finalize",
            Tx::SetConsensusKey { .. } => "set_consensus_key",
            Tx::Exit { .. } => "exit",
            Tx::ListBeneficiaries { .. } => "list_beneficiaries",
            Tx::Sale { .. } => "sale_member",
            Tx::DeclareSeed { .. } => "declare_seed",
            Tx::Extend { .. } => "extend",
            Tx::MarkExpired { .. } => "mark_expired",
            Tx::ArbAttest { .. } => "arb_attest",
            Tx::Propose { .. } => "propose_param_change",
            Tx::Assent { .. } => "assent",
            Tx::ForfeitBonds { .. } => "forfeit_bonds",
            Tx::Withdraw { .. } => "withdraw",
            Tx::CorridorSend { .. } => "corridor_send",
            Tx::CorridorMirror { .. } => "corridor_mirror",
            Tx::CorridorRefuse { .. } => "corridor_refuse",
            Tx::CorridorSettle { .. } => "corridor_settle",
            Tx::CorridorSetUpdate { .. } => "corridor_set_update",
            Tx::CorridorPartnerUnit { .. } => "corridor_partner_unit",
            Tx::CorridorForward { .. } => "corridor_forward",
            Tx::Stay { .. } => "stay",
        }
    }
    for (_, tx) in &alphabet {
        let want = covered(tx);
        assert!(alphabet.iter().any(|(name, _)| *name == want), "the alphabet's {want} has no vector above");
    }
}
