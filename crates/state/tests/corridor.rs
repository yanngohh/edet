//! **Corridors: a payment between two ledgers, by evidence the partner's
//! validators signed.** The partner here is a set of real Ed25519 keys; every
//! piece of evidence a probe hands the ledger is signed with them over the
//! attestation message (`edet_state::attest::attest_digest`), so a probe that
//! expects a refusal is refused for the rule it names and not for a forgery
//! the fixture could not make.

mod common;

use common::*;
use ed25519_dalek::{Signer, SigningKey};
use edet_kernel::constants::{CORRIDOR_WAIT_DAYS as WAIT, CORRIDOR_WINDOW as W};
use edet_state::attest::attest_digest;
use edet_state::corridor::{
    entered_day, handling_of, mirrored_below, mirrors_page_path, parse_sends_page_path, screen_crank, sends_page_path,
    unhandled_numbers, unit_step_holds, verify_evidence, verify_evidence_at, Quorum, WireMirrorStatus, RATE_ONE_PPB,
    UNIT_PATH, VALIDATORS_PATH as VALIDATORS,
};
use edet_state::errors::*;
use edet_state::invariants::{audit, audit_with_cache, AuditCache};
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;
use serde_json::{json, Value};

/// This ledger's chain id (`State::default`), as a partner names its reader.
const OURS: &str = "edet-dev";
/// The partner chain.
const PEER: &str = "edet-peer";
/// The partner's unit as the opening vote reads it: its `v_base` in its own
/// minor units.
const UNIT: u64 = 100_000;

/// A beneficiary key on the partner's ledger: a real point on the curve, as a
/// send requires (`ET-ADM-003` otherwise).
fn far(seed: u8) -> Key {
    SigningKey::from_bytes(&[seed; 32]).verifying_key().to_bytes()
}

fn hex(key: &Key) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

/// A partner chain's validators: real signing keys, sorted by public key as
/// the registry holds them, each with one unit of power.
struct Peer {
    keys: Vec<SigningKey>,
}

impl Peer {
    fn new(n: usize, salt: u8) -> Peer {
        let mut keys: Vec<SigningKey> = (0..n)
            .map(|i| SigningKey::from_bytes(&[salt.wrapping_add(i as u8); 32]))
            .collect();
        keys.sort_by_key(|k| k.verifying_key().to_bytes());
        Peer { keys }
    }

    fn public(&self, i: usize) -> Key {
        self.keys[i].verifying_key().to_bytes()
    }

    fn set(&self) -> Vec<(Key, u64)> {
        (0..self.keys.len()).map(|i| (self.public(i), 1)).collect()
    }

    /// An answer `who` (indices into the set) attest: `body` served by `chain`
    /// at partner height `height` for `path`.
    fn attest(&self, who: &[usize], chain: &str, height: u64, path: &str, body: &Value) -> Evidence {
        let at: Vec<(usize, u64)> = who.iter().map(|&i| (i, height)).collect();
        self.attest_at(&at, chain, path, body)
    }

    /// An answer each of `who` attests at the partner height it names beside
    /// it: one body, several heights.
    fn attest_at(&self, who: &[(usize, u64)], chain: &str, path: &str, body: &Value) -> Evidence {
        let body = serde_json::to_vec(body).unwrap();
        let nonce = [7u8; 16];
        let attestations = who
            .iter()
            .map(|&(i, height)| {
                let digest = attest_digest(chain, height, "GET", path, &nonce, &body);
                (self.public(i), height, self.keys[i].sign(&digest).to_bytes())
            })
            .collect();
        Evidence { path: path.into(), body, nonce, attestations }
    }

    fn everyone(&self) -> Vec<usize> {
        (0..self.keys.len()).collect()
    }
}

/// A partner that changed some of its keys: the validators of `peer` at its
/// first `kept` places and of `fresh` at its first `added`, one power each.
fn rotated(peer: &Peer, kept: usize, fresh: &Peer, added: usize) -> Peer {
    let mut keys: Vec<SigningKey> = peer.keys[..kept].iter().chain(&fresh.keys[..added]).cloned().collect();
    keys.sort_by_key(|k| k.verifying_key().to_bytes());
    Peer { keys }
}

/// The page of the partner's line that covers number `n` and no other: what a
/// node asks for one number on its own, and the evidence most probes carry.
fn send_path(n: u64) -> String {
    sends_page_path(OURS, n, 1)
}

/// The page of the partner's record of this chain's line that covers number
/// `n` and no other: what a node asks for one number on its own, and the
/// evidence a settlement carries.
fn mirror_path(n: u64) -> String {
    mirrors_page_path(OURS, n, 1)
}

/// One row of a page (`corridor::SendRow`), with a field the state ignores.
fn row(n: u64, beneficiary: &Key, amount_minor: u64, day: u64, status: &str) -> Value {
    json!({
        "n": n,
        "sender": 4,
        "beneficiary": hex(beneficiary),
        "amount_minor": amount_minor,
        "day": day,
        "status": status,
        "something_the_state_ignores": [1, 2, 3],
    })
}

/// A page of the partner's line toward this chain from `from`
/// (`corridor::SendsPage`), its `next_send` just past its rows.
fn page_body(from: u64, rows: Vec<Value>) -> Value {
    json!({
        "partner": OURS,
        "chain_id": PEER,
        "from": from,
        "next_send": from + rows.len() as u64,
        "protocol": edet_state::codec::PROTOCOL_VERSION,
        "sends": rows,
        "something_the_state_ignores": true,
    })
}

/// The page of one row: the partner's send `n`.
fn send_body(n: u64, beneficiary: &Key, amount_minor: u64, day: u64, status: &str) -> Value {
    page_body(n, vec![row(n, beneficiary, amount_minor, day, status)])
}

/// A page of one row of the partner's record (`corridor::MirrorsPage`): how
/// it handled our number `n`.
fn mirror_body(n: u64, status: &str) -> Value {
    mirror_body_of(PEER, n, status)
}

fn mirror_body_of(chain: &str, n: u64, status: &str) -> Value {
    json!({
        "chain_id": chain,
        "partner": OURS,
        "from": n,
        "next_mirror": n,
        "protocol": edet_state::codec::PROTOCOL_VERSION,
        "rows": [{ "n": n, "status": status }],
        "something_the_state_ignores": true,
    })
}

fn network_body(chain: &str, set: &[(Key, u64)]) -> Value {
    json!({
        "chain_id": chain,
        "validators": set.iter().map(|(k, p)| json!({ "consensus_key": hex(k), "power": p })).collect::<Vec<_>>(),
    })
}

/// A partner's send `n` as the whole set attests it.
fn sent(peer: &Peer, n: u64, beneficiary: &Key, amount_minor: u64, day: u64) -> Evidence {
    peer.attest(&peer.everyone(), PEER, 100 + n, &send_path(n), &send_body(n, beneficiary, amount_minor, day, "sent"))
}

/// How the partner handled our send `n`, as the whole set attests it.
fn handled(peer: &Peer, n: u64, status: &str) -> Evidence {
    peer.attest(&peer.everyone(), PEER, 200 + n, &mirror_path(n), &mirror_body(n, status))
}

/// A mirror the seller signs at one to one, the rate a corridor opens at.
fn mirror(n: u64, evidence: Evidence, seller: Party) -> Tx {
    mirror_at(n, evidence, seller, RATE_ONE_PPB)
}

/// A mirror the seller signs at `rate_ppb`.
fn mirror_at(n: u64, evidence: Evidence, seller: Party, rate_ppb: u64) -> Tx {
    Tx::CorridorMirror { partner: PEER.into(), n, evidence, seller, maturity_epochs: MATURITY, rate_ppb }
}

/// A refusal of the page `evidence`, which the probe built to cover `n`: the
/// crank acts on every number of the window the page names whose refusal is
/// due, `n` among them.
fn refuse(n: u64, evidence: Evidence) -> Tx {
    let _ = n;
    Tx::CorridorRefuse { partner: PEER.into(), evidence }
}

/// A settlement on the page `evidence`, which the probe built to cover our
/// number `n`.
fn settle(n: u64, evidence: Evidence) -> Tx {
    let _ = n;
    Tx::CorridorSettle { partner: PEER.into(), evidence }
}

fn send(sender: MemberId, beneficiary: Key, amount: f64) -> Tx {
    send_via(sender, beneficiary, amount, vec![])
}

/// A send routed on past the partner.
fn send_via(sender: MemberId, beneficiary: Key, amount: f64, route: Vec<String>) -> Tx {
    Tx::CorridorSend { sender, partner: PEER.into(), beneficiary, amount, maturity_epochs: MATURITY, route }
}

/// **The record of our send `n` on the corridor to `partner`**: the contract
/// row that carries it, in flight or settled.
fn record_on(c: &Chain, partner: &str, n: u64) -> SendRecord {
    let row = c.st.corridors[partner].row;
    c.st.contracts
        .values()
        .filter_map(|k| k.send.as_ref())
        .find(|s| s.row == row && s.n == n)
        .cloned()
        .unwrap_or_else(|| panic!("send {n} on the corridor to {partner} has a record"))
}

/// The record of our send `n` across the corridor to the peer.
fn record(c: &Chain, n: u64) -> SendRecord {
    record_on(c, PEER, n)
}

/// The sender of our send `n`: the debtor of the row that carries it.
fn sender_of(c: &Chain, n: u64) -> MemberId {
    let row = c.st.corridors[PEER].row;
    c.st.contracts
        .values()
        .find(|k| k.send.as_ref().is_some_and(|s| s.row == row && s.n == n))
        .map(|k| k.debtor)
        .expect("a record")
}

/// Propose `kind` as seed member 0 and take assents in order until it enacts,
/// or one is refused: the refusal that stopped it, or `Ok`.
fn vote(c: &mut Chain, kind: ProposalKind) -> Result<(), Error> {
    let pid = c.st.next_proposal;
    c.apply(Tx::Propose { author: 0, kind }, &[key(0)])?;
    for member in 0..3u64 {
        if c.st.proposals[&pid].enacted {
            break;
        }
        c.apply(Tx::Assent { member, proposal: pid }, &[key(member as usize)])?;
    }
    assert!(c.st.proposals[&pid].enacted, "three of three seed members carry a two-thirds act");
    Ok(())
}

fn open(c: &mut Chain, peer: &Peer) -> MemberId {
    vote(
        c,
        ProposalKind::OpenCorridor {
            partner_chain_id: PEER.into(),
            partner_set: peer.set(),
            partner_height: 10,
            partner_unit: UNIT,
            forwarding: false,
        },
    )
    .expect("the corridor opens");
    c.st.corridors[PEER].row
}

/// Three founding seed members, three ordinary accounts (3 with standing to
/// send on, 4 with standing to pay a mirror's bond, 5 with none), a partner of
/// three validators and the corridor to it opened.
fn world() -> (Chain, Peer, MemberId) {
    let mut c = Chain::founded(3, 3);
    let peer = Peer::new(3, 40);
    let row = open(&mut c, &peer);
    // Members 3 and 4 have earned standing: seed member 0 lent to each and was
    // repaid, so their purchases are covered up to what 0 staked, and their
    // headroom carries the bond of a mirror the corridor row cannot. Member 5
    // has none.
    c.back(0, 3, 500.0);
    c.back(0, 4, 500.0);
    (c, peer, row)
}

// ------------------------------------------------------------- the row --

/// A corridor is a row, seated by the vote that opens it and by nothing else.
#[test]
fn the_opening_vote_seats_a_keyless_row_and_records_the_set() {
    let (c, peer, row) = world();
    let m = &c.st.members[&row];
    assert!(m.keys.is_empty() && m.consensus_key.is_none() && m.guardian.is_none());
    assert!(m.seat.is_none() && !m.seat_slot && !c.st.seed_members.contains_key(&row));
    assert_eq!(m.corridor.as_deref(), Some(PEER));
    assert_eq!(m.status, MemberStatus::Active);
    let corridor = &c.st.corridors[PEER];
    assert_eq!((corridor.status, corridor.next_send, corridor.next_mirror), (CorridorStatus::Open, 0, 0));
    assert_eq!((corridor.partner_set.clone(), corridor.partner_height), (peer.set(), 10));
}

/// The refusals of the opening vote, each at the proposal.
#[test]
fn opening_refuses_a_bad_partner() {
    let (mut c, peer, _) = world();
    let propose = |c: &mut Chain, kind| c.apply(Tx::Propose { author: 0, kind }, &[key(0)]);
    let open = |id: &str, set: Vec<(Key, u64)>| ProposalKind::OpenCorridor {
        partner_chain_id: id.into(),
        partner_set: set,
        partner_height: 1,
        partner_unit: UNIT,
        forwarding: false,
    };
    let (a, b) = (peer.public(0), peer.public(1));
    // A corridor to that partner is there already; and to this chain itself.
    assert_eq!(propose(&mut c, open(PEER, peer.set())), Err(Error(ET_COR_OPEN)));
    assert_eq!(propose(&mut c, open(OURS, peer.set())), Err(Error(ET_COR_OPEN)));
    // A set that is empty, names a key twice, or carries no power.
    assert_eq!(propose(&mut c, open("edet-other", vec![])), Err(Error(ET_COR_OPEN)));
    assert_eq!(propose(&mut c, open("edet-other", vec![(a, 1), (a, 2)])), Err(Error(ET_COR_OPEN)));
    assert_eq!(propose(&mut c, open("edet-other", vec![(a, 0), (b, 0)])), Err(Error(ET_COR_OPEN)));
    assert_eq!(propose(&mut c, open("", vec![(a, 1)])), Err(Error(ET_COR_OPEN)));
    // And a good one proposes, and takes two thirds, not a half.
    let pid = c.st.next_proposal;
    propose(&mut c, open("edet-other", vec![(b, 5), (a, 1)])).unwrap();
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert!(!c.st.proposals[&pid].enacted, "a third of the seed does not open a corridor");
    for member in 1..3u64 {
        if !c.st.proposals[&pid].enacted {
            c.ok(Tx::Assent { member, proposal: pid }, &[key(member as usize)]);
        }
    }
    let mut want = vec![(b, 5), (a, 1)];
    want.sort();
    assert_eq!(c.st.corridors["edet-other"].partner_set, want, "recorded sorted by key");
}

/// Two thirds, and not a half: three seed members of four are not enough
/// when two of the three are all that assents.
#[test]
fn a_corridor_vote_is_in_the_two_thirds_class() {
    let mut c = Chain::founded(4, 0);
    let peer = Peer::new(3, 40);
    let kind = ProposalKind::OpenCorridor {
        partner_chain_id: PEER.into(),
        partner_set: peer.set(),
        partner_height: 1,
        partner_unit: UNIT,
        forwarding: false,
    };
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: kind.clone() }, &[key(0)]);
    assert!(edet_state::apply::adoption_threshold(&c.st, 0, &kind) > 0.6);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
    assert!(!c.st.proposals[&pid].enacted, "half the seed does not open a corridor");
    c.ok(Tx::Assent { member: 2, proposal: pid }, &[key(2)]);
    assert!(c.st.proposals[&pid].enacted, "three of four carry it");
}

/// Nobody signs for a corridor row, and it may not do what a signer does.
#[test]
fn a_corridor_row_may_not_exit_declare_seed_keep_guardians_or_be_suspended() {
    let (mut c, _, row) = world();
    let s = [key(0)];
    c.err(Tx::Exit { member: row }, &s, ET_COR_ROW);
    c.err(Tx::DeclareSeed { member: row, seed: 0.0 }, &s, ET_COR_ROW);
    c.err(Tx::SetConsensusKey { member: row, key: Some([9u8; 32]), proof: [0u8; 64] }, &s, ET_COR_ROW);
    c.err(
        Tx::RegisterGuardians { member: row, guardians: vec![0, 1], threshold: 2, veto_window_epochs: 30 },
        &s,
        ET_COR_ROW,
    );
    c.err(Tx::RotateRequest { member: row, new_keys: vec![[8u8; 32]] }, &s, ET_COR_ROW);
    // Nor be named a guardian, which acts by signing.
    c.err(
        Tx::RegisterGuardians { member: 3, guardians: vec![0, row], threshold: 2, veto_window_epochs: 30 },
        &[key(3)],
        ET_COR_ROW,
    );
    // Nor sanctioned, nor given voting power: nobody signs for it.
    for kind in [
        ProposalKind::Suspend { member: row },
        ProposalKind::Unsuspend { member: row },
        ProposalKind::ValidatorPower { member: row, power: 1 },
    ] {
        c.err(Tx::Propose { author: 0, kind }, &s, ET_COR_ROW);
    }
}

// ---------------------------------------------------------------- sends --

/// A send is funded or it is refused, and a refused send writes nothing.
#[test]
fn a_send_is_funded_or_refused() {
    let (mut c, _, row) = world();
    let beneficiary = far(0xB1);
    // Member 3's cover carries 100 of the 500 behind it.
    c.ok(send(3, beneficiary, 100.0), &[key(3)]);
    let corridor = &c.st.corridors[PEER];
    assert_eq!(corridor.next_send, 1);
    let sent = record(&c, 0);
    assert_eq!((sender_of(&c, 0), sent.beneficiary, sent.amount_minor), (3, beneficiary, 10_000));
    assert_eq!((sent.status, sent.day, sent.row), (SendStatus::Sent, c.st.epoch, row));
    assert!(sent.route.is_empty() && sent.forwarded_from.is_none());
    assert_eq!(corridor.in_flight.get(&0).copied(), c.st.contracts.values().find(|k| k.send.is_some()).map(|k| k.id));
    assert_eq!(c.st.members[&row].pos, 10_000, "the row is paid at once");
    assert_eq!(c.st.members[&3].debt_out, 10_000, "and the sender owes the community the cover");

    // Past its cover: refused whole, and nothing moves.
    let (before_debt, before_pos) = (c.st.members[&3].debt_out, c.st.members[&row].pos);
    c.err(send(3, beneficiary, 5000.0), &[key(3)], ET_COR_UNFUNDED);
    assert_eq!(c.st.corridors[PEER].next_send, 1, "a refused send takes no number");
    assert_eq!(c.st.corridors[PEER].in_flight.len(), 1);
    assert_eq!((c.st.members[&3].debt_out, c.st.members[&row].pos), (before_debt, before_pos));
    assert!(
        c.st.contracts.values().all(|k| k.creditor != row || k.uncovered == 0),
        "the row holds no IOU on its sender, ever"
    );

    // A zero term books nothing the community covers: the send is refused as a
    // term too short or unfunded, never an IOU.
    let short = Tx::CorridorSend {
        sender: 3,
        partner: PEER.into(),
        beneficiary,
        amount: 10.0,
        maturity_epochs: 0,
        route: vec![],
    };
    assert!(c.apply(short, &[key(3)]).is_err());
    assert_eq!(c.st.corridors[PEER].next_send, 1);
}

/// A member nothing backs has no cover, so what it has not paid with its own
/// balance is refused: never an IOU on the row.
#[test]
fn a_member_without_standing_cannot_send_what_it_does_not_hold() {
    let (mut c, _, _) = world();
    // Member 5 is backed by nobody: the gate stops it, before any cover.
    assert!(c.apply(send(5, far(1), 10.0), &[key(5)]).is_err());
    assert_eq!(c.st.corridors[PEER].next_send, 0);
    // A send needs its sender's signature.
    c.err(send(3, far(1), 10.0), &[key(1)], ET_MEM_NOT_SIGNER);
}

/// The corridor must be open, and a name that is no corridor is none.
#[test]
fn a_send_needs_an_open_corridor() {
    let (mut c, _, _) = world();
    let elsewhere = Tx::CorridorSend {
        sender: 3,
        partner: "nowhere".into(),
        beneficiary: far(1),
        amount: 10.0,
        maturity_epochs: MATURITY,
        route: vec![],
    };
    c.err(elsewhere, &[key(3)], ET_COR_NOT_OPEN);
}

/// Whoever pays stakes, and only a payer who signed: a send stakes the row it
/// pays down, a mirror and a refund stake nobody.
#[test]
fn a_send_stakes_the_row_and_a_mirror_and_a_refund_stake_nobody() {
    let (mut c, peer, row) = world();
    // The mirror first: the row buys from member 3 on nothing, so it owes an
    // IOU. Nobody signed for the row, so nobody is staked.
    let b4 = key(4);
    let stakes = |c: &Chain| -> Vec<((usize, usize), u64)> { c.st.edges.iter().map(|(k, v)| (*k, *v)).collect() };
    let standing = stakes(&c);
    c.ok(mirror(0, sent(&peer, 0, &b4, 5_000, 0), Party::Member(4)), &[b4]);
    assert_eq!(stakes(&c), standing, "a mirror stakes nobody");
    let owed: Vec<_> = c.st.contracts.values().filter(|k| k.debtor == row).collect();
    assert_eq!(owed.len(), 1, "the row owes member 4 what it bought");
    assert_eq!((owed[0].creditor, owed[0].outstanding, owed[0].uncovered), (4, 5_000, 5_000));

    // The send pays the row's debt down with the sender's balance: the sender
    // stakes the row for what it paid down.
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    let staked = c.st.edges.get(&(3, row as usize)).copied().unwrap_or(0);
    assert!(staked > 0 && staked <= 5_000, "a send stakes the row it paid down, by what it paid ({staked})");
    assert_eq!(c.st.members[&row].debt_out, 0);

    // The refund pays the sender back and stakes nobody: the edges are the
    // ones the send wrote.
    let edges: Vec<_> = c.st.edges.iter().map(|(k, v)| (*k, *v)).collect();
    c.ok(settle(0, handled(&peer, 0, "refused")), &[]);
    let after: Vec<_> = c.st.edges.iter().map(|(k, v)| (*k, *v)).collect();
    assert_eq!(edges, after, "a refund stakes nobody");
    assert_eq!(record(&c, 0).status, SendStatus::Refunded);
    assert!(c.st.corridors[PEER].in_flight.is_empty(), "a settled send leaves flight");
}

// -------------------------------------------------------------- mirrors --

/// **Mirrors apply once each, in any order inside the window**, and the
/// watermark passes the prefix handled whole: the second send mirrored
/// before the first leaves the watermark on the first; a number past the
/// window is not yet the corridor's; once the first is mirrored the watermark
/// passes both, and the number that thereby entered the window applies.
///
/// Mutation that bites: hold a mirror to `n == next_mirror`; the second is
/// refused `ET-COR-003`.
#[test]
fn mirrors_apply_once_each_inside_the_window_and_the_watermark_passes_the_prefix() {
    let (mut c, peer, _) = world();
    let (b3, b4) = (key(3), key(4));
    let first = sent(&peer, 0, &b3, 1_000, 0);
    let second = sent(&peer, 1, &b4, 2_000, 0);
    // The second first: inside the window it applies.
    c.ok(mirror(1, second.clone(), Party::Member(4)), &[b4]);
    let corridor = &c.st.corridors[PEER];
    assert_eq!((corridor.next_mirror, corridor.handled.contains_key(&1)), (0, true));
    assert_eq!(unhandled_numbers(corridor)[..2], [0, 2], "the line as the ledger sees it");
    // The second again: handled already.
    c.err(mirror(1, second, Party::Member(4)), &[b4], ET_COR_ORDER);
    // Past the window: not yet.
    c.err(mirror(W, sent(&peer, W, &b3, 1_000, 0), Party::Member(3)), &[b3], ET_COR_ORDER);
    c.ok(mirror(0, first.clone(), Party::Member(3)), &[b3]);
    assert_eq!(c.st.corridors[PEER].next_mirror, 2, "the watermark passes the prefix handled whole");
    // The first again: handled.
    c.err(mirror(0, first, Party::Member(3)), &[b3], ET_COR_ORDER);
    // Number W entered the window with that move.
    c.ok(mirror(W, sent(&peer, W, &b3, 1_000, 0), Party::Member(3)), &[b3]);
    let corridor = &c.st.corridors[PEER];
    assert_eq!((corridor.next_mirror, corridor.handled.contains_key(&W)), (2, true));
    audit(&c.st).expect("a window with a record ahead of the watermark audits clean");
    // And a mirror into a corridor that is not there.
    let stray = Tx::CorridorMirror {
        partner: "nowhere".into(),
        n: 0,
        evidence: sent(&peer, 0, &b3, 1_000, 0),
        seller: Party::Member(3),
        maturity_epochs: MATURITY,
        rate_ppb: RATE_ONE_PPB,
    };
    c.err(stray, &[b3], ET_COR_NOT_OPEN);
}

/// The seller is the beneficiary and signs for it.
#[test]
fn a_mirror_pays_only_the_beneficiary_who_signs() {
    let (mut c, peer, _) = world();
    let (b3, b4) = (key(3), key(4));
    let ev = sent(&peer, 0, &b3, 1_000, 0);
    // Another member, or another key, than the one the partner names.
    c.err(mirror(0, ev.clone(), Party::Member(4)), &[b4], ET_COR_CLAIM);
    c.err(mirror(0, ev.clone(), Party::Key(b4)), &[b4], ET_COR_CLAIM);
    // The beneficiary, unsigned: the consent is the seller's.
    c.err(mirror(0, ev.clone(), Party::Member(3)), &[b4], ET_MEM_NOT_SIGNER);
    assert_eq!(c.st.corridors[PEER].next_mirror, 0, "nothing was handled");
    c.ok(mirror(0, ev, Party::Key(b3)), &[b3]);
    // 10.00 minor units came in as an IOU, 1:1.
    let owed: u64 = c.st.contracts.values().filter(|k| k.creditor == 3).map(|k| k.outstanding).sum();
    assert_eq!(owed, 1_000);
}

/// The mirror is a purchase by the row: its balance pays before an IOU does.
#[test]
fn a_mirror_pays_from_the_rows_balance_first() {
    let (mut c, peer, row) = world();
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    assert_eq!(c.st.members[&row].pos, 10_000);
    let stakes = |c: &Chain| -> Vec<((usize, usize), u64)> { c.st.edges.iter().map(|(k, v)| (*k, *v)).collect() };
    let standing = stakes(&c);
    let b4 = key(4);
    c.ok(mirror(0, sent(&peer, 0, &b4, 6_000, 0), Party::Member(4)), &[b4]);
    assert_eq!(c.st.members[&row].pos, 4_000, "the row paid from its balance");
    assert_eq!(c.st.members[&4].pos, 6_000, "the beneficiary holds what it was paid");
    assert_eq!(c.st.members[&row].debt_out, 0, "and the row owes nothing");
    assert_eq!(stakes(&c), standing, "nobody is staked by a mirror");
}

/// **A mirror pays its seller's listing, and the seller stakes its share.**
/// Member 4 lists member 5, who owes seed member 1 40.00, for half of what it
/// earns. The row pays the mirror's 60.00 from its balance: half pays member 5
/// down, staked by member 4, which signed the mirror, and the row, which signed
/// nothing, stakes nobody. Read and reserved as any purchase is, the mirror
/// leaves no debt to the community that nothing reserves.
///
/// Mutation that bites: in `sale::purchase`, pay a mirror's shares with no
/// supporter (`Mode::Mirror` beside `Refund | Forward`); member 4 stakes
/// nobody.
#[test]
fn a_mirror_pays_its_sellers_listing_and_the_seller_stakes_its_share() {
    let (mut c, peer, row) = world();
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    c.lend(1, 5, 40.0);
    c.ok(Tx::ListBeneficiaries { supporter: 4, entries: vec![(5, 0.5)] }, &[key(4)]);
    let edges_before: Vec<((usize, usize), u64)> = c.st.edges.iter().map(|(k, v)| (*k, *v)).collect();
    let owed = c.st.members[&5].debt_out;

    let b4 = key(4);
    c.ok(mirror(0, sent(&peer, 0, &b4, 6_000, 0), Party::Member(4)), &[b4]);

    assert_eq!(owed - c.st.members[&5].debt_out, 3_000, "member 5 was paid its half");
    assert_eq!(c.st.members[&4].pos, 3_000, "member 4 holds the other half");
    let staked = c.st.edges.get(&(4, 5)).copied().unwrap_or(0);
    assert_eq!(staked, 3_000, "member 4, which signed, stakes what its share paid down");
    let others: Vec<((usize, usize), u64)> =
        c.st.edges
            .iter()
            .filter(|(k, _)| **k != (4, 5))
            .map(|(k, v)| (*k, *v))
            .collect();
    assert_eq!(others, edges_before, "and nobody else is staked: the row signed nothing");
    assert_eq!(c.st.members[&row].debt_out, 0, "the row paid from its balance");
}

/// **A refund pays its sender's listing, and stakes nobody.** Member 3 lists
/// member 5, who owes seed member 1 40.00, for half of what it earns, and
/// sends 30.00, which the partner refuses. The row buys it back: half of the
/// refund pays member 5 down, and since the sender signed nothing of the
/// refund, neither it nor the row stakes anybody.
///
/// Mutation that bites: in `sale::purchase`, pay a refund's shares as the
/// seller's (`supporter` Some for `Mode::Refund`); member 3 stakes member 5.
#[test]
fn a_refund_pays_its_senders_listing_and_stakes_nobody() {
    let (mut c, peer, _) = world();
    c.lend(1, 5, 40.0);
    c.ok(Tx::ListBeneficiaries { supporter: 3, entries: vec![(5, 0.5)] }, &[key(3)]);
    c.ok(send(3, far(0xB1), 30.0), &[key(3)]);
    let edges_before: Vec<((usize, usize), u64)> = c.st.edges.iter().map(|(k, v)| (*k, *v)).collect();
    let owed = c.st.members[&5].debt_out;

    c.ok(settle(0, handled(&peer, 0, "refused")), &[]);

    assert_eq!(record(&c, 0).status, SendStatus::Refunded);
    assert_eq!(owed - c.st.members[&5].debt_out, 1_500, "member 5 was paid its half of the refund");
    let edges_after: Vec<((usize, usize), u64)> = c.st.edges.iter().map(|(k, v)| (*k, *v)).collect();
    assert_eq!(edges_after, edges_before, "and nobody is staked: the sender signed nothing of it");
}

/// A send is funded first by netting: what the row owes its sender by IOU is
/// extinguished in kind, and only the rest is paid by cover.
#[test]
fn a_send_nets_what_the_row_owes_its_sender() {
    let (mut c, peer, row) = world();
    let b3 = key(3);
    c.ok(mirror(0, sent(&peer, 0, &b3, 5_000, 0), Party::Member(3)), &[b3]);
    let iou = |c: &Chain| -> u64 {
        c.st.contracts
            .values()
            .filter(|k| k.debtor == row && k.creditor == 3)
            .map(|k| k.outstanding)
            .sum()
    };
    assert_eq!(iou(&c), 5_000);
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    assert_eq!(iou(&c), 0, "the IOU the row owed its sender is netted");
    assert_eq!(c.st.members[&3].debt_out, 5_000, "so the cover carries only what netting did not");
    assert_eq!(c.st.members[&row].pos, 5_000);
    assert!(c.st.edges.get(&(3, row as usize)).copied().unwrap_or(0) > 0, "and a netting stakes as a purchase does");
}

/// **The payer of a mirror signed nothing**, so what the mirror pays down of
/// its seller's debts stakes nobody, even where the row could confer.
#[test]
fn a_mirror_pays_down_its_sellers_debt_and_stakes_nobody() {
    let (mut c, peer, row) = world();
    let (b2, b4) = (key(2), key(4));
    // The row earns standing: it owes member 2 an IOU and a send pays it down.
    c.ok(mirror(0, sent(&peer, 0, &b2, 5_000, 0), Party::Member(2)), &[b2]);
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    assert!(c.st.edges.get(&(3, row as usize)).copied().unwrap_or(0) > 0, "the row has standing to confer");
    assert!(c.st.conferrable_minor(row) > 0);

    // Member 4 owes seed member 1 an IOU; the partner pays 4 from the row's balance.
    c.lend(1, 4, 40.0);
    let owed = c.st.members[&4].debt_out;
    assert_eq!(owed, 4_000);
    c.ok(mirror(1, sent(&peer, 1, &b4, 3_000, 0), Party::Member(4)), &[b4]);
    assert_eq!(c.st.members[&4].debt_out, owed - 3_000, "the receipt paid the seller's debt down");
    assert_eq!(c.st.edges.get(&(row as usize, 4)), None, "and the row, which signed nothing, staked nobody");
}

/// A newcomer is seated by the mirror that pays it, on the corridor row's
/// reach, and is refused like any seating where the row has none. The row
/// signed nothing, so nobody stands behind the newcomer's first purchase
/// (`Seat.stood`), and a window is domestic.
///
/// Mutation that bites: open the seller door's window on a mirror too
/// (`sale::purchase`); the row stands behind the newcomer, and the audit
/// refuses a window naming a corridor row.
#[test]
fn a_newcomer_is_seated_by_a_mirror_on_the_corridor_rows_reach() {
    let (mut c, peer, row) = world();
    let newcomer = stranger_key(0);
    let before = c.st.next_member;
    // No standing on the row and none on the seller: the bond is refused as
    // any bonded write is.
    c.err(mirror(0, sent(&peer, 0, &newcomer, 1_000, 0), Party::Key(newcomer)), &[newcomer], ET_BOND_EXHAUSTED);
    assert_eq!((c.st.next_member, c.st.corridors[PEER].next_mirror), (before, 0), "a refused seat writes nothing");
    assert!(c.st.member_of_key(&newcomer).is_none());

    // Members stake the row by paying its debts: a mirror to member 4, then a
    // send that pays it down.
    let b4 = key(4);
    c.back(0, 3, 1500.0);
    c.ok(mirror(0, sent(&peer, 0, &b4, 100_000, 0), Party::Member(4)), &[b4]);
    c.ok(send(3, far(0xB1), 1000.0), &[key(3)]);
    assert!(c.st.edges.get(&(3, row as usize)).copied().unwrap_or(0) > 0);

    c.ok(mirror(1, sent(&peer, 1, &newcomer, 1_000, 0), Party::Key(newcomer)), &[newcomer]);
    let id = c.st.member_of_key(&newcomer).expect("the mirror seated the beneficiary");
    let seat = c.st.members[&id].seat.clone().expect("a seated row holds a seat");
    assert_eq!(seat.sponsor, row, "on the corridor row's reach");
    assert_eq!(seat.stood, None, "and stood behind by nobody: the row that bought signed nothing");
    assert!(c.st.members[&id].seat_slot);
    assert_eq!(c.st.corridors[PEER].next_mirror, 2);
    let owed: u64 = c.st.contracts.values().filter(|k| k.creditor == id).map(|k| k.uncovered).sum();
    let held = c.st.members[&id].pos;
    assert_eq!(owed + held, 1_000, "the newcomer is owed what the partner sent");
}

/// **A mirror is priced as a sale is**: the corridor row's budget pays its
/// bond first, its free allowance and then a bond on its headroom, so the
/// partner's members do not write rows here at the partner's price.
#[test]
fn mirrors_past_the_rows_allowance_bond_the_row() {
    let (mut c, peer, row) = world();
    // The row holds what a send paid it: something to lose, so an allowance.
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    let allowance = u64::from(edet_state::bond::free_remaining(&c.st, row));
    assert!(allowance > 0, "a row that holds a balance has an allowance of its own");
    let b4 = key(4);
    let mut n = 0;
    while n < allowance {
        c.ok(mirror(n, sent(&peer, n, &b4, 100, 0), Party::Member(4)), &[b4]);
        n += 1;
    }
    assert_eq!(u64::from(c.st.members[&row].bond_free_used), allowance, "the allowance paid, the row's own");
    assert_eq!((c.st.members[&row].bond_enc(), c.st.members[&4].bond_enc()), (0, 0), "and no bond was taken yet");
    assert_eq!(c.st.members[&4].bond_free_used, 0, "the seller's allowance is untouched");

    c.ok(mirror(n, sent(&peer, n, &b4, 100, 0), Party::Member(4)), &[b4]);
    assert!(c.st.members[&row].bond_enc() > 0, "past the allowance, a bond on the row's headroom");
    assert_eq!(c.st.members[&4].bond_enc(), 0, "and the seller pays nothing while the row can");
}

/// Where the row holds nothing a bond could rest on, the seller, the only
/// signer, pays it.
#[test]
fn the_seller_pays_the_bond_where_the_row_cannot() {
    let (mut c, peer, row) = world();
    let b4 = key(4);
    assert_eq!(c.st.members[&row].pos, 0, "a fresh row");
    c.ok(mirror(0, sent(&peer, 0, &b4, 1_000, 0), Party::Member(4)), &[b4]);
    assert!(c.st.members[&4].bond_enc() > 0 || c.st.members[&4].bond_free_used > 0, "the seller paid");
    assert_eq!((c.st.members[&row].bond_enc(), c.st.members[&row].bond_free_used), (0, 0));
}

/// A fresh corridor row beside a seller who holds nothing: the mirror is
/// refused as any bonded write is, nothing is handled, the row's counter is not
/// armed by it, and the send is refunded after the wait.
#[test]
fn a_fresh_row_beside_a_seller_holding_nothing_is_refused() {
    let (mut c, peer, row) = world();
    let b5 = key(5);
    assert_eq!(c.st.members[&5].bond_free_used, 0);
    c.err(mirror(0, sent(&peer, 0, &b5, 1_000, 0), Party::Member(5)), &[b5], ET_BOND_EXHAUSTED);
    assert_eq!(c.st.corridors[PEER].next_mirror, 0);
    assert!(!c.st.members[&row].bond_denied_this_epoch, "nobody arms a row's counter, which signed nothing");
    // The partner's send is then refused after the wait, and refunded.
    c.goto(edet_kernel::constants::CORRIDOR_WAIT_DAYS);
    c.ok(refuse(0, sent(&peer, 0, &b5, 1_000, 0)), &[]);
    assert_eq!(c.st.corridors[PEER].next_mirror, 1);
}

/// A mirror past the window is the seller's to bear, never the row's.
#[test]
fn a_mirror_out_of_order_is_not_paid_by_the_row() {
    let (mut c, peer, row) = world();
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    let b4 = key(4);
    c.err(mirror(W + 5, sent(&peer, W + 5, &b4, 100, 0), Party::Member(4)), &[b4], ET_COR_ORDER);
    assert_eq!((c.st.members[&row].bond_free_used, c.st.members[&row].bond_enc()), (0, 0));
}

/// **A first payment to a key with no row is at least the seat unit**: seats
/// are a stock on the row's reach, and dust sends to fresh keys would farm them
/// at the partner's price. Below it the mirror is refused and the send is
/// refused after the wait.
#[test]
fn a_first_payment_to_a_new_key_is_at_least_the_seat_unit() {
    let (mut c, peer, _) = world();
    let b4 = key(4);
    c.back(0, 3, 1500.0);
    c.ok(mirror(0, sent(&peer, 0, &b4, 100_000, 0), Party::Member(4)), &[b4]);
    c.ok(send(3, far(0xB1), 1000.0), &[key(3)]);

    let newcomer = stranger_key(0);
    let unit = c.st.seat_price_minor();
    assert!(unit > 1, "a seat unit to fall short of");
    let before = c.st.next_member;
    // The newcomer has no budget; a member co-signing bears the refusal, which
    // is the seller's to bear and never the row's.
    c.err(mirror(1, sent(&peer, 1, &newcomer, unit - 1, 0), Party::Key(newcomer)), &[newcomer, b4], ET_COR_SEAT);
    c.err(mirror(1, sent(&peer, 1, &newcomer, unit - 1, 0), Party::Key(newcomer)), &[newcomer], ET_BOND_NO_PAYER);
    assert_eq!((c.st.next_member, c.st.corridors[PEER].next_mirror), (before, 1), "a refused seat writes nothing");
    // The send is refused after the wait and the partner is told so.
    c.goto(edet_kernel::constants::CORRIDOR_WAIT_DAYS);
    c.ok(refuse(1, sent(&peer, 1, &newcomer, unit - 1, 0)), &[]);
    // At the unit exactly, the key is seated.
    c.ok(mirror(2, sent(&peer, 2, &newcomer, unit, 0), Party::Key(newcomer)), &[newcomer]);
    assert!(c.st.member_of_key(&newcomer).is_some());
}

/// A mirror seating nobody takes any amount above dust.
#[test]
fn a_payment_to_a_member_with_a_row_may_be_below_the_seat_unit() {
    let (mut c, peer, _) = world();
    let b4 = key(4);
    let unit = c.st.seat_price_minor();
    assert!(unit > 200);
    c.ok(mirror(0, sent(&peer, 0, &b4, 200, 0), Party::Key(b4)), &[b4]);
    assert_eq!(c.st.corridors[PEER].next_mirror, 1);
}

/// **A refusal keeps no record**: it advances the watermark and nothing else,
/// and the partner's members pay nothing for a refused send, so a record each
/// would be state nobody here pays for.
#[test]
fn a_refusal_advances_the_watermark_and_writes_no_record() {
    let (mut c, peer, _) = world();
    let b3 = key(3);
    // Every number entered the window at the opening, so each waits from its
    // own day.
    for n in 0..5 {
        c.goto(edet_kernel::constants::CORRIDOR_WAIT_DAYS * (n + 1));
        c.ok(refuse(n, sent(&peer, n, &b3, 1_000, 0)), &[]);
    }
    let corridor = &c.st.corridors[PEER];
    assert_eq!(corridor.next_mirror, 5);
    assert!(corridor.handled.is_empty() && corridor.mirrored.is_empty(), "five refusals, no record");
    assert!(corridor.refused.is_empty(), "and no mark outlives its place in the window");
    assert!((0..5).all(|n| handling_of(corridor, n) == WireMirrorStatus::Refused));
    audit(&c.st).expect("a watermark past the records audits clean");
}

/// A re-denomination rescales what a send asks the partner to pay, floored as
/// any amount is, and the refund that follows is in the unit in force.
#[test]
fn a_re_denomination_rescales_the_amount_of_a_send() {
    let (mut c, peer, row) = world();
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    assert_eq!(record(&c, 0).amount_minor, 10_000);
    c.st.rescale(2.0 / 3.0);
    assert_eq!(record(&c, 0).amount_minor, 6_666, "floored like any amount");
    audit(&c.st).expect("a rescaled corridor audits clean");
    let held = c.st.members[&row].pos;
    c.ok(settle(0, handled(&peer, 0, "refused")), &[]);
    assert_eq!(record(&c, 0).status, SendStatus::Refunded);
    assert_eq!(c.st.members[&row].pos, held.saturating_sub(6_666), "the row pays back the amount in the unit in force");
}

// -------------------------------------------------------------- refusals --

/// A refusal waits on calendar days, from the day of the send.
#[test]
fn a_refusal_waits_three_calendar_days_from_the_send() {
    let (mut c, peer, _) = world();
    let b3 = key(3);
    let day = 2;
    let ev = sent(&peer, 0, &b3, 1_000, day);
    c.goto(day + edet_kernel::constants::CORRIDOR_WAIT_DAYS - 1);
    c.err(refuse(0, ev.clone()), &[], ET_COR_WAIT);
    assert_eq!(c.st.corridors[PEER].next_mirror, 0);
    // Inside the wait a mirror still applies.
    c.goto(day + edet_kernel::constants::CORRIDOR_WAIT_DAYS);
    // Past the window is refused before the wait is asked.
    c.err(refuse(W + 1, sent(&peer, W + 1, &b3, 1_000, day)), &[], ET_COR_ORDER);
    c.ok(refuse(0, ev.clone()), &[]);
    assert!(c.st.corridors[PEER].handled.is_empty(), "a refusal keeps no record");
    assert_eq!(c.st.corridors[PEER].next_mirror, 1);
    // Handled once: neither refused nor mirrored again.
    c.err(refuse(0, ev.clone()), &[], ET_COR_ORDER);
    c.err(mirror(0, ev, Party::Member(3)), &[b3], ET_COR_ORDER);
}

/// A refusal is a crank: refused, it leaves no replay id; and it acts only on
/// a send the partner says was made.
#[test]
fn a_refusal_is_permissionless_and_acts_on_a_send_that_was_made() {
    let (mut c, peer, _) = world();
    c.goto(10);
    let b3 = key(3);
    // The partner's own answer says it was mirrored already: not a send to refuse.
    let not_sent = peer.attest(&peer.everyone(), PEER, 100, &send_path(0), &send_body(0, &b3, 1_000, 0, "refunded"));
    c.err(refuse(0, not_sent), &[], ET_COR_ORDER);

    let id = [0xAB; 32];
    let tx = refuse(W + 1, sent(&peer, W + 1, &b3, 1_000, 0));
    let not_after = c.st.epoch + 5;
    assert_eq!(c.apply_raw(tx, id, not_after, &[]), Err(Error(ET_COR_ORDER)));
    assert!(!c.st.is_applied(&id, not_after), "a refused crank is forgotten");
    let tx = refuse(0, sent(&peer, 0, &b3, 1_000, 0));
    let id = [0xAC; 32];
    c.apply_raw(tx, id, not_after, &[]).unwrap();
    assert!(c.st.is_applied(&id, not_after));
}

// --------------------------------------------------------------- settles --

/// A refused send is refunded: the sender is paid back, its own send debt
/// first, once.
#[test]
fn the_refund_pays_the_sender_back_its_own_send_debt_first() {
    let (mut c, peer, row) = world();
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    assert_eq!((c.st.members[&3].debt_out, c.st.members[&row].pos), (10_000, 10_000));
    c.ok(settle(0, handled(&peer, 0, "refused")), &[]);
    let sender = &c.st.members[&3];
    assert_eq!(record(&c, 0).status, SendStatus::Refunded);
    assert_eq!(c.st.members[&row].pos, 0, "the row paid out what it was paid");
    assert_eq!((sender.debt_out, sender.pos), (0, 0), "the refund paid the sender's own debt before it held anything");
    assert_eq!(c.st.recovered, 0);
    // Once: the send is no longer in flight.
    c.err(settle(0, handled(&peer, 0, "refused")), &[], ET_COR_ORDER);
    // And a number that was never sent.
    c.err(settle(5, handled(&peer, 5, "refused")), &[], ET_COR_ORDER);
}

/// A refund beyond the row's balance is an IOU on the row, named, never a
/// refusal that strands the sender.
#[test]
fn a_refund_the_row_cannot_pay_is_an_iou_on_the_row() {
    let (mut c, peer, row) = world();
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    // The row spends its balance on a mirror of the partner's.
    let b4 = key(4);
    c.ok(mirror(0, sent(&peer, 0, &b4, 10_000, 0), Party::Member(4)), &[b4]);
    assert_eq!(c.st.members[&row].pos, 0);
    c.ok(settle(0, handled(&peer, 0, "refused")), &[]);
    assert_eq!(record(&c, 0).status, SendStatus::Refunded);
    let iou: u64 =
        c.st.contracts
            .values()
            .filter(|k| k.debtor == row && k.creditor == 3)
            .map(|k| k.outstanding)
            .sum();
    let paid = c.st.members[&3].pos;
    assert!(iou + paid > 0, "the sender is made whole by negative debt or by an IOU on the row");
}

/// A mirrored send is closed, and the row keeps what it was paid.
#[test]
fn a_mirrored_send_is_settled_and_the_row_keeps_its_balance() {
    let (mut c, peer, row) = world();
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    // A page naming it pending settles nothing.
    c.err(settle(0, handled(&peer, 0, "pending")), &[], ET_COR_ORDER);
    c.ok(settle(0, handled(&peer, 0, "mirrored")), &[]);
    assert_eq!(record(&c, 0).status, SendStatus::Mirrored);
    assert_eq!(c.st.members[&row].pos, 10_000);
    c.err(settle(0, handled(&peer, 0, "refused")), &[], ET_COR_ORDER);
}

/// A sender that left is credited nothing: the refund goes to the reserve.
#[test]
fn a_refund_to_a_sender_that_left_goes_to_the_reserve() {
    let (mut c, peer, row) = world();
    let b4 = key(4);
    // Member 4 comes to hold 60.00 of negative debt, sends all of it, waits
    // out its bond and leaves.
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    c.ok(mirror(0, sent(&peer, 0, &b4, 6_000, 0), Party::Member(4)), &[b4]);
    assert_eq!(c.st.members[&4].pos, 6_000);
    c.ok(send(4, far(0xB2), 60.0), &[b4]);
    assert_eq!(c.st.members[&4].pos, 0);
    let release = c.st.epoch + c.st.params.bond_release_epochs + 1;
    c.goto(release);
    c.ask_to_leave(4, &[b4]);
    c.ok(Tx::Exit { member: 4 }, &[b4]);
    assert_eq!(c.st.members[&4].status, MemberStatus::Exited);

    let (reserve, held) = (c.st.recovered, c.st.members[&row].pos);
    c.ok(settle(1, handled(&peer, 1, "refused")), &[]);
    assert_eq!(record(&c, 1).status, SendStatus::Refunded);
    assert_eq!(c.st.recovered, reserve + 6_000, "what the row held of the amount goes to the reserve");
    assert_eq!(c.st.members[&row].pos, held - 6_000);
    assert_eq!(c.st.members[&4].pos, 0, "an exited row is credited nothing");
}

// -------------------------------------------------------------- evidence --

/// Evidence is refused for the rule it breaks.
#[test]
fn evidence_is_refused_on_a_wrong_chain_path_number_third_duplicate_or_signature() {
    let (mut c, peer, _) = world();
    let b3 = key(3);
    let path = send_path(0);
    let body = send_body(0, &b3, 1_000, 0, "sent");
    let tx = |ev: Evidence| mirror(0, ev, Party::Member(3));
    let all = peer.everyone();

    // Signed as another chain served it: the signatures do not verify.
    c.err(tx(peer.attest(&all, "edet-impostor", 100, &path, &body)), &[b3], ET_COR_EVIDENCE);
    // Served by the partner, but the body names another chain.
    let mut other = body.clone();
    other["chain_id"] = json!("edet-impostor");
    c.err(tx(peer.attest(&all, PEER, 100, &path, &other)), &[b3], ET_COR_CLAIM);
    // A page that does not cover the number, and a page of another reader.
    c.err(tx(peer.attest(&all, PEER, 100, &send_path(1), &body)), &[b3], ET_COR_EVIDENCE);
    c.err(tx(peer.attest(&all, PEER, 100, &sends_page_path("edet-other", 0, 1), &body)), &[b3], ET_COR_EVIDENCE);
    // The right path, the row of another number.
    let mut n1 = body.clone();
    n1["sends"][0]["n"] = json!(1);
    c.err(tx(peer.attest(&all, PEER, 100, &path, &n1)), &[b3], ET_COR_CLAIM);
    // A body meant for another reader.
    let mut reader = body.clone();
    reader["partner"] = json!("edet-other");
    c.err(tx(peer.attest(&all, PEER, 100, &path, &reader)), &[b3], ET_COR_CLAIM);
    // A body that is not the shape.
    c.err(tx(peer.attest(&all, PEER, 100, &path, &json!({ "n": 0 }))), &[b3], ET_COR_CLAIM);
    // An amount of nothing, and a status that is not a send in flight.
    c.err(tx(peer.attest(&all, PEER, 100, &path, &send_body(0, &b3, 0, 0, "sent"))), &[b3], ET_COR_CLAIM);
    c.err(tx(peer.attest(&all, PEER, 100, &path, &send_body(0, &b3, 1_000, 0, "mirrored"))), &[b3], ET_COR_CLAIM);

    // Exactly a third of the power is not more than a third; two of three is.
    c.err(tx(peer.attest(&all[..1], PEER, 100, &path, &body)), &[b3], ET_COR_EVIDENCE);
    c.err(tx(peer.attest(&[], PEER, 100, &path, &body)), &[b3], ET_COR_EVIDENCE);
    // A validator twice.
    let mut twice = peer.attest(&all[..2], PEER, 100, &path, &body);
    twice.attestations[1] = twice.attestations[0];
    c.err(tx(twice), &[b3], ET_COR_EVIDENCE);
    // A key outside the recorded set.
    let stranger = Peer::new(1, 200);
    c.err(tx(stranger.attest(&[0], PEER, 100, &path, &body)), &[b3], ET_COR_EVIDENCE);
    let mut mixed = peer.attest(&all[..2], PEER, 100, &path, &body);
    mixed
        .attestations
        .push(stranger.attest(&[0], PEER, 100, &path, &body).attestations[0]);
    c.err(tx(mixed), &[b3], ET_COR_EVIDENCE);
    // A signature that does not check, and a body altered after signing.
    let mut bad = peer.attest(&all, PEER, 100, &path, &body);
    bad.attestations[0].2[0] ^= 1;
    c.err(tx(bad), &[b3], ET_COR_EVIDENCE);
    let mut altered = peer.attest(&all, PEER, 100, &path, &body);
    altered.body = serde_json::to_vec(&send_body(0, &b3, 9_999_999, 0, "sent")).unwrap();
    c.err(tx(altered), &[b3], ET_COR_EVIDENCE);
    // An attestation claiming a height its signature was not made at.
    let mut later = peer.attest(&all, PEER, 100, &path, &body);
    later.attestations[0].1 += 1;
    c.err(tx(later), &[b3], ET_COR_EVIDENCE);
    let mut renonced = peer.attest(&all, PEER, 100, &path, &body);
    renonced.nonce[0] ^= 1;
    c.err(tx(renonced), &[b3], ET_COR_EVIDENCE);

    // Nothing above handled the send; two of three do.
    assert_eq!(c.st.corridors[PEER].next_mirror, 0);
    c.ok(tx(peer.attest(&all[..2], PEER, 100, &path, &body)), &[b3]);
}

/// The verifier on its own: the quorums are a third and two thirds, strictly.
#[test]
fn the_quorums_are_strictly_more_than_a_third_and_two_thirds() {
    let peer = Peer::new(6, 90);
    let set = peer.set();
    let body = json!({ "x": 1 });
    let ev = |who: &[usize]| peer.attest(who, PEER, 5, "/p", &body);
    // Six validators: two is exactly a third, three more than one.
    assert_eq!(verify_evidence(PEER, &set, "/p", &ev(&[0, 1])), Err(Error(ET_COR_EVIDENCE)));
    assert!(verify_evidence(PEER, &set, "/p", &ev(&[0, 1, 2])).is_ok());
    // Four is exactly two thirds, five more.
    let two_thirds = |who: &[usize]| verify_evidence_at(PEER, &set, "/p", &ev(who), Quorum::TwoThirds).map(|_| ());
    assert_eq!(two_thirds(&[0, 1, 2, 3]), Err(Error(ET_COR_EVIDENCE)));
    assert!(two_thirds(&[0, 1, 2, 3, 4]).is_ok());
    // Power, not heads: one validator holding most of it carries alone.
    let weighted: Vec<(Key, u64)> = set
        .iter()
        .enumerate()
        .map(|(i, &(k, _))| (k, if i == 0 { 100 } else { 1 }))
        .collect();
    assert!(verify_evidence(PEER, &weighted, "/p", &ev(&[0])).is_ok());
    assert_eq!(verify_evidence(PEER, &weighted, "/p", &ev(&[1, 2, 3, 4, 5])), Err(Error(ET_COR_EVIDENCE)));
    // The body comes back as it was signed.
    let bytes = serde_json::to_vec(&body).unwrap();
    assert_eq!(verify_evidence(PEER, &set, "/p", &ev(&[0, 1, 2])).unwrap(), (bytes.as_slice(), 5));
}

// ------------------------------------------------------------ set updates --

/// The partner's set advances at more than two thirds of the recorded one, at
/// a higher partner height, and only so.
#[test]
fn a_set_update_needs_two_thirds_of_the_recorded_set_and_a_higher_height() {
    let (mut c, peer, _) = world();
    // Two of the recorded validators stay and two join.
    let next = rotated(&peer, 2, &Peer::new(2, 120), 2);
    let update = |ev: Evidence| Tx::CorridorSetUpdate { partner: PEER.into(), evidence: ev };
    let body = network_body(PEER, &next.set());
    let all = peer.everyone();

    // Two of three is exactly two thirds: not more.
    c.err(update(peer.attest(&all[..2], PEER, 50, "/network/validators", &body)), &[], ET_COR_EVIDENCE);
    // Not newer than the recorded height (10), before the signatures are read.
    c.err(update(peer.attest(&all, PEER, 10, "/network/validators", &body)), &[], ET_COR_SET);
    c.err(update(peer.attest(&all, PEER, 3, "/network/validators", &body)), &[], ET_COR_SET);
    // Another chain's network, another path.
    c.err(
        update(peer.attest(&all, PEER, 50, "/network/validators", &network_body("edet-other", &next.set()))),
        &[],
        ET_COR_CLAIM,
    );
    c.err(update(peer.attest(&all, PEER, 50, "/network/validators?x=1", &body)), &[], ET_COR_EVIDENCE);
    // A set with nobody in it.
    c.err(update(peer.attest(&all, PEER, 50, "/network/validators", &network_body(PEER, &[]))), &[], ET_COR_SET);
    assert_eq!(c.st.corridors[PEER].partner_set, peer.set(), "nothing above moved the set");

    c.ok(update(peer.attest(&all, PEER, 50, "/network/validators", &body)), &[]);
    let corridor = &c.st.corridors[PEER];
    assert_eq!((corridor.partner_set.clone(), corridor.partner_height), (next.set(), 50));
    // The same height again: the precondition is destroyed.
    c.err(update(peer.attest(&all, PEER, 50, "/network/validators", &body)), &[], ET_COR_SET);

    // The old keys no longer count (one of them left the set); the new ones do.
    let b3 = key(3);
    let path = send_path(0);
    let send = send_body(0, &b3, 1_000, 0, "sent");
    c.err(mirror(0, peer.attest(&all, PEER, 100, &path, &send), Party::Member(3)), &[b3], ET_COR_EVIDENCE);
    c.ok(mirror(0, next.attest(&next.everyone(), PEER, 100, &path, &send), Party::Member(3)), &[b3]);
}

// ---------------------------------------------------------- close, repoint --

/// **Only a bond refuses a close**: a send in flight is lost, a negative debt
/// the row holds is swept to the reserve, a debt it owes stays (below).
#[test]
fn closing_is_refused_only_while_the_row_holds_a_bond() {
    let (mut c, peer, row) = world();
    let close = || ProposalKind::CloseCorridor { partner_chain_id: PEER.into() };
    let b4 = key(4);

    // A mirror past the row's allowance bonds the row.
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    let allowance = u64::from(edet_state::bond::free_remaining(&c.st, row));
    for n in 0..=allowance {
        c.ok(mirror(n, sent(&peer, n, &b4, 100, 0), Party::Member(4)), &[b4]);
    }
    assert!(c.st.members[&row].bond_enc() > 0, "the row holds a bond");
    assert_eq!(vote(&mut c, close()), Err(Error(ET_COR_CLOSE)));
    assert_eq!(c.st.corridors[PEER].status, CorridorStatus::Open, "a refused vote closes nothing");
    // A vote for a corridor that is not there.
    let missing = ProposalKind::CloseCorridor { partner_chain_id: "nowhere".into() };
    assert_eq!(c.apply(Tx::Propose { author: 0, kind: missing }, &[key(0)]), Err(Error(ET_COR_NOT_OPEN)));
}

/// **The close sweeps the row's negative debt into the reserve**, as a refund
/// to a sender that left does: nobody signs for the row, so nobody could spend
/// it, and a closed row that kept it would stay open for ever.
#[test]
fn a_close_sweeps_the_rows_negative_debt_to_the_reserve() {
    let (mut c, _, row) = world();
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    assert_eq!(c.st.members[&row].pos, 10_000);
    let reserve = c.st.recovered;
    vote(&mut c, ProposalKind::CloseCorridor { partner_chain_id: PEER.into() })
        .expect("a held balance does not refuse");
    assert_eq!(c.st.members[&row].pos, 0, "nothing is left on the row");
    assert_eq!(c.st.recovered, reserve + 10_000, "it went to the reserve");
    assert_eq!(c.st.corridors[PEER].status, CorridorStatus::Closed);
    assert_eq!(c.st.members[&row].status, MemberStatus::Exited, "and the row owes nothing, so it left");
    audit(&c.st).expect("a swept row audits clean");
}

/// **A row that owes stays, and its debt is a default the community's seed
/// carries**: the corridor is closed, the row `Active` with the debt running its
/// course, and it exits the boundary after the debt is gone.
#[test]
fn a_row_that_owes_stays_active_and_its_debt_defaults_onto_the_seed() {
    let (mut c, peer, row) = world();
    let b4 = key(4);
    // Member 3's send pays the row some standing: 3 stakes the row.
    c.ok(mirror(0, sent(&peer, 0, &b4, 5_000, 0), Party::Member(4)), &[b4]);
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    // The row's standing now carries a mirror on cover, owed to the community.
    c.ok(mirror(1, sent(&peer, 1, &b4, 14_000, 0), Party::Member(4)), &[b4]);
    let owed = c.st.members[&row].debt_out;
    assert!(owed > 0, "the row owes what it bought");
    let covered: u64 =
        c.st.contracts
            .values()
            .filter(|k| k.debtor == row)
            .map(|k| k.community_part())
            .sum();
    assert!(covered > 0, "and some of it rests on the community's cover");

    vote(&mut c, ProposalKind::CloseCorridor { partner_chain_id: PEER.into() }).expect("a debt does not refuse");
    assert_eq!(c.st.corridors[PEER].status, CorridorStatus::Closed);
    assert_eq!(c.st.members[&row].status, MemberStatus::Active, "a row that owes stays");
    assert_eq!(c.st.members[&row].debt_out, owed, "with its debt running its course");
    audit(&c.st).expect("a closed corridor on an owing row audits clean");

    // Past maturity the debt defaults onto the arcs that carried it: the part
    // the community covered is owed to the seed member that stood behind the
    // row, the rest stays with the member the row bought from, and the row,
    // which no one signs for, stays with both.
    let due =
        c.st.contracts
            .values()
            .filter(|k| k.debtor == row)
            .map(|k| k.maturity_epoch)
            .max()
            .unwrap();
    c.goto(due + 1);
    let live: Vec<_> =
        c.st.contracts
            .values()
            .filter(|k| k.debtor == row && k.status == ContractStatus::Expired)
            .map(|k| (k.creditor, k.outstanding))
            .collect();
    assert!(live.contains(&(0, 5_000)), "seed member 0 carries what the community covered: {live:?}");
    assert!(live.contains(&(4, 4_000)), "and the seller keeps what no one covered: {live:?}");
    assert_eq!(c.st.members[&row].status, MemberStatus::Active, "the row stays while it owes");
    assert_eq!(c.st.members[&row].corridor.as_deref(), Some(PEER));
    audit(&c.st).expect("a defaulted row audits clean");
}

/// The boundary exits a closed corridor's row the day it owes nothing, and
/// sweeps to the reserve what reached it meanwhile.
#[test]
fn the_boundary_exits_a_closed_corridors_row_once_it_owes_nothing() {
    let (mut c, peer, row) = world();
    let b4 = key(4);
    // An IOU on nothing: the row owes member 4, uncovered.
    c.ok(mirror(0, sent(&peer, 0, &b4, 5_000, 0), Party::Member(4)), &[b4]);
    vote(&mut c, ProposalKind::CloseCorridor { partner_chain_id: PEER.into() }).unwrap();
    assert_eq!(c.st.members[&row].status, MemberStatus::Active);
    // The debt is gone (paid, or written off by its creditor): the book and the
    // row's cached figure agree on nothing owed, and something reached the row.
    let ids: Vec<_> = c.st.contracts.values().filter(|k| k.debtor == row).map(|k| k.id).collect();
    for id in ids {
        c.st.contracts.remove(&id);
    }
    c.st.members.get_mut(&row).unwrap().debt_out = 0;
    let at = c.st.epoch;
    c.goto(at + 1);
    assert_eq!(c.st.members[&row].status, MemberStatus::Exited, "a row that owes nothing leaves at the boundary");
    audit(&c.st).expect("an exited row audits clean");
}

/// **A close with a send in flight loses it**: the partner may be gone for
/// good, and a corridor that waited on it would stay open for ever. Nothing is
/// refunded, the row exits, and a settlement of that send is refused.
#[test]
fn a_close_marks_the_sends_in_flight_lost_and_a_later_settle_is_refused() {
    let (mut c, peer, row) = world();
    let b4 = key(4);
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    // The row spends what the send paid it on the partner's own send.
    c.ok(mirror(0, sent(&peer, 0, &b4, 10_000, 0), Party::Member(4)), &[b4]);
    assert_eq!((c.st.members[&row].pos, c.st.members[&row].debt_out), (0, 0));
    assert_eq!(record(&c, 0).status, SendStatus::Sent);
    let debt = c.st.members[&3].debt_out;

    vote(&mut c, ProposalKind::CloseCorridor { partner_chain_id: PEER.into() })
        .expect("a send in flight does not refuse");
    let corridor = &c.st.corridors[PEER];
    assert_eq!(corridor.status, CorridorStatus::Closed);
    assert_eq!(record(&c, 0).status, SendStatus::Lost);
    assert!(corridor.in_flight.is_empty() && corridor.waiting.is_empty(), "a lost send leaves flight");
    assert_eq!(c.st.members[&row].status, MemberStatus::Exited);
    assert_eq!(c.st.members[&3].debt_out, debt, "nothing is refunded to the sender");
    c.err(settle(0, handled(&peer, 0, "refused")), &[], ET_COR_ORDER);
    c.err(settle(0, handled(&peer, 0, "mirrored")), &[], ET_COR_ORDER);
    audit(&c.st).expect("a lost send audits clean");
}

#[test]
fn a_closed_corridor_exits_its_row_and_takes_no_more() {
    let (mut c, peer, row) = world();
    vote(&mut c, ProposalKind::CloseCorridor { partner_chain_id: PEER.into() }).unwrap();
    assert_eq!(c.st.corridors[PEER].status, CorridorStatus::Closed);
    assert_eq!(c.st.members[&row].status, MemberStatus::Exited);
    let b3 = key(3);
    c.err(send(3, far(1), 10.0), &[key(3)], ET_COR_NOT_OPEN);
    c.err(mirror(0, sent(&peer, 0, &b3, 100, 0), Party::Member(3)), &[b3], ET_COR_NOT_OPEN);
    c.err(refuse(0, sent(&peer, 0, &b3, 100, 0)), &[], ET_COR_NOT_OPEN);
    // Closing twice, and opening again to a partner whose entry is kept.
    let again = ProposalKind::CloseCorridor { partner_chain_id: PEER.into() };
    assert_eq!(c.apply(Tx::Propose { author: 0, kind: again }, &[key(0)]), Err(Error(ET_COR_NOT_OPEN)));
    // **A closed corridor is final**: it reads no newer set and is not repointed.
    let next = Peer::new(3, 150);
    let update = Tx::CorridorSetUpdate {
        partner: PEER.into(),
        evidence: peer.attest(&peer.everyone(), PEER, 60, "/network/validators", &network_body(PEER, &next.set())),
    };
    c.err(update, &[], ET_COR_NOT_OPEN);
    let repoint = ProposalKind::RepointCorridor {
        partner_chain_id: PEER.into(),
        new_chain_id: "edet-peer-2".into(),
        partner_set: next.set(),
        partner_height: 60,
        partner_unit: UNIT,
        forwarding: false,
    };
    assert_eq!(c.apply(Tx::Propose { author: 0, kind: repoint }, &[key(0)]), Err(Error(ET_COR_NOT_OPEN)));
}

/// A recovered partner: the corridor moves to its new chain id, keeping the
/// row, the sends and the watermarks.
#[test]
fn a_repoint_moves_the_corridor_to_the_recovered_chain_keeping_its_history() {
    let (mut c, peer, row) = world();
    let b4 = key(4);
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    c.ok(mirror(0, sent(&peer, 0, &b4, 100, 0), Party::Member(4)), &[b4]);
    let recovered = Peer::new(3, 160);
    let kind = |new: &str, set: Vec<(Key, u64)>| ProposalKind::RepointCorridor {
        partner_chain_id: PEER.into(),
        new_chain_id: new.into(),
        partner_set: set,
        partner_height: 77,
        partner_unit: UNIT,
        forwarding: false,
    };
    let propose = |c: &mut Chain, kind| c.apply(Tx::Propose { author: 0, kind }, &[key(0)]);
    // To this chain, to a chain with a corridor already, with nothing to count.
    assert_eq!(propose(&mut c, kind(OURS, recovered.set())), Err(Error(ET_COR_OPEN)));
    assert_eq!(propose(&mut c, kind("edet-peer-2", vec![])), Err(Error(ET_COR_OPEN)));
    assert_eq!(propose(&mut c, kind(PEER, vec![])), Err(Error(ET_COR_OPEN)), "a set to count, under the same id too");
    let from_nowhere = ProposalKind::RepointCorridor {
        partner_chain_id: "nowhere".into(),
        new_chain_id: "edet-peer-2".into(),
        partner_set: recovered.set(),
        partner_height: 1,
        partner_unit: UNIT,
        forwarding: false,
    };
    assert_eq!(propose(&mut c, from_nowhere), Err(Error(ET_COR_NOT_OPEN)));

    vote(&mut c, kind("edet-peer-2", recovered.set())).unwrap();
    assert!(!c.st.corridors.contains_key(PEER));
    let moved = &c.st.corridors["edet-peer-2"];
    assert_eq!((moved.row, moved.next_send, moved.next_mirror, moved.partner_height), (row, 1, 1, 77));
    assert_eq!(moved.in_flight.len(), 1);
    assert!(mirrored_below(moved, 0), "the mirrored record is kept, below the watermark");
    assert_eq!(c.st.members[&row].corridor.as_deref(), Some("edet-peer-2"));
    assert_eq!(moved.partner_set, recovered.set());
    assert_eq!(record_on(&c, "edet-peer-2", 0).row, row, "the send's record names the row, whatever the id");

    // Our send is settled on the recovered chain's word, not the lost one's.
    let mirrored = |p: &Peer, chain: &str| {
        p.attest(&p.everyone(), chain, 9, &mirror_path(0), &mirror_body_of(chain, 0, "mirrored"))
    };
    let tx = |ev| Tx::CorridorSettle { partner: "edet-peer-2".into(), evidence: ev };
    c.err(tx(mirrored(&peer, PEER)), &[], ET_COR_EVIDENCE);
    c.ok(tx(mirrored(&recovered, "edet-peer-2")), &[]);
    assert_eq!(record_on(&c, "edet-peer-2", 0).status, SendStatus::Mirrored);
}

/// **A partner whose set outran the record under its own chain id** is
/// followed by the two-thirds vote: a repointing to the same id re-anchors the
/// recorded set and the height, keeping everything else, and the next set
/// update is measured against the new set.
#[test]
fn a_repoint_to_the_same_id_re_anchors_the_set_and_the_next_update_is_measured_against_it() {
    let (mut c, peer, row) = world();
    let b4 = key(4);
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    c.ok(mirror(0, sent(&peer, 0, &b4, 100, 0), Party::Member(4)), &[b4]);
    let before = c.st.corridors[PEER].clone();

    // The partner's set moved past what the record follows: nothing the
    // recorded keys attest reaches it, so no update can.
    let moved = Peer::new(3, 90);
    let update = |p: &Peer, who: &[usize], height: u64, set: &[(Key, u64)]| Tx::CorridorSetUpdate {
        partner: PEER.into(),
        evidence: p.attest(who, PEER, height, "/network/validators", &network_body(PEER, set)),
    };
    c.err(update(&moved, &moved.everyone(), 50, &moved.set()), &[], ET_COR_EVIDENCE);

    vote(
        &mut c,
        ProposalKind::RepointCorridor {
            partner_chain_id: PEER.into(),
            new_chain_id: PEER.into(),
            partner_set: moved.set(),
            partner_height: 40,
            partner_unit: UNIT,
            forwarding: false,
        },
    )
    .expect("the same id re-anchors");
    let after = &c.st.corridors[PEER];
    assert_eq!((after.partner_set.clone(), after.partner_height), (moved.set(), 40));
    assert_eq!(
        (after.row, after.status, after.next_send, after.next_mirror, after.in_flight.clone(), after.mirrored.clone()),
        (before.row, before.status, before.next_send, before.next_mirror, before.in_flight, before.mirrored),
        "everything else is kept"
    );
    assert_eq!(c.st.members[&row].corridor.as_deref(), Some(PEER));
    audit(&c.st).expect("a re-anchored corridor audits clean");

    // The next update is measured against the new set, and a higher height.
    let next = rotated(&moved, 2, &Peer::new(1, 130), 1);
    c.err(update(&peer, &peer.everyone(), 60, &next.set()), &[], ET_COR_EVIDENCE);
    c.err(update(&moved, &moved.everyone(), 40, &next.set()), &[], ET_COR_SET);
    c.ok(update(&moved, &moved.everyone(), 60, &next.set()), &[]);
    assert_eq!(c.st.corridors[PEER].partner_set, next.set());
}

/// **A height the corridor follows never moves back, except by a repointing.**
/// The set update and the unit update each read a partner height past the one
/// recorded and write it, so nothing but a repointing, which re-anchors the
/// record at the height its vote read (any, including a lower one), writes a
/// height below the one before. This is the one clause that compares a row
/// with itself before the block, so only the delta path can ask it: the cache
/// remembers the heights the last clean audit saw, and the definition, which
/// reads one state, has nothing to compare. A repointing on record for the
/// corridor sets the clause aside.
///
/// Mutation that bites: drop `invariants::heights_hold` from the delta path;
/// both lowered heights pass.
#[test]
fn a_height_the_corridor_follows_does_not_move_back_unless_a_repointing_moved_it() {
    let (mut c, _, _) = world();
    // The set followed to a later height than the unit, so the two differ.
    {
        let corridor = c.st.corridors.get_mut(&PEER.to_string()).unwrap();
        corridor.partner_height = 20;
        corridor.unit_height = 15;
    }
    let mut warm_st = c.st.clone();
    let mut warm = AuditCache::default();
    audit_with_cache(&mut warm_st, &mut warm).expect("the scene is legal");
    audit_with_cache(&mut warm_st, &mut warm).expect("and stays legal");

    type Corruption = (&'static str, Box<dyn Fn(&mut State)>);
    let cases: Vec<Corruption> = vec![
        ("a set height lowered", Box::new(|s| s.corridors.get_mut(&PEER.to_string()).unwrap().partner_height = 19)),
        ("a unit height lowered", Box::new(|s| s.corridors.get_mut(&PEER.to_string()).unwrap().unit_height = 14)),
    ];
    for (what, corrupt) in cases {
        let mut st = warm_st.clone();
        let mut cache = warm.clone();
        corrupt(&mut st);
        audit(&st).expect("the definition reads one state, and a lowered height is a legal figure in it");
        let full = cache.full_audits();
        let verdict = audit_with_cache(&mut st, &mut cache).expect_err(&format!("{what}: the cached audit HID it"));
        assert!(verdict.0.contains("moved back"), "{what}: refused for another reason: {}", verdict.0);
        assert_eq!(cache.full_audits(), full, "{what}: caught, but by the whole audit rather than the delta");
    }

    // A height RAISED is the set update and the unit update, and passes.
    let mut st = warm_st.clone();
    let mut cache = warm.clone();
    {
        let corridor = st.corridors.get_mut(&PEER.to_string()).unwrap();
        corridor.partner_height = 21;
        corridor.unit_height = 16;
    }
    audit_with_cache(&mut st, &mut cache).expect("a height that rose is the usual update");
}

/// **A repointing may re-anchor the record below the heights it held**, and
/// the audit lets it: the vote reads the recovered partner's own heights, and
/// a partner re-founded from a certified state counts from there. Driven
/// through the real vote, so the harness holds the cold and the cached audit
/// to one verdict over it; the next set update is measured against the new,
/// lower height.
///
/// Mutation that bites: drop the repointing exemption from
/// `invariants::heights_hold`; the harness reports the cache inventing a
/// violation at the enacting assent.
#[test]
fn a_repointing_may_re_anchor_a_corridor_below_the_heights_it_held() {
    let (mut c, _, _) = world();
    {
        let corridor = c.st.corridors.get_mut(&PEER.to_string()).unwrap();
        corridor.partner_height = 20;
        corridor.unit_height = 15;
    }
    let moved = Peer::new(3, 90);
    vote(
        &mut c,
        ProposalKind::RepointCorridor {
            partner_chain_id: PEER.into(),
            new_chain_id: PEER.into(),
            partner_set: moved.set(),
            partner_height: 5,
            partner_unit: UNIT,
            forwarding: false,
        },
    )
    .expect("the same id re-anchors, at a lower height");
    let after = &c.st.corridors[PEER];
    assert_eq!((after.partner_height, after.unit_height), (5, 5), "both heights follow the vote");

    // The recovered partner's later heights are updates like any other.
    let update = Tx::CorridorSetUpdate {
        partner: PEER.into(),
        evidence: moved.attest(&moved.everyone(), PEER, 6, "/network/validators", &network_body(PEER, &moved.set())),
    };
    c.ok(update, &[]);
    assert_eq!(c.st.corridors[PEER].partner_height, 6);
}

// ------------------------------------------------- the review's findings --

/// A key no signature can ever verify under: not a point on the curve.
fn not_a_point() -> Key {
    (0..=255u8)
        .map(|b| [b; 32])
        .find(|k| ed25519_dalek::VerifyingKey::from_bytes(k).is_err())
        .expect("some repeated byte is no point")
}

fn update(ev: Evidence) -> Tx {
    Tx::CorridorSetUpdate { partner: PEER.into(), evidence: ev }
}

/// **Read the partner's set again**, as its whole recorded set attests it at
/// the next partner height: the record is renewed for another trusting
/// period (`peer` is the partner the corridor records).
fn read_again(c: &mut Chain, peer: &Peer) {
    let corridor = &c.st.corridors[PEER];
    let (height, body) = (corridor.partner_height + 1, network_body(PEER, &corridor.partner_set));
    assert_eq!(corridor.partner_set, peer.set(), "the peer is the partner the corridor records");
    c.ok(update(peer.attest(&peer.everyone(), PEER, height, VALIDATORS, &body)), &[]);
}

/// **A set update reads the set again, as the partner serves it**: the same
/// set, in whatever order it is served and with a validator of no power left
/// in, is the set recorded and confirms it at a higher height; a change of
/// power is a change; and a closed corridor takes none.
#[test]
fn a_set_update_reads_the_set_as_served_and_a_closed_corridor_takes_none() {
    let (mut c, peer, _) = world();
    let all = peer.everyone();
    let same = peer.set();
    c.ok(update(peer.attest(&all, PEER, 50, VALIDATORS, &network_body(PEER, &same))), &[]);
    let mut reversed = same.clone();
    reversed.reverse();
    c.ok(update(peer.attest(&all, PEER, 51, VALIDATORS, &network_body(PEER, &reversed))), &[]);
    // A validator with no power is left out by the registry: still the same set.
    let mut padded = same.clone();
    padded.push(([0xEEu8; 32], 0));
    c.ok(update(peer.attest(&all, PEER, 52, VALIDATORS, &network_body(PEER, &padded))), &[]);
    let corridor = &c.st.corridors[PEER];
    assert_eq!((corridor.partner_set.clone(), corridor.partner_height), (same.clone(), 52));
    let mut heavier = same.clone();
    heavier[0].1 = 2;
    c.ok(update(peer.attest(&all, PEER, 53, VALIDATORS, &network_body(PEER, &heavier))), &[]);
    assert_eq!(c.st.corridors[PEER].partner_set, heavier);
    assert_eq!(c.st.corridors[PEER].partner_height, 53);

    vote(&mut c, ProposalKind::CloseCorridor { partner_chain_id: PEER.into() }).unwrap();
    let next = Peer::new(3, 150);
    c.err(update(peer.attest(&all, PEER, 99, VALIDATORS, &network_body(PEER, &next.set()))), &[], ET_COR_NOT_OPEN);
}

/// **At most 96 validators**: a larger partner is refused when the vote opens
/// or repoints, and when a set update would record it.
#[test]
fn a_partner_set_is_at_most_ninety_six_validators() {
    use edet_state::corridor::MAX_PARTNER_SET;
    assert_eq!(MAX_PARTNER_SET, 96);
    let open = |peer: &Peer| ProposalKind::OpenCorridor {
        partner_chain_id: PEER.into(),
        partner_set: peer.set(),
        partner_height: 10,
        partner_unit: UNIT,
        forwarding: false,
    };
    let mut c = Chain::founded(3, 3);
    let big = Peer::new(97, 40);
    assert_eq!(vote(&mut c, open(&big)), Err(Error(ET_COR_OPEN)), "97 keys are refused at the opening");
    assert!(c.st.corridors.is_empty());
    let fits = Peer::new(96, 40);
    vote(&mut c, open(&fits)).expect("96 keys open");

    let repoint = |peer: &Peer| ProposalKind::RepointCorridor {
        partner_chain_id: PEER.into(),
        new_chain_id: "edet-peer-2".into(),
        partner_set: peer.set(),
        partner_height: 20,
        partner_unit: UNIT,
        forwarding: false,
    };
    assert_eq!(c.apply(Tx::Propose { author: 0, kind: repoint(&big) }, &[key(0)]), Err(Error(ET_COR_OPEN)));
    let all = fits.everyone();
    c.err(update(fits.attest(&all, PEER, 30, VALIDATORS, &network_body(PEER, &big.set()))), &[], ET_COR_SET);
    assert_eq!(c.st.corridors[PEER].partner_set.len(), 96);
}

/// A chain id is one a URL path carries unescaped, for the partner's, the
/// repointed and this chain's own.
#[test]
fn a_chain_id_a_corridor_names_is_path_safe() {
    use edet_state::corridor::path_safe;
    for ok in ["edet-peer", "a.b_c~d-1", "X9"] {
        assert!(path_safe(ok), "{ok}");
    }
    for bad in ["", "a/b", "a b", "a?x=1", "a#b", "a%2Fb", "é", "a\nb", "a..b/"] {
        assert!(!path_safe(bad), "{bad:?}");
    }
    let peer = Peer::new(3, 40);
    let mut c = Chain::founded(3, 3);
    for id in ["edet/peer", "edet peer", "edet?peer"] {
        let kind = ProposalKind::OpenCorridor {
            partner_chain_id: id.into(),
            partner_set: peer.set(),
            partner_height: 10,
            partner_unit: UNIT,
            forwarding: false,
        };
        assert_eq!(c.apply(Tx::Propose { author: 0, kind }, &[key(0)]), Err(Error(ET_COR_OPEN)), "{id}");
    }
    let (mut c, _, _) = world();
    let repoint = ProposalKind::RepointCorridor {
        partner_chain_id: PEER.into(),
        new_chain_id: "edet/peer-2".into(),
        partner_set: peer.set(),
        partner_height: 20,
        partner_unit: UNIT,
        forwarding: false,
    };
    assert_eq!(c.apply(Tx::Propose { author: 0, kind: repoint }, &[key(0)]), Err(Error(ET_COR_OPEN)));
    // This chain's own id stands in every path the partner is asked for.
    c.st.chain_id = "edet dev".into();
    c.err(send(3, far(0xB1), 10.0), &[key(3)], ET_COR_NOT_OPEN);
    assert_eq!(c.st.corridors[PEER].next_send, 0);
}

/// **A send is bounded by what it would leave waiting**: a beneficiary that is
/// no point on the curve can never sign a mirror, and a member has at most
/// two STALE sends waiting on a corridor, older than a calendar day, while a
/// fresh send is bounded by its funding alone; a settled stale send frees its
/// place, and another member is not held by it.
///
/// Mutation that bites: count every send in flight; the fourth fresh send is
/// refused. Ask the cap before the sender's signature; a send another member
/// signs reads member 3's stale count (`ET-COR-012`).
#[test]
fn a_send_names_a_real_key_and_a_member_has_two_stale_sends_waiting_at_most() {
    use edet_kernel::constants::{MAX_STALE_SENDS, STALE_SEND_DAYS};
    assert_eq!((MAX_STALE_SENDS, STALE_SEND_DAYS), (2, 1));
    let (mut c, peer, _) = world();
    c.err(send(3, not_a_point(), 10.0), &[key(3)], ET_ADM_BAD_KEYS);
    assert_eq!(c.st.corridors[PEER].next_send, 0, "a refused send takes no number");

    // Fresh: as many as the funding carries.
    for i in 0..4u8 {
        c.ok(send(3, far(0xB1 + i), 10.0), &[key(3)]);
    }
    assert_eq!(c.st.corridors[PEER].next_send, 4);
    assert_eq!(c.st.corridors[PEER].waiting[&3].len(), 4, "the sender's own set names them");
    // A day on they are not yet stale; the day after they are, and the cap
    // bites: four stale is past two.
    c.goto(STALE_SEND_DAYS);
    c.ok(send(3, far(0xB5), 10.0), &[key(3)]);
    c.goto(STALE_SEND_DAYS + 1);
    c.err(send(3, far(0xB6), 10.0), &[key(3)], ET_COR_BUSY);
    // **The cap is the sender's own to read**: a send another member signs
    // naming member 3, at its cap, is refused for the signature, as one naming
    // member 4, with nothing waiting, is.
    c.err(send(3, far(0xB6), 10.0), &[key(4)], ET_MEM_NOT_SIGNER);
    c.err(send(4, far(0xB6), 10.0), &[key(3)], ET_MEM_NOT_SIGNER);
    // Another member is not held by it.
    c.ok(send(4, far(0xB6), 10.0), &[key(4)]);
    // Settling three of the stale ones leaves one stale and one fresh: a
    // send is taken again.
    for n in 0..3 {
        c.ok(settle(n, handled(&peer, n, "mirrored")), &[]);
    }
    c.ok(send(3, far(0xB7), 10.0), &[key(3)]);
    // Two days on, the two left from the first day and the one from the
    // second are stale: refused until one settles.
    c.goto(STALE_SEND_DAYS + 3);
    c.err(send(3, far(0xB8), 10.0), &[key(3)], ET_COR_BUSY);
    c.ok(settle(3, handled(&peer, 3, "refused")), &[]);
    c.err(send(3, far(0xB8), 10.0), &[key(3)], ET_COR_BUSY);
    c.ok(settle(4, handled(&peer, 4, "mirrored")), &[]);
    c.ok(send(3, far(0xB8), 10.0), &[key(3)]);
    audit(&c.st).expect("the index and the senders' sets audit clean");
}

/// **A send that floors to dust is refused before it takes a number**, as the
/// mirror floors the partner's: a member holding something to net it against
/// would otherwise number a payment nobody can book.
#[test]
fn a_send_that_floors_to_dust_takes_no_number() {
    let (mut c, peer, _) = world();
    let b4 = key(4);
    // The row owes member 4, so 4's tiny send would net against it.
    c.ok(mirror(0, sent(&peer, 0, &b4, 5_000, 0), Party::Member(4)), &[b4]);
    let dust = c.st.params.dust;
    c.err(send(4, far(0xB1), dust), &[b4], ET_CTR_BAD_AMOUNT);
    c.err(send(4, far(0xB1), dust * 1.01), &[b4], ET_CTR_BAD_AMOUNT);
    c.err(send(4, far(0xB1), 0.0), &[b4], ET_CTR_BAD_AMOUNT);
    assert_eq!(c.st.corridors[PEER].next_send, 0);
    c.ok(send(4, far(0xB1), 1.0), &[b4]);
    assert_eq!(c.st.corridors[PEER].next_send, 1);
}

/// **A refusal waits from the day the number entered the window**, where that
/// is later than the send's day: the window's first numbers entered on the
/// day the corridor opened; a number past the window is nobody's to act on;
/// when the watermark moves, the numbers that entered the window with it have
/// that day as their own (`Corridor.entered`, one run a day the watermark
/// moved), so a send that waited outside the window behind a flood is not
/// refused the day it enters, while one that entered with the opening is
/// refused on its own day's wait.
///
/// Mutation that bites: count the wait from the send's day alone; the send
/// numbered `W`, made on day 0, is refused the day it enters.
#[test]
fn a_refusal_waits_from_the_day_the_number_entered_the_window() {
    let (mut c, peer, _) = world();
    let b3 = key(3);
    assert_eq!(c.st.corridors[PEER].entered, vec![(0, 0)], "the window's first numbers entered on day 0");
    c.goto(WAIT);
    // Past the window: not yet the corridor's, mirrored or refused.
    c.err(refuse(W, sent(&peer, W, &b3, 1_000, 0)), &[], ET_COR_ORDER);
    c.err(mirror(W, sent(&peer, W, &b3, 1_000, 0), Party::Member(3)), &[b3], ET_COR_ORDER);
    // Number 0, made on day 0, is refused today; number W enters the window.
    c.ok(refuse(0, sent(&peer, 0, &b3, 1_000, 0)), &[]);
    let corridor = &c.st.corridors[PEER];
    assert_eq!((corridor.next_mirror, corridor.entered.clone()), (1, vec![(0, 0), (W, WAIT)]));
    assert_eq!((entered_day(corridor, 1), entered_day(corridor, W - 1), entered_day(corridor, W)), (0, 0, WAIT));
    // Number 1 was made on day 0 and entered on day 0: refused today, no
    // window of its own. The watermark's second move today adds no run.
    c.ok(refuse(1, sent(&peer, 1, &b3, 1_000, 0)), &[]);
    assert_eq!(c.st.corridors[PEER].entered, vec![(0, 0), (W, WAIT)]);
    // Number W was made on day 0 as well, but entered only today.
    c.err(refuse(W, sent(&peer, W, &b3, 1_000, 0)), &[], ET_COR_WAIT);
    c.goto(2 * WAIT - 1);
    c.err(refuse(W, sent(&peer, W, &b3, 1_000, 0)), &[], ET_COR_WAIT);
    // Its recipient may still mirror it in that window.
    c.ok(mirror(W, sent(&peer, W, &b3, 1_000, 0), Party::Member(3)), &[b3]);
    // Number W + 1 entered the window on day WAIT too, with the second move.
    c.goto(2 * WAIT);
    c.ok(refuse(W + 1, sent(&peer, W + 1, &b3, 1_000, 0)), &[]);
    // Number 2, in the window since the opening, is refused at once, and the
    // watermark's move today starts a run of today.
    c.ok(refuse(2, sent(&peer, 2, &b3, 1_000, 0)), &[]);
    let corridor = &c.st.corridors[PEER];
    assert_eq!(corridor.next_mirror, 3);
    assert_eq!(corridor.entered, vec![(0, 0), (W, WAIT), (W + 2, 2 * WAIT)]);
    assert_eq!(
        corridor.refused.iter().copied().collect::<Vec<_>>(),
        vec![W + 1],
        "marked until the watermark passes it"
    );
    assert!(corridor.handled.contains_key(&W));
    audit(&c.st).expect("the runs audit clean");
}

/// **A refusal does not wait where the mirror provably cannot apply**, by the
/// predicates the mirror refuses on; a send that can still be mirrored waits.
#[test]
fn a_send_that_cannot_be_mirrored_is_refused_at_once() {
    let (mut c, peer, _) = world();
    let unit = c.st.seat_price_minor();
    let at_once = |c: &mut Chain, beneficiary: Key, amount: u64, what: &str| {
        let n = c.st.corridors[PEER].next_mirror;
        let day = c.st.epoch;
        c.ok(refuse(n, sent(&peer, n, &beneficiary, amount, day)), &[]);
        assert_eq!(c.st.corridors[PEER].next_mirror, n + 1, "{what}");
    };
    // A member who can sign waits the whole window.
    c.err(refuse(0, sent(&peer, 0, &key(3), 1_000, 0)), &[], ET_COR_WAIT);
    // A key no signature verifies under.
    at_once(&mut c, not_a_point(), 1_000, "a key that is no point");
    // A member that has exited, one that is suspended.
    c.st.members.get_mut(&5).unwrap().status = MemberStatus::Exited;
    at_once(&mut c, key(5), 1_000, "an exited member");
    c.st.members.get_mut(&4).unwrap().status = MemberStatus::Suspended;
    at_once(&mut c, key(4), 1_000, "a suspended member");
    // A key parked in a pending rotation cannot be seated. Written by hand,
    // so noted in the claimed-keys index as `RotateRequest` notes it.
    let parked = far(0x77);
    c.st.members.get_mut(&3).unwrap().pending_rotation =
        Some(PendingRotation { new_keys: vec![parked], opened_epoch: c.st.epoch });
    c.st.claimed.note(parked, 3);
    at_once(&mut c, parked, unit, "a key parked in a rotation");
    // A key with no row, paid under the seat unit; at the unit it waits.
    let newcomer = far(0x55);
    at_once(&mut c, newcomer, unit - 1, "a first payment under the seat unit");
    let (day, n) = (c.st.epoch, c.st.corridors[PEER].next_mirror);
    c.err(refuse(n, sent(&peer, n, &newcomer, unit, day)), &[], ET_COR_WAIT);
    // An amount at or under dust books nothing.
    let dust = c.st.params.dust_minor();
    c.err(refuse(n, sent(&peer, n, &key(3), 1_000, day)), &[], ET_COR_WAIT);
    at_once(&mut c, key(3), dust, "an amount at dust");
}

/// The partner's send `n` as the whole set attests it marked lost: the full
/// body, as a send still on its record serves it.
fn lost(peer: &Peer, n: u64, beneficiary: &Key, amount_minor: u64, day: u64) -> Evidence {
    peer.attest(&peer.everyone(), PEER, 100 + n, &send_path(n), &send_body(n, beneficiary, amount_minor, day, "lost"))
}

/// The partner's send `n` given up and then pruned, as its view serves a
/// number below its `next_send` with no record: `lost`, the rest zero or empty.
fn lost_and_pruned(peer: &Peer, n: u64) -> Evidence {
    let pruned = json!({ "n": n, "sender": 0, "beneficiary": "", "amount_minor": 0, "day": 0, "status": "lost" });
    peer.attest(&peer.everyone(), PEER, 100 + n, &send_path(n), &page_body(n, vec![pruned]))
}

/// **A send the partner marked lost is refused at once and the line moves
/// on.** Its sender's ledger gave it up (a retention of days unsettled, or the
/// close) and refunds it to nobody, so no signature here could make it a
/// mirror: the refusal takes it on the day it is read, inside what would be its
/// wait, pays nobody and keeps no record, and the send behind it is the head
/// from today, mirrored as any other. The pruned shape (`lost`, nothing else)
/// is refused the same way, at once.
///
/// Mutation that bites: read `lost` as a status nothing acts on in
/// `partner_send` (`ET-COR-005`), or send it through the wait; the head never
/// moves and every later send queues behind it.
#[test]
fn a_send_the_partner_marked_lost_is_refused_at_once_and_the_line_moves_on() {
    let (mut c, peer, row) = world();
    let b3 = key(3);
    let day = c.st.calendar_epoch(c.st.epoch);
    // A sent one on the same day still waits: the comparison the lost one beats.
    c.err(refuse(0, sent(&peer, 0, &b3, 1_000, day)), &[], ET_COR_WAIT);
    let before = (c.st.members[&3].pos, c.st.members[&3].debt_out, c.st.members[&row].pos, c.st.contracts.len());
    c.ok(refuse(0, lost(&peer, 0, &b3, 1_000, day)), &[]);
    let corridor = &c.st.corridors[PEER];
    assert_eq!(corridor.next_mirror, 1, "refused on the day, no wait");
    assert!(corridor.handled.is_empty() && corridor.refused.is_empty() && corridor.mirrored.is_empty(), "no record");
    let after = (c.st.members[&3].pos, c.st.members[&3].debt_out, c.st.members[&row].pos, c.st.contracts.len());
    assert_eq!(after, before, "nothing is paid to the beneficiary or by the row");
    // Handled once.
    c.err(refuse(0, lost(&peer, 0, &b3, 1_000, day)), &[], ET_COR_ORDER);
    // Given up and pruned on the partner: the same, at once.
    c.ok(refuse(1, lost_and_pruned(&peer, 1)), &[]);
    assert_eq!(c.st.corridors[PEER].next_mirror, 2);
    // The line moved on: the next send is mirrored.
    c.ok(mirror(2, sent(&peer, 2, &b3, 1_000, day), Party::Member(3)), &[b3]);
    assert_eq!(c.st.corridors[PEER].next_mirror, 3);
    audit(&c.st).expect("a line past a lost send audits clean");
}

/// **A mirror of a lost send is refused** (`ET-COR-005`), whatever the
/// beneficiary signs: its sender's ledger refunds it to nobody and keeps what
/// it was paid, so paying it here would pay twice for nothing. Nothing moves.
///
/// Mutation that bites: take a `lost` body as `sent` in `vet_mirror`; the
/// beneficiary is paid for a send its sender's ledger has written off.
#[test]
fn a_mirror_of_a_lost_send_is_refused() {
    let (mut c, peer, row) = world();
    let b3 = key(3);
    let row_pos = c.st.members[&row].pos;
    c.err(mirror(0, lost(&peer, 0, &b3, 1_000, 0), Party::Member(3)), &[b3], ET_COR_CLAIM);
    c.err(mirror(0, lost_and_pruned(&peer, 0), Party::Member(3)), &[b3], ET_COR_CLAIM);
    assert_eq!(c.st.corridors[PEER].next_mirror, 0);
    assert_eq!(c.st.members[&row].pos, row_pos);
}

/// **A page is evidence for every number it covers, and for no other.** One
/// attested page of three rows mirrors numbers 1 and 2 of the window and
/// refuses 0 after its wait; a page whose path does not cover the number, a
/// page of another reader, the per-send view, a page asking nothing or more
/// than the window, and a path not written as the ledger writes one are
/// evidence that does not verify (`ET-COR-004`); a covering page with no row
/// for the number says nothing of it (`ET-COR-005`); the page of the whole
/// window covers it.
///
/// Mutation that bites: take the first row of the page in `partner_send`
/// whatever its number; the mirror of 2 pays number 0's amount.
#[test]
fn a_page_is_evidence_for_every_number_it_covers_and_no_other() {
    let (mut c, peer, row_id) = world();
    let (b3, b4) = (key(3), key(4));
    let all = peer.everyone();
    let rows = vec![row(0, &b3, 1_000, 0, "sent"), row(1, &b4, 2_000, 0, "sent"), row(2, &b3, 3_000, 0, "sent")];
    let page = peer.attest(&all, PEER, 100, &sends_page_path(OURS, 0, 3), &page_body(0, rows));
    let owed = row_owes(&c, row_id, 3);
    c.ok(mirror(1, page.clone(), Party::Member(4)), &[b4]);
    c.ok(mirror(2, page.clone(), Party::Member(3)), &[b3]);
    assert_eq!(row_owes(&c, row_id, 3) - owed, 3_000, "number 2's amount, picked out of the page");
    assert_eq!(c.st.corridors[PEER].next_mirror, 0);
    c.err(refuse(0, page.clone()), &[], ET_COR_WAIT);
    c.goto(WAIT);
    c.ok(refuse(0, page.clone()), &[]);
    assert_eq!(c.st.corridors[PEER].next_mirror, 3);
    // A number the page does not cover.
    c.err(mirror(3, page, Party::Member(3)), &[b3], ET_COR_EVIDENCE);
    // Paths that are no page of this chain's line covering the number.
    let body = page_body(5, vec![row(5, &b3, 1_000, 0, "sent")]);
    for bad in [
        sends_page_path(OURS, 6, 1),
        sends_page_path(OURS, 0, 5),
        sends_page_path("edet-other", 5, 1),
        format!("/corridor/{OURS}/send/5"),
        sends_page_path(OURS, 5, 0),
        sends_page_path(OURS, 5, W + 1),
        format!("/corridor/{OURS}/sends?from=05&limit=1"),
        format!("/corridor/{OURS}/sends?limit=1&from=5"),
        format!("/corridor/{OURS}/sends?from=5&limit=1&x=1"),
    ] {
        c.err(mirror(5, peer.attest(&all, PEER, 100, &bad, &body), Party::Member(3)), &[b3], ET_COR_EVIDENCE);
    }
    // A covering page with no row for the number says nothing of it.
    let path = sends_page_path(OURS, 5, 2);
    c.err(mirror(5, peer.attest(&all, PEER, 100, &path, &page_body(5, vec![])), Party::Member(3)), &[b3], ET_COR_CLAIM);
    let other = page_body(5, vec![row(6, &b3, 1_000, 0, "sent")]);
    c.err(mirror(5, peer.attest(&all, PEER, 100, &path, &other), Party::Member(3)), &[b3], ET_COR_CLAIM);
    // The page of the whole window covers it.
    let whole =
        peer.attest(&all, PEER, 100, &sends_page_path(OURS, 3, W), &page_body(3, vec![row(5, &b3, 1_000, 0, "sent")]));
    c.ok(mirror(5, whole, Party::Member(3)), &[b3]);
    assert!(c.st.corridors[PEER].handled.contains_key(&5));
    // The path reads back as it is written, and nothing else does.
    assert_eq!(parse_sends_page_path(&sends_page_path("edet-x", 7, 9)), Some(("edet-x", 7, 9)));
    assert_eq!(parse_sends_page_path("/corridor/edet-x/sends?from=+7&limit=9"), None);
    assert_eq!(parse_sends_page_path("/corridor/a b/sends?from=7&limit=9"), None);
    assert_eq!(parse_sends_page_path("/corridor/edet-x/sends/7"), None);
    audit(&c.st).expect("a window with pages behind it audits clean");
}

/// **The window bounds what the ledger keeps ahead of the watermark, and the
/// prefix is passed whole**: a first number nobody handles holds its place
/// while the `W − 1` behind it are refused at once (keys nobody can sign
/// for), each marked and the line as the ledger sees it one number long; the
/// number past the window is out of order until the first is refused, which
/// moves the watermark past the whole prefix, drops every mark, and gives
/// the numbers that entered the window the day they did.
///
/// Mutation that bites: drop the `refused.remove` from `advance`; the marks
/// outlive their place and the audit halts on a refused number below the
/// watermark.
#[test]
fn the_window_bounds_what_is_kept_ahead_of_the_watermark_and_the_prefix_is_passed_whole() {
    let (mut c, peer, _) = world();
    let b3 = key(3);
    let nobody = not_a_point();
    c.err(refuse(0, sent(&peer, 0, &b3, 1_000, 0)), &[], ET_COR_WAIT);
    for n in 1..W {
        c.ok(refuse(n, sent(&peer, n, &nobody, 1_000, 0)), &[]);
    }
    let corridor = &c.st.corridors[PEER];
    assert_eq!((corridor.next_mirror, corridor.refused.len() as u64), (0, W - 1));
    assert_eq!(unhandled_numbers(corridor), vec![0], "the line as the ledger sees it");
    audit(&c.st).expect("a window of marks audits clean");
    c.err(refuse(W, sent(&peer, W, &nobody, 1_000, 0)), &[], ET_COR_ORDER);
    c.goto(WAIT);
    c.ok(refuse(0, sent(&peer, 0, &b3, 1_000, 0)), &[]);
    let corridor = &c.st.corridors[PEER];
    assert_eq!((corridor.next_mirror, corridor.refused.len()), (W, 0), "the prefix passed whole, no mark left");
    assert_eq!(corridor.entered, vec![(W, WAIT)], "the runs below the watermark are dropped");
    assert_eq!(unhandled_numbers(corridor)[..3], [W, W + 1, W + 2]);
    // Number W entered today: it waits a window of its own, mirrored inside it.
    c.err(refuse(W, sent(&peer, W, &b3, 1_000, 0)), &[], ET_COR_WAIT);
    c.ok(mirror(W, sent(&peer, W, &b3, 1_000, 0), Party::Member(3)), &[b3]);
    assert_eq!(c.st.corridors[PEER].next_mirror, W + 1);
    audit(&c.st).expect("a watermark past a window audits clean");
}

/// **A mirrored record ahead of the watermark is kept whatever its age**, or a
/// number held in the window behind a stuck prefix for two retentions could be
/// mirrored twice; once the watermark passes it, it goes two retentions after
/// the mirror as any record does.
///
/// Mutation that bites: prune by age alone; the second mirror pays again.
#[test]
fn a_mirrored_record_ahead_of_the_watermark_is_kept_whatever_its_age() {
    use edet_kernel::constants::CLOSED_RETENTION_EPOCHS as RETENTION;
    let (mut c, peer, _) = world();
    let b4 = key(4);
    c.ok(mirror(1, sent(&peer, 1, &b4, 1_000, 0), Party::Member(4)), &[b4]);
    let at = c.st.corridors[PEER].handled[&1].epoch;
    c.goto(at + 2 * RETENTION + 1);
    assert!(c.st.corridors[PEER].handled.contains_key(&1), "ahead of the watermark, kept");
    read_again(&mut c, &peer);
    c.err(mirror(1, sent(&peer, 1, &b4, 1_000, 0), Party::Member(4)), &[b4], ET_COR_ORDER);
    // The first number, given up on the partner, is refused at once and the
    // watermark passes both, the record folding into a run stamped with the
    // mirror's epoch; the next boundary drops the old run.
    c.ok(refuse(0, lost_and_pruned(&peer, 0)), &[]);
    let corridor = &c.st.corridors[PEER];
    assert_eq!((corridor.next_mirror, corridor.mirrored.clone()), (2, vec![(1, 1, at)]));
    assert!(mirrored_below(corridor, 1), "dropped by the boundary, not by the refusal");
    let epoch = c.st.epoch;
    c.goto(epoch + 1);
    assert!(!mirrored_below(&c.st.corridors[PEER], 1), "below the watermark and past two retentions");
    assert_eq!(
        handling_of(&c.st.corridors[PEER], 1),
        WireMirrorStatus::Refused,
        "and reads refused, as a pruned record does"
    );
    audit(&c.st).expect("clean");
}

/// **A mirror whose evidence does not verify is the seller's to bear**, never
/// the corridor row's: garbage cannot drain the row's allowance or headroom.
#[test]
fn a_mirror_with_bad_evidence_does_not_spend_the_rows_budget() {
    let (mut c, peer, row) = world();
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    assert!(edet_state::bond::free_remaining(&c.st, row) > 0, "the row has an allowance to spend");
    let b4 = key(4);
    let mut forged = sent(&peer, 0, &b4, 100, 0);
    forged.attestations[0].2 = [7u8; 64];
    c.err(mirror(0, forged, Party::Member(4)), &[b4], ET_COR_EVIDENCE);
    // Evidence that verifies and names another beneficiary.
    c.err(mirror(0, sent(&peer, 0, &key(3), 100, 0), Party::Member(4)), &[b4], ET_COR_CLAIM);
    // Another path.
    let wrong = peer.attest(&peer.everyone(), PEER, 100, &send_path(9), &send_body(9, &b4, 100, 0, "sent"));
    c.err(mirror(0, wrong, Party::Member(4)), &[b4], ET_COR_EVIDENCE);
    let r = &c.st.members[&row];
    assert_eq!((r.bond_free_used, r.bond_enc()), (0, 0), "the row paid for none of them");
    assert!(c.st.members[&4].bond_free_used >= 1 || c.st.members[&4].bond_enc() > 0, "the signer bore them");
    c.ok(mirror(0, sent(&peer, 0, &b4, 100, 0), Party::Member(4)), &[b4]);
    assert_eq!(c.st.members[&row].bond_free_used, 1, "a mirror that applies is the row's own");
}

/// **A mirror the dispatch refuses costs the corridor row nothing.** The row
/// pays a mirror only where the mirror can apply, and everything the dispatch
/// refuses on that the state shows is asked by the gate: a first payment under
/// the seat unit, an amount at dust or past the ceiling, a seller that has
/// exited, a key spoken for, and a term outside the bounds a booked remainder
/// is held to. A suspended seller may be paid but not left an IOU, which the
/// row's cover decides and the gate cannot see, so where the mirror books a
/// remainder it pays its own mirror's charge (and, being no payer, is refused
/// at the gate unless a member co-signs). Forty-five refusals, five of each of nine kinds, leave the row's
/// allowance and headroom whole.
///
/// Mutation that bites: let `vet_mirror` pass any of the kinds, or the
/// suspended seller's mirror be the row's; the row is charged for its five
/// refusals.
#[test]
fn a_mirror_refused_at_dispatch_costs_the_row_nothing() {
    use edet_kernel::constants::{MAX_AMOUNT_MINOR, MAX_HORIZON_EPOCHS};
    let (mut c, peer, row) = world();
    // The row holds a balance (an allowance of its own) and reach a seat could
    // rest on (members have staked it by paying its debts), so a mirror that
    // seats a key is one it would bond.
    c.back(0, 3, 1500.0);
    c.ok(mirror(0, sent(&peer, 0, &key(4), 100_000, 0), Party::Member(4)), &[key(4)]);
    c.ok(send(3, far(0xB1), 1000.0), &[key(3)]);
    c.ok(send(3, far(0xB2), 100.0), &[key(3)]);
    c.goto(1);
    assert!(edet_state::bond::free_remaining(&c.st, row) > 0, "the row has an allowance to spend");
    let spent = |c: &Chain| {
        let r = &c.st.members[&row];
        (r.bond_free_used, r.bond_enc(), r.seat_slot, r.bond_denied_this_epoch)
    };
    let before = spent(&c);
    let (b4, b5) = (key(4), key(5));
    let unit = c.st.seat_price_minor();
    let dust = c.st.params.dust_minor();
    // The row holds 100.00; this books an IOU beyond it.
    let big = 50_000;
    let at = |c: &mut Chain, n: u64, ev: Evidence, seller: Party, maturity: u64, signers: &[Key]| {
        let tx = Tx::CorridorMirror {
            partner: PEER.into(),
            n,
            evidence: ev,
            seller,
            maturity_epochs: maturity,
            rate_ppb: c.st.corridors[PEER].rate_ppb,
        };
        c.apply(tx, signers)
    };
    let mut refused = 0;
    let mut kind = |c: &mut Chain, what: &str, code: Code, f: &dyn Fn(&mut Chain, u64) -> Res<()>| {
        for i in 0..5u64 {
            let got = f(c, i);
            assert!(got.is_err(), "{what} #{i} is refused");
            if i == 0 {
                assert_eq!(got, Err(Error(code)), "{what}");
            }
            refused += 1;
        }
        assert_eq!(spent(c), before, "{what}: the row paid for nothing");
    };
    // Under the seat unit, a key with no row: co-signed by a member who pays.
    let newcomer = stranger_key(0);
    kind(&mut c, "a first payment under the seat unit", ET_COR_SEAT, &|c, i| {
        at(c, i + 1, sent(&peer, i + 1, &newcomer, unit - 1, 0), Party::Key(newcomer), MATURITY, &[newcomer, b4])
    });
    kind(&mut c, "an amount at dust", ET_CTR_BAD_AMOUNT, &|c, i| {
        at(c, i + 1, sent(&peer, i + 1, &b4, dust, 0), Party::Member(4), MATURITY, &[b4])
    });
    // The partner's figure is bounded in its own unit; at a rate above one the
    // sum here is past the ceiling.
    c.st.corridors.get_mut(&PEER.to_string()).unwrap().rate_ppb = 2 * RATE_ONE_PPB;
    kind(&mut c, "an amount past the ceiling", ET_CTR_BAD_AMOUNT, &|c, i| {
        at(c, i + 1, sent(&peer, i + 1, &b4, MAX_AMOUNT_MINOR / 2 + 10, 0), Party::Member(4), MATURITY, &[b4])
    });
    c.st.corridors.get_mut(&PEER.to_string()).unwrap().rate_ppb = RATE_ONE_PPB;
    kind(&mut c, "a term too short", ET_CTR_MATURITY_TOO_SHORT, &|c, i| {
        at(c, i + 1, sent(&peer, i + 1, &b4, big, 0), Party::Member(4), MATURITY - 1, &[b4])
    });
    kind(&mut c, "a term too long", ET_CTR_MATURITY_TOO_LONG, &|c, i| {
        at(c, i + 1, sent(&peer, i + 1, &b4, big, 0), Party::Member(4), MAX_HORIZON_EPOCHS + 1, &[b4])
    });
    // A key parked in a rotation is spoken for. Written by hand, so noted in
    // the claimed-keys index as `RotateRequest` notes it.
    let parked = far(0x77);
    c.st.members.get_mut(&3).unwrap().pending_rotation =
        Some(PendingRotation { new_keys: vec![parked], opened_epoch: c.st.epoch });
    c.st.claimed.note(parked, 3);
    kind(&mut c, "a key spoken for", ET_ADM_DUP_KEY, &|c, i| {
        at(c, i + 1, sent(&peer, i + 1, &parked, unit, 0), Party::Key(parked), MATURITY, &[parked, b4])
    });
    c.st.members.get_mut(&3).unwrap().pending_rotation = None;
    // A seller that has exited; a suspended seller the row cannot pay whole.
    c.st.members.get_mut(&5).unwrap().status = MemberStatus::Exited;
    kind(&mut c, "an exited seller", ET_MEM_NOT_ACTIVE, &|c, i| {
        at(c, i + 1, sent(&peer, i + 1, &b5, big, 0), Party::Member(5), MATURITY, &[b5, b4])
    });
    c.st.members.get_mut(&4).unwrap().status = MemberStatus::Suspended;
    // A suspended member is no payer: it pays its own mirror's charge or a
    // member co-signing does, and the row never does.
    kind(&mut c, "a suspended seller", ET_BOND_STATUS, &|c, i| {
        at(c, i + 1, sent(&peer, i + 1, &b4, big, 0), Party::Member(4), MATURITY, &[b4])
    });
    kind(&mut c, "a suspended seller beside a payer", ET_MEM_SUSPENDED_NO_ORIGINATION, &|c, i| {
        at(c, i + 1, sent(&peer, i + 1, &b4, big, 0), Party::Member(4), MATURITY, &[b4, key(3)])
    });
    assert_eq!(refused, 45);
    assert_eq!(c.st.corridors[PEER].next_mirror, 1, "only the first mirror was handled");
}

/// **A suspended seller is paid by the row for a mirror that books nothing.**
/// The gate keeps a suspended seller's mirror off the row's budget only where
/// the mirror books a remainder, because only a booked remainder can be an IOU
/// the seller may not be left (`ET_MEM_SUSPENDED_NO_ORIGINATION`) and the
/// row's cover, which decides that, is out of the gate's sight. A mirror the
/// row's own balance pays whole books nothing, so the row pays it and it
/// applies for the seller alone, as a Suspended member may be paid for what it
/// sells. The amount that does book a remainder stays the seller's to pay (a
/// suspended member is no payer: `ET_BOND_STATUS`) and spends nothing of the
/// row's.
///
/// Mutation that bites: set `VettedMirror.suspended` for every suspended
/// seller, whatever the remainder; the funded mirror is refused at the gate.
#[test]
fn a_suspended_seller_is_paid_whole_from_the_rows_balance() {
    let (mut c, peer, row) = world();
    c.back(0, 3, 1500.0);
    c.ok(mirror(0, sent(&peer, 0, &key(4), 100_000, 0), Party::Member(4)), &[key(4)]);
    c.ok(send(3, far(0xB1), 1000.0), &[key(3)]);
    c.ok(send(3, far(0xB2), 100.0), &[key(3)]);
    c.goto(1);
    let b4 = key(4);
    assert_eq!(c.st.members[&row].pos, 10_000, "the row holds 100.00");
    c.st.members.get_mut(&4).unwrap().status = MemberStatus::Suspended;
    let spent = |c: &Chain| {
        let r = &c.st.members[&row];
        (r.bond_free_used, r.bond_enc(), r.seat_slot, r.bond_denied_this_epoch)
    };
    let at = |c: &mut Chain, n: u64, amount: u64, signers: &[Key]| {
        let tx = Tx::CorridorMirror {
            partner: PEER.into(),
            n,
            evidence: sent(&peer, n, &b4, amount, 0),
            seller: Party::Member(4),
            maturity_epochs: MATURITY,
            rate_ppb: c.st.corridors[PEER].rate_ppb,
        };
        c.apply(tx, signers)
    };
    // Past the balance it books an IOU: the seller's to pay, and it cannot.
    let before = spent(&c);
    assert_eq!(at(&mut c, 1, 50_000, &[b4]), Err(Error(ET_BOND_STATUS)));
    assert_eq!(spent(&c), before, "the row paid for nothing");
    // Inside the balance it books nothing: the row pays and it applies.
    let held = c.st.members[&4].pos;
    assert_eq!(at(&mut c, 1, 5_000, &[b4]), Ok(()), "the row's balance pays a suspended seller whole");
    assert_eq!(c.st.members[&4].pos, held + 5_000);
    assert_eq!(c.st.members[&row].pos, 5_000);
    assert_eq!(c.st.corridors[PEER].next_mirror, 2);
}

// ------------------------------------------------------------------ audit --

/// The audit halts on a corridor row that holds a key, a seed or a guardian,
/// or whose registry disagrees with it, on both paths.
#[test]
fn the_audit_halts_on_a_corridor_row_that_is_not_one() {
    let (c, _, row) = world();
    audit(&c.st).expect("a corridor as the vote wrote it audits clean");

    type Corruption<'a> = Box<dyn Fn(&mut State) + 'a>;
    let corrupt: Vec<(&str, Corruption<'_>)> = vec![
        ("a key", Box::new(move |st| st.members.get_mut(&row).unwrap().keys.push([5u8; 32]))),
        (
            "a seed",
            Box::new(move |st| {
                st.seed_members.insert(row, 100);
            }),
        ),
        (
            "a guardian set",
            Box::new(move |st| {
                st.members.get_mut(&row).unwrap().guardian = Some(GuardianConfig {
                    guardians: [0u64, 1].into_iter().collect(),
                    threshold: 2,
                    veto_window_epochs: 30,
                });
            }),
        ),
        ("a consensus key", Box::new(move |st| st.members.get_mut(&row).unwrap().consensus_key = Some([6u8; 32]))),
        (
            "a status the corridor does not have",
            Box::new(move |st| st.members.get_mut(&row).unwrap().status = MemberStatus::Suspended),
        ),
        (
            "an open corridor on an exited row",
            Box::new(move |st| st.members.get_mut(&row).unwrap().status = MemberStatus::Exited),
        ),
        (
            "a row that is another's",
            Box::new(|st| st.members.get_mut(&row).unwrap().corridor = Some("edet-other".into())),
        ),
        ("a registry that names no member", Box::new(|st| st.corridors.get_mut(&PEER.to_string()).unwrap().row = 999)),
        (
            "a send past the next",
            Box::new(|st| {
                st.corridors.get_mut(&PEER.to_string()).unwrap().in_flight.insert(4, 0);
            }),
        ),
        (
            "an index naming a row that carries no send",
            Box::new(|st| {
                let corridor = st.corridors.get_mut(&PEER.to_string()).unwrap();
                corridor.next_send = 1;
                corridor.in_flight.insert(0, 0);
                corridor.waiting.entry(0).or_default().insert(0);
            }),
        ),
        (
            "a send in flight its sender's set does not name",
            Box::new(|st| {
                let corridor = st.corridors.get_mut(&PEER.to_string()).unwrap();
                corridor.next_send = 1;
                corridor.in_flight.insert(0, 0);
                if let Some(k) = st.contracts.get_mut(&0) {
                    k.send = Some(SendRecord {
                        row,
                        n: 0,
                        beneficiary: [1u8; 32],
                        amount_minor: 1,
                        day: 0,
                        status: SendStatus::Sent,
                        route: vec![],
                        forwarded_from: None,
                    });
                }
            }),
        ),
        (
            "a sender's set naming a number not in flight",
            Box::new(|st| {
                st.corridors
                    .get_mut(&PEER.to_string())
                    .unwrap()
                    .waiting
                    .entry(3)
                    .or_default()
                    .insert(7);
            }),
        ),
        (
            "a row carrying a send in flight the corridor does not index",
            Box::new(|st| {
                if let Some(k) = st.contracts.get_mut(&0) {
                    k.send = Some(SendRecord {
                        row,
                        n: 0,
                        beneficiary: [1u8; 32],
                        amount_minor: 1,
                        day: 0,
                        status: SendStatus::Sent,
                        route: vec![],
                        forwarded_from: None,
                    });
                }
            }),
        ),
        (
            "a run of mirrored numbers at the watermark",
            Box::new(|st| st.corridors.get_mut(&PEER.to_string()).unwrap().mirrored = vec![(0, 0, 0)]),
        ),
        (
            "runs of mirrored numbers that touch",
            Box::new(|st| {
                let corridor = st.corridors.get_mut(&PEER.to_string()).unwrap();
                corridor.next_mirror = 9;
                corridor.mirrored = vec![(0, 3, 0), (4, 6, 0)];
            }),
        ),
        (
            "a forward past the window",
            Box::new(|st| {
                st.corridors
                    .get_mut(&PEER.to_string())
                    .unwrap()
                    .forwards
                    .insert(W, Forward { row: 0, m: 0 });
            }),
        ),
        (
            "the watermark on a forward",
            Box::new(|st| {
                st.corridors
                    .get_mut(&PEER.to_string())
                    .unwrap()
                    .forwards
                    .insert(0, Forward { row: 0, m: 0 });
            }),
        ),
        (
            "a mirrored record past the window",
            Box::new(|st| {
                st.corridors
                    .get_mut(&PEER.to_string())
                    .unwrap()
                    .handled
                    .insert(W, Handled { epoch: 0 });
            }),
        ),
        (
            "the watermark on a mirrored number",
            Box::new(|st| {
                st.corridors
                    .get_mut(&PEER.to_string())
                    .unwrap()
                    .handled
                    .insert(0, Handled { epoch: 0 });
            }),
        ),
        (
            "the watermark on a refused number",
            Box::new(|st| {
                st.corridors.get_mut(&PEER.to_string()).unwrap().refused.insert(0);
            }),
        ),
        (
            "a refused number past the window",
            Box::new(|st| {
                st.corridors.get_mut(&PEER.to_string()).unwrap().refused.insert(W);
            }),
        ),
        (
            "a refused number below the watermark",
            Box::new(|st| {
                let corridor = st.corridors.get_mut(&PEER.to_string()).unwrap();
                corridor.next_mirror = 2;
                corridor.refused.insert(1);
            }),
        ),
        ("no run of entries", Box::new(|st| st.corridors.get_mut(&PEER.to_string()).unwrap().entered.clear())),
        (
            "a first run past the watermark",
            Box::new(|st| st.corridors.get_mut(&PEER.to_string()).unwrap().entered = vec![(1, 0)]),
        ),
        (
            "a run past the window",
            Box::new(|st| st.corridors.get_mut(&PEER.to_string()).unwrap().entered = vec![(0, 0), (W, 1)]),
        ),
        (
            "runs out of order",
            Box::new(|st| st.corridors.get_mut(&PEER.to_string()).unwrap().entered = vec![(0, 0), (5, 1), (3, 2)]),
        ),
        (
            "days out of order",
            Box::new(|st| st.corridors.get_mut(&PEER.to_string()).unwrap().entered = vec![(0, 5), (3, 1)]),
        ),
        ("a set out of order", Box::new(|st| st.corridors.get_mut(&PEER.to_string()).unwrap().partner_set.reverse())),
        (
            "a set with a key twice",
            Box::new(|st| {
                let corridor = st.corridors.get_mut(&PEER.to_string()).unwrap();
                let first = corridor.partner_set[0];
                corridor.partner_set.insert(0, first);
            }),
        ),
        ("a set with no power", Box::new(|st| st.corridors.get_mut(&PEER.to_string()).unwrap().partner_set.clear())),
        ("a rate of nothing", Box::new(|st| st.corridors.get_mut(&PEER.to_string()).unwrap().rate_ppb = 0)),
        ("a partner unit of nothing", Box::new(|st| st.corridors.get_mut(&PEER.to_string()).unwrap().partner_unit = 0)),
        (
            "a member that is a corridor for nobody",
            Box::new(|st| st.members.get_mut(&3).unwrap().corridor = Some(PEER.into())),
        ),
    ];
    for (what, corrupt) in corrupt {
        let mut st = c.st.clone();
        corrupt(&mut st);
        assert!(audit(&st).is_err(), "the audit lets through {what}");
    }

    // The delta path, behind a warm cache, sees a row written to claim a
    // corridor that is not its own, a key on a corridor row, and a corridor
    // written with its watermark on a mark.
    let mut st = c.st.clone();
    let mut cache = AuditCache::default();
    audit_with_cache(&mut st, &mut cache).expect("clean");
    st.members.get_mut(&3).unwrap().corridor = Some(PEER.into());
    assert!(audit_with_cache(&mut st, &mut cache).is_err(), "the delta audit lets through a stray corridor tag");
    let mut st = c.st.clone();
    let mut cache = AuditCache::default();
    audit_with_cache(&mut st, &mut cache).expect("clean");
    st.members.get_mut(&row).unwrap().keys.push([5u8; 32]);
    assert!(audit_with_cache(&mut st, &mut cache).is_err(), "the delta audit lets through a key on a corridor row");
    let mut st = c.st.clone();
    let mut cache = AuditCache::default();
    audit_with_cache(&mut st, &mut cache).expect("clean");
    st.corridors.get_mut(&PEER.to_string()).unwrap().refused.insert(0);
    assert!(audit_with_cache(&mut st, &mut cache).is_err(), "the delta audit lets through a corridor written wrong");
}

// ------------------------------------------------------------------ sweep --

/// The sweep never retires a corridor row; a send leaves flight the moment it
/// is settled or lost and its record stays on its contract row as the row is
/// kept; a mirrored run below the watermark is dropped two retentions after
/// the mirror; and the numbers keep running.
#[test]
fn the_sweep_keeps_the_row_and_the_records_leave_flight_as_they_settle() {
    let (mut c, peer, row) = world();
    let (b4, retention) = (key(4), edet_kernel::constants::CLOSED_RETENTION_EPOCHS);
    // Send 0 is refunded; send 1, by a member paying from a balance the
    // partner's mirror gave it, stays in flight.
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    c.ok(mirror(0, sent(&peer, 0, &b4, 6_000, 0), Party::Member(4)), &[b4]);
    c.ok(send(4, far(0xB2), 60.0), &[b4]);
    c.ok(settle(0, handled(&peer, 0, "refused")), &[]);
    let (settled_at, mirrored_at) = (c.st.epoch, c.st.epoch);
    assert_eq!(c.st.corridors[PEER].in_flight.keys().copied().collect::<Vec<_>>(), vec![1], "0 left flight");
    assert_eq!(record(&c, 0).status, SendStatus::Refunded, "on its row");
    c.goto(10);
    c.ok(refuse(1, sent(&peer, 1, &b4, 1_000, 0)), &[]);
    assert_eq!((c.st.corridors[PEER].next_send, c.st.corridors[PEER].next_mirror), (2, 2));
    assert_eq!(c.st.corridors[PEER].mirrored, vec![(0, 0, mirrored_at)], "the mirrored record, a run");

    // The send nobody settled is lost the day a retention of days has passed
    // since it was made, and leaves flight.
    c.goto(settled_at + retention);
    let corridor = &c.st.corridors[PEER];
    assert!(corridor.in_flight.is_empty() && corridor.waiting.is_empty());
    assert_eq!(record(&c, 1).status, SendStatus::Lost);
    assert!(mirrored_below(corridor, 0), "a mirrored record outlives the retention");
    // Two retentions after the mirror, the run is gone and the numbers keep
    // running.
    c.goto(mirrored_at + 2 * retention + 1);
    let corridor = &c.st.corridors[PEER];
    assert!(corridor.mirrored.is_empty(), "a mirrored run is dropped two retentions after");
    assert_eq!(handling_of(corridor, 0), WireMirrorStatus::Refused, "and reads refused");
    assert_eq!((corridor.next_send, corridor.next_mirror), (2, 2), "the numbers are watermarks, not counts");
    // The row is empty, joined long ago and named by nothing, and stays.
    assert!(c.st.members.contains_key(&row), "the sweep never retires a corridor row");
    // A pruned number is a number that was handled: it is never taken again.
    read_again(&mut c, &peer);
    c.err(refuse(0, sent(&peer, 0, &b4, 1_000, 0)), &[], ET_COR_ORDER);
    c.err(settle(0, handled(&peer, 0, "refused")), &[], ET_COR_ORDER);
    c.err(settle(1, handled(&peer, 1, "refused")), &[], ET_COR_ORDER);
    audit(&c.st).expect("clean");
}

#[test]
fn an_idle_corridor_row_survives_every_retention() {
    let (mut c, _, row) = world();
    c.goto(edet_kernel::constants::ROW_RETENTION_EPOCHS * 3);
    assert!(c.st.members.contains_key(&row));
    audit(&c.st).unwrap();
}

// ------------------------------------- pooled heights, the unit, the rate --

/// The unit a partner serves at `UNIT_PATH`.
fn unit_body(chain: &str, v_base_minor: u64) -> Value {
    json!({ "chain_id": chain, "v_base_minor": v_base_minor, "something_the_state_ignores": true })
}

fn unit_update(ev: Evidence) -> Tx {
    Tx::CorridorPartnerUnit { partner: PEER.into(), evidence: ev }
}

fn rate_vote(rate_ppb: u64) -> ProposalKind {
    ProposalKind::CorridorRate { partner_chain_id: PEER.into(), rate_ppb }
}

/// What the corridor row owes `creditor`, summed over its rows.
fn row_owes(c: &Chain, row: MemberId, creditor: MemberId) -> u64 {
    c.st.contracts
        .values()
        .filter(|k| k.debtor == row && k.creditor == creditor)
        .map(|k| k.outstanding)
        .sum()
}

/// **Attestations at different partner heights pool**: the body is one byte
/// string for all of them, each signature is checked at the height it names,
/// and the height the evidence stands for is the smallest counted.
///
/// Mutations that bite: verify every signature at one height; take the
/// largest height, or the first.
#[test]
fn attestations_at_three_heights_pool_and_the_smallest_counted_is_the_height() {
    use edet_state::corridor::height_min;
    let peer = Peer::new(3, 40);
    let set = peer.set();
    let body = json!({ "x": 1 });
    let bytes = serde_json::to_vec(&body).unwrap();
    let mixed = peer.attest_at(&[(0, 120), (1, 105), (2, 130)], PEER, "/p", &body);
    assert_eq!(verify_evidence(PEER, &set, "/p", &mixed), Ok((bytes.as_slice(), 105)));
    assert_eq!(height_min(&mixed), Some(105));
    // Two of three clear the third: the smallest of those two.
    let two = peer.attest_at(&[(2, 130), (0, 120)], PEER, "/p", &body);
    assert_eq!(verify_evidence(PEER, &set, "/p", &two).map(|(_, h)| h), Ok(120));
    // Each signature holds at its own height and no other.
    let mut moved = mixed.clone();
    moved.attestations[1].1 = 120;
    assert_eq!(verify_evidence(PEER, &set, "/p", &moved), Err(Error(ET_COR_EVIDENCE)));
    // One body for all: an attestation of other bytes spoils the evidence.
    let mut other = mixed.clone();
    other.attestations[2] = peer.attest_at(&[(2, 130)], PEER, "/p", &json!({ "x": 2 })).attestations[0];
    assert_eq!(verify_evidence(PEER, &set, "/p", &other), Err(Error(ET_COR_EVIDENCE)));

    // A mirror applies on evidence pooled across heights.
    let (mut c, peer, _) = world();
    let b3 = key(3);
    let body = send_body(0, &b3, 1_000, 0, "sent");
    c.ok(
        mirror(0, peer.attest_at(&[(0, 101), (1, 140), (2, 99)], PEER, &send_path(0), &body), Party::Member(3)),
        &[b3],
    );
    assert_eq!(c.st.corridors[PEER].next_mirror, 1);
}

/// **A set update reads the smallest attested height**: one attestation at the
/// recorded height or below refuses it whatever the others say, and the
/// height recorded is the smallest, not the latest.
///
/// Mutation that bites: compare, or record, the largest height.
#[test]
fn a_set_update_reads_the_smallest_attested_height() {
    let (mut c, peer, _) = world();
    let next = rotated(&peer, 2, &Peer::new(2, 120), 2);
    let body = network_body(PEER, &next.set());
    // The recorded height is the opening's, 10.
    let stale = update(peer.attest_at(&[(0, 50), (1, 10), (2, 60)], PEER, VALIDATORS, &body));
    assert_eq!(screen_crank(&c.st, &stale), Err(Error(ET_COR_SET)), "screened before a signature is read");
    c.err(stale, &[], ET_COR_SET);
    c.ok(update(peer.attest_at(&[(0, 50), (1, 11), (2, 60)], PEER, VALIDATORS, &body)), &[]);
    let corridor = &c.st.corridors[PEER];
    assert_eq!((corridor.partner_set.clone(), corridor.partner_height), (next.set(), 11));
}

/// **A mirror pays the partner's amount at the corridor's rate**, floored to a
/// minor unit, and a first payment to a new key is held to the seat unit on
/// what it pays here.
///
/// Mutations that bite: copy the partner's amount; ask the seat unit of it.
#[test]
fn a_mirror_pays_the_partners_amount_at_the_rate() {
    let (mut c, peer, row) = world();
    c.st.params.gov_cooldown_epochs = 5;
    let b4 = key(4);
    // The row earns the reach a first payment to a new key is seated on.
    c.back(0, 3, 1500.0);
    c.ok(mirror(0, sent(&peer, 0, &b4, 100_000, 0), Party::Member(4)), &[b4]);
    c.ok(send(3, far(0xB1), 1000.0), &[key(3)]);
    vote(&mut c, rate_vote(1_500_000_000)).expect("a step within two");
    assert_eq!(c.st.corridors[PEER].rate_ppb, 1_500_000_000);
    let before = row_owes(&c, row, 4);
    c.ok(mirror_at(1, sent(&peer, 1, &b4, 1_001, 0), Party::Member(4), 1_500_000_000), &[b4]);
    assert_eq!(row_owes(&c, row, 4) - before, 1_501, "floor(1,001 × 1.5)");
    // Past the cooldown, half of it: three quarters of one to one. The seat
    // unit in the partner's units pays three quarters of the unit here.
    let at = c.st.epoch;
    c.goto(at + 6);
    vote(&mut c, rate_vote(750_000_000)).expect("a step within two");
    let (newcomer, unit) = (stranger_key(0), c.st.seat_price_minor());
    let quarter = mirror_at(2, sent(&peer, 2, &newcomer, unit, 0), Party::Key(newcomer), 750_000_000);
    c.err(quarter, &[newcomer, b4], ET_COR_SEAT);
    assert!(edet_state::corridor::cannot_mirror(&c.st, PEER, &newcomer, unit), "and it is refused at once");
    let enough = (unit * 4).div_ceil(3);
    assert!(!edet_state::corridor::cannot_mirror(&c.st, PEER, &newcomer, enough), "the unit here waits");
}

/// **The seller signs the rate, and a mirror at another rate is refused**
/// (`ET-COR-014`): a discharge is authorised by the party who loses, so a rate
/// vote enacted between the seller's signature and the block cannot change
/// what the mirror pays. Refused before any write, at dispatch whoever pays:
/// the corridor row's budget is not spent on it and the seller who signed it
/// bears it, as for any mirror that cannot apply. Signed again at the rate in
/// force, it applies and is paid at it.
///
/// Mutation that bites: drop the comparison in `corridor::vet_mirror`.
#[test]
fn a_mirror_at_another_rate_than_the_seller_signed_is_refused() {
    let (mut c, peer, row) = world();
    c.st.params.gov_cooldown_epochs = 5;
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    let b4 = key(4);
    // The seller signs at one to one; a step to one and a half lands first.
    let signed = mirror(0, sent(&peer, 0, &b4, 1_001, 0), Party::Member(4));
    vote(&mut c, rate_vote(1_500_000_000)).expect("a step within two");
    assert_eq!(c.st.corridors[PEER].rate_ppb, 1_500_000_000);
    let corridor = c.st.corridors[PEER].clone();
    c.err(signed, &[b4], ET_COR_RATE);
    // A rate above the one in force is no better.
    c.err(mirror_at(0, sent(&peer, 0, &b4, 1_001, 0), Party::Member(4), 2 * RATE_ONE_PPB), &[b4], ET_COR_RATE);
    assert_eq!(c.st.corridors[PEER], corridor, "nothing written: no number, no record, no head");
    assert_eq!(row_owes(&c, row, 4), 0, "and nothing paid");
    let r = &c.st.members[&row];
    assert_eq!((r.bond_free_used, r.bond_enc()), (0, 0), "the row paid for neither");
    assert!(c.st.members[&4].bond_free_used >= 1 || c.st.members[&4].bond_enc() > 0, "the signer bore them");
    // What the row pays, from what it holds and then as a debt.
    let paid = |c: &Chain| row_owes(c, row, 4) as i128 - c.st.members[&row].pos as i128;
    let before = paid(&c);
    c.ok(mirror_at(0, sent(&peer, 0, &b4, 1_001, 0), Party::Member(4), 1_500_000_000), &[b4]);
    assert_eq!(paid(&c) - before, 1_501, "floor(1,001 × 1.5), the rate it signed");
}

/// **The rate is a dial at the ordinary bar**: more than half of the seed carries it,
/// within a factor of two of the rate in force at the proposal and at the
/// enacting assent, inside its range, once a cooldown per corridor, on an
/// open corridor only.
///
/// Mutations that bite: put the kind in the two-thirds class; drop the step
/// at either door, the range, or the cooldown; enact on a closed corridor.
#[test]
fn the_rate_is_a_dial_at_a_half_within_two_cooled_and_on_an_open_corridor() {
    let mut c = Chain::founded(4, 0);
    c.st.params.gov_cooldown_epochs = 5;
    let peer = Peer::new(3, 40);
    vote(
        &mut c,
        ProposalKind::OpenCorridor {
            partner_chain_id: PEER.into(),
            partner_set: peer.set(),
            partner_height: 10,
            partner_unit: UNIT,
            forwarding: false,
        },
    )
    .expect("three of four open it");
    let propose = |c: &mut Chain, rate| c.apply(Tx::Propose { author: 0, kind: rate_vote(rate) }, &[key(0)]);
    assert_eq!(propose(&mut c, 0), Err(Error(ET_GOV_OUT_OF_RANGE)));
    assert_eq!(propose(&mut c, edet_state::corridor::MAX_RATE_PPB + 1), Err(Error(ET_GOV_OUT_OF_RANGE)));
    assert_eq!(propose(&mut c, 2 * RATE_ONE_PPB + 1), Err(Error(ET_GOV_DIAL_STEP)));
    assert_eq!(propose(&mut c, RATE_ONE_PPB / 2 - 1), Err(Error(ET_GOV_DIAL_STEP)));
    assert!(edet_state::apply::adoption_threshold(&c.st, 0, &rate_vote(2 * RATE_ONE_PPB)) < 0.6);

    let up = c.st.next_proposal;
    propose(&mut c, 2 * RATE_ONE_PPB).unwrap();
    let down = c.st.next_proposal;
    propose(&mut c, RATE_ONE_PPB / 2).unwrap();
    c.ok(Tx::Assent { member: 0, proposal: up }, &[key(0)]);
    assert!(!c.st.proposals[&up].enacted, "a quarter of the seed does not move it");
    c.ok(Tx::Assent { member: 1, proposal: up }, &[key(1)]);
    assert!(!c.st.proposals[&up].enacted, "half the seed is a tie, and a tie fails");
    c.ok(Tx::Assent { member: 2, proposal: up }, &[key(2)]);
    assert!(c.st.proposals[&up].enacted, "more than half the seed moves it");
    let corridor = &c.st.corridors[PEER];
    assert_eq!((corridor.rate_ppb, corridor.rate_cooldown_until), (2 * RATE_ONE_PPB, c.st.epoch + 5));
    // The other vote, carried inside the cooldown: refused, the assent unrecorded.
    c.ok(Tx::Assent { member: 0, proposal: down }, &[key(0)]);
    c.ok(Tx::Assent { member: 1, proposal: down }, &[key(1)]);
    c.err(Tx::Assent { member: 2, proposal: down }, &[key(2)], ET_GOV_COOLDOWN);
    assert!(!c.st.proposals[&down].assents.contains(&2));
    // Past it, the step is asked of the rate now in force, and a quarter of it
    // is two steps.
    let at = c.st.epoch;
    c.goto(at + 5);
    c.err(Tx::Assent { member: 2, proposal: down }, &[key(2)], ET_GOV_DIAL_STEP);
    assert_eq!(c.st.corridors[PEER].rate_ppb, 2 * RATE_ONE_PPB);

    // A closed corridor takes no rate vote, and an open one enacts nothing.
    let open_vote = c.st.next_proposal;
    propose(&mut c, 3 * RATE_ONE_PPB).unwrap();
    vote(&mut c, ProposalKind::CloseCorridor { partner_chain_id: PEER.into() }).unwrap();
    assert_eq!(propose(&mut c, 3 * RATE_ONE_PPB), Err(Error(ET_COR_NOT_OPEN)));
    c.ok(Tx::Assent { member: 0, proposal: open_vote }, &[key(0)]);
    c.ok(Tx::Assent { member: 1, proposal: open_vote }, &[key(1)]);
    c.err(Tx::Assent { member: 2, proposal: open_vote }, &[key(2)], ET_COR_NOT_OPEN);
    assert_eq!(c.st.corridors[PEER].rate_ppb, 2 * RATE_ONE_PPB);
}

/// **The partner's unit is followed at two thirds, newer, changed and inside
/// the band**, and the rate divided by the partner's factor, so a mirror pays
/// the same in real terms; anything else is refused and changes nothing.
///
/// Mutations that bite: multiply the rate; drop the height, the change, the
/// band or the rate check; ask a third.
#[test]
fn a_partner_unit_update_at_two_thirds_newer_changed_and_in_band_divides_the_rate() {
    let (mut c, peer, row) = world();
    let at = |who: &[(usize, u64)], body: &Value| peer.attest_at(who, PEER, UNIT_PATH, body);
    let all = |h: u64| [(0, h), (1, h), (2, h)];
    let moved = unit_body(PEER, UNIT * 3 / 2);
    // Two of three is a half and a third is not enough: the unit is counted
    // against the set every later piece of evidence is counted against.
    c.err(unit_update(at(&[(0, 50)], &moved)), &[], ET_COR_EVIDENCE);
    c.err(unit_update(at(&[(0, 50), (1, 50)], &moved)), &[], ET_COR_EVIDENCE);
    c.err(unit_update(peer.attest_at(&all(50), PEER, VALIDATORS, &moved)), &[], ET_COR_EVIDENCE);
    c.err(unit_update(at(&all(50), &unit_body("edet-other", UNIT * 3 / 2))), &[], ET_COR_CLAIM);
    // Not newer than the height the unit was read at, the opening's 10, by its
    // smallest attestation.
    let stale = unit_update(at(&[(0, 10), (1, 50), (2, 50)], &moved));
    assert_eq!(screen_crank(&c.st, &stale), Err(Error(ET_COR_UNIT)), "screened before a signature is read");
    c.err(stale, &[], ET_COR_UNIT);
    // The unit recorded, a unit of nothing, a rate it would floor to nothing.
    c.err(unit_update(at(&all(50), &unit_body(PEER, UNIT))), &[], ET_COR_UNIT);
    c.err(unit_update(at(&all(50), &unit_body(PEER, 0))), &[], ET_COR_UNIT);
    c.err(unit_update(at(&all(50), &unit_body(PEER, u64::MAX))), &[], ET_COR_UNIT);
    let corridor = &c.st.corridors[PEER];
    assert_eq!((corridor.rate_ppb, corridor.partner_unit, corridor.unit_height), (RATE_ONE_PPB, UNIT, 10));

    let followed = unit_update(at(&[(0, 60), (1, 55), (2, 70)], &moved));
    assert!(edet_state::bond::is_permissionless(&followed));
    assert_eq!(edet_state::bond::bond_multiple(&c.st, &followed), 0.0);
    assert_eq!(screen_crank(&c.st, &followed), Ok(true));
    c.ok(followed.clone(), &[]);
    let corridor = &c.st.corridors[PEER];
    assert_eq!((corridor.rate_ppb, corridor.partner_unit, corridor.unit_height), (666_666_666, 150_000, 55));
    // The same again: the height and the unit it must move past are its own.
    c.err(followed, &[], ET_COR_UNIT);
    // A thousand of the partner's minor units before its re-denomination are
    // fifteen hundred after, and pay what they did, to the floor.
    let b4 = key(4);
    c.ok(mirror_at(0, sent(&peer, 0, &b4, 1_500, 0), Party::Member(4), 666_666_666), &[b4]);
    assert_eq!(row_owes(&c, row, 4), 999);
    // A closed corridor follows nothing.
    vote(&mut c, ProposalKind::CloseCorridor { partner_chain_id: PEER.into() }).unwrap();
    c.err(unit_update(at(&all(90), &unit_body(PEER, UNIT))), &[], ET_COR_NOT_OPEN);
}

/// **A unit step is bounded by the re-denomination band**: the factor the
/// partner's unit moved by, `to / from`, within `REDENOM_BAND_LO..=HI` as a
/// re-denomination's own is (`ET-GOV-006` there). A unit a third served as one
/// minor unit, or one a full quorum attested outside the band, leaves the rate
/// as it was. The figures are floored minor units, so the edges hold to the
/// minor unit with one unit of slack on `to` (`unit_step_holds`).
///
/// Mutations that bite: ask a third; drop the band; widen either edge by a
/// further minor unit; drop the slack.
#[test]
fn a_partner_unit_moves_at_two_thirds_and_inside_the_band_only() {
    let (mut c, peer, _) = world();
    let at = |who: &[(usize, u64)], body: &Value| peer.attest_at(who, PEER, UNIT_PATH, body);
    let all = |h: u64| [(0, h), (1, h), (2, h)];
    let unchanged = |c: &Chain| {
        let corridor = &c.st.corridors[PEER];
        assert_eq!((corridor.rate_ppb, corridor.partner_unit, corridor.unit_height), (RATE_ONE_PPB, UNIT, 10));
    };
    // A third serves a unit of one minor unit: the rate would be 10^14 billionths.
    let one = unit_body(PEER, 1);
    c.err(unit_update(at(&[(0, 50), (1, 50)], &one)), &[], ET_COR_EVIDENCE);
    unchanged(&c);
    // Two thirds attest it: outside the band, refused.
    c.err(unit_update(at(&all(50), &one)), &[], ET_COR_UNIT);
    unchanged(&c);
    // Both ways, a factor of two and a half, and of three.
    c.err(unit_update(at(&all(50), &unit_body(PEER, UNIT * 5 / 2))), &[], ET_COR_UNIT);
    c.err(unit_update(at(&all(50), &unit_body(PEER, UNIT / 3))), &[], ET_COR_UNIT);
    unchanged(&c);
    // The edges to the minor unit, with the flooring's slack: 0.6065306597...
    // and 1.6487212707... of 100000 are 60653.07 and 164872.13, and a unit of
    // 60653 or 164873 is what a re-denomination just inside either floors to.
    c.err(unit_update(at(&all(50), &unit_body(PEER, 60_652))), &[], ET_COR_UNIT);
    c.err(unit_update(at(&all(50), &unit_body(PEER, 164_874))), &[], ET_COR_UNIT);
    unchanged(&c);
    c.ok(unit_update(at(&all(51), &unit_body(PEER, 60_653))), &[]);
    assert_eq!(c.st.corridors[PEER].partner_unit, 60_653);
    // The step is asked of the unit now recorded, not of the opening's.
    c.err(unit_update(at(&all(52), &unit_body(PEER, 164_873))), &[], ET_COR_UNIT);
    c.ok(unit_update(at(&all(53), &unit_body(PEER, 60_653 * 1_648 / 1_000))), &[]);
}

/// **A re-denomination the partner's ledger accepts is a step the follower
/// takes**: the partner records `State::to_minor` of its `v_base` before and
/// after, each floored, and the band is asked of those two figures. Over many
/// recorded units and factors just inside either edge (and the edges' own
/// doubles), the step holds; a factor one part in a thousand outside does not,
/// where the recorded unit is large enough to tell.
///
/// Mutation that bites: ask the band of `to / from` alone; the lower edge
/// refuses `1000.00` re-denominated by `6065307 / 10^7`.
#[test]
fn a_re_denomination_the_partner_accepts_is_a_step_the_follower_takes() {
    use edet_kernel::constants::{REDENOM_BAND_HI, REDENOM_BAND_LO};
    // The reproduction: 1000.00 by 0.6065307 is 100000 minor units to 60653.
    let (from, to) = (State::to_minor(1000.0), State::to_minor(1000.0 * 0.6065307));
    assert_eq!((from, to), (100_000, 60_653));
    assert!(unit_step_holds(from, to));
    let mut checked = 0;
    for v in [1.0, 1.37, 7.77, 13.0, 99.99, 100.0, 1000.0, 1234.5678, 50_000.123, 987_654.321] {
        for pi in [REDENOM_BAND_LO, REDENOM_BAND_LO + 1e-7, 0.75, 1.0, 1.3, REDENOM_BAND_HI - 1e-7, REDENOM_BAND_HI] {
            let (from, to) = (State::to_minor(v), State::to_minor(v * pi));
            assert!(unit_step_holds(from, to), "{v} x {pi}: {from} -> {to}");
            checked += 1;
        }
        let from = State::to_minor(v);
        if from >= 1_000 {
            for pi in [REDENOM_BAND_LO * 0.999, REDENOM_BAND_HI * 1.001] {
                let to = State::to_minor(v * pi);
                assert!(!unit_step_holds(from, to), "{v} x {pi}: {from} -> {to}");
            }
        }
    }
    assert_eq!(checked, 70);
}

/// **A vote carries the partner's unit**: under one minor unit it is refused
/// at the opening and at the repointing (`ET-COR-008`); a repointing that
/// reads a moved unit divides the rate as a unit update would and re-anchors
/// the height the unit was read at, which the next unit update must pass.
#[test]
fn a_vote_carries_the_partners_unit_and_a_repoint_that_moves_it_divides_the_rate() {
    let (mut c, peer, _) = world();
    let propose = |c: &mut Chain, kind| c.apply(Tx::Propose { author: 0, kind }, &[key(0)]);
    let open = ProposalKind::OpenCorridor {
        partner_chain_id: "edet-other".into(),
        partner_set: peer.set(),
        partner_height: 1,
        partner_unit: 0,
        forwarding: false,
    };
    assert_eq!(propose(&mut c, open), Err(Error(ET_COR_OPEN)));
    let repoint = |unit| ProposalKind::RepointCorridor {
        partner_chain_id: PEER.into(),
        new_chain_id: PEER.into(),
        partner_set: peer.set(),
        partner_height: 40,
        partner_unit: unit,
        forwarding: false,
    };
    assert_eq!(propose(&mut c, repoint(0)), Err(Error(ET_COR_OPEN)));
    vote(&mut c, repoint(125_000)).expect("a repointing re-anchors the unit");
    let corridor = &c.st.corridors[PEER];
    assert_eq!(
        (corridor.rate_ppb, corridor.partner_unit, corridor.unit_height, corridor.partner_height),
        (RATE_ONE_PPB * 4 / 5, 125_000, 40, 40)
    );
    let back = unit_body(PEER, UNIT);
    c.err(unit_update(peer.attest_at(&[(0, 40), (1, 40), (2, 40)], PEER, UNIT_PATH, &back)), &[], ET_COR_UNIT);
    c.ok(unit_update(peer.attest_at(&[(0, 41), (1, 41), (2, 41)], PEER, UNIT_PATH, &back)), &[]);
    assert_eq!(c.st.corridors[PEER].rate_ppb, RATE_ONE_PPB);
}

/// **Our re-denomination scales the rate**, our minor units per one of the
/// partner's moving with our unit, and the rate of every open vote with it,
/// the partner's unit and its height kept; it is refused at both doors where
/// an open corridor's rate would floor to nothing.
///
/// Mutations that bite: leave the rate, or an open vote's rate, unscaled;
/// drop `rates_survive` at either door.
#[test]
fn our_re_denomination_scales_the_rate_and_the_open_rate_votes_and_refuses_a_rate_floored_to_nothing() {
    let (mut c, peer, row) = world();
    let open_vote = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: rate_vote(1_500_000_000) }, &[key(0)]);
    vote(&mut c, ProposalKind::Redenominate { num: 3, den: 2 }).expect("a factor inside the band");
    let corridor = &c.st.corridors[PEER];
    assert_eq!((corridor.rate_ppb, corridor.partner_unit, corridor.unit_height), (1_500_000_000, UNIT, 10));
    match &c.st.proposals[&open_vote].kind {
        ProposalKind::CorridorRate { rate_ppb, .. } => assert_eq!(*rate_ppb, 2_250_000_000, "in the unit in force"),
        other => panic!("{other:?}"),
    }
    let b4 = key(4);
    c.ok(mirror_at(0, sent(&peer, 0, &b4, 1_000, 0), Party::Member(4), 1_500_000_000), &[b4]);
    assert_eq!(row_owes(&c, row, 4), 1_500, "a thousand of the partner's pay what they did, in the new unit");

    // A rate of one billionth floors to nothing under two thirds: refused at
    // the proposal, and at the enacting assent where it fell after it.
    let (mut c, _, _) = world();
    let shrink = ProposalKind::Redenominate { num: 2, den: 3 };
    c.st.corridors.get_mut(&PEER.to_string()).unwrap().rate_ppb = 1;
    c.err(Tx::Propose { author: 0, kind: shrink.clone() }, &[key(0)], ET_GOV_BAND);
    c.st.corridors.get_mut(&PEER.to_string()).unwrap().rate_ppb = RATE_ONE_PPB;
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: shrink }, &[key(0)]);
    c.st.corridors.get_mut(&PEER.to_string()).unwrap().rate_ppb = 1;
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    c.err(Tx::Assent { member: 1, proposal: pid }, &[key(1)], ET_GOV_BAND);
    assert_eq!(c.st.corridors[PEER].rate_ppb, 1, "nothing was re-denominated");
}

// ------------------------------------------------- the late settle, the close --

/// **A send nobody settles within a retention of calendar days is lost to
/// its sender**: the row keeps what it was paid, the sender is refunded
/// nothing, and a settlement after it is refused whatever the partner says.
/// Calendar days, the clock the partner shares: days the chain did not run
/// count.
///
/// Mutations that bite: drop `sweep_lost`; count ledger epochs instead of
/// calendar days.
#[test]
fn a_send_unsettled_a_retention_of_calendar_days_is_lost_and_a_settle_of_it_is_refused() {
    use edet_kernel::constants::CLOSED_RETENTION_EPOCHS as RETENTION;
    let (mut c, peer, row) = world();
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    let (day, debt, held) = (record(&c, 0).day, c.st.members[&3].debt_out, c.st.members[&row].pos);
    // Ten days the chain did not run.
    c.goto(day + 5);
    c.outage(10);
    let paused = c.st.paused_days();
    assert_eq!(paused, 10);
    c.goto(day + RETENTION - paused - 1);
    assert_eq!(record(&c, 0).status, SendStatus::Sent, "a day short of the retention");
    c.goto(day + RETENTION - paused);
    assert_eq!(record(&c, 0).status, SendStatus::Lost, "lost a retention of days after it was made");
    assert!(c.st.corridors[PEER].in_flight.is_empty(), "and out of flight");
    assert_eq!(c.st.members[&row].pos, held, "the row keeps what it was paid");
    assert_eq!(c.st.members[&3].debt_out, debt, "and the sender is refunded nothing");
    read_again(&mut c, &peer);
    c.err(settle(0, handled(&peer, 0, "refused")), &[], ET_COR_ORDER);
    c.err(settle(0, handled(&peer, 0, "mirrored")), &[], ET_COR_ORDER);
    audit(&c.st).expect("a lost send on an open corridor audits clean");
}

/// **A mirrored record lives two retentions**, longer than the partner keeps
/// the send in flight before it is lost there, so a partner that settles as
/// late as it may still reads `mirrored` and never refunds a payment made.
///
/// Mutation that bites: prune it a retention after.
#[test]
fn a_mirrored_record_lives_two_retentions() {
    use edet_kernel::constants::CLOSED_RETENTION_EPOCHS as RETENTION;
    let (mut c, peer, _) = world();
    let b4 = key(4);
    c.ok(mirror(0, sent(&peer, 0, &b4, 1_000, 0), Party::Member(4)), &[b4]);
    let at = c.st.epoch;
    assert_eq!(c.st.corridors[PEER].mirrored, vec![(0, 0, at)], "below the watermark at once, a run of one");
    c.goto(at + RETENTION + 1);
    assert!(mirrored_below(&c.st.corridors[PEER], 0), "a retention after, the record stands");
    c.goto(at + 2 * RETENTION);
    assert!(mirrored_below(&c.st.corridors[PEER], 0), "and two retentions after");
    c.goto(at + 2 * RETENTION + 1);
    assert!(!mirrored_below(&c.st.corridors[PEER], 0), "and is dropped the day after");
}

/// **The close vote settles the loss when it is taken**: every live debt the
/// row owes falls due at the close, so the next boundary marks it a default,
/// the part the community covered substituted onto the seed member whose
/// arcs carried it and the rest its creditor's IOU, in default.
///
/// Mutation that bites: leave the dates where they were.
#[test]
fn a_close_expires_the_rows_live_debts_at_the_next_boundary() {
    let (mut c, peer, row) = world();
    let b4 = key(4);
    c.ok(mirror(0, sent(&peer, 0, &b4, 5_000, 0), Party::Member(4)), &[b4]);
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    c.ok(mirror(1, sent(&peer, 1, &b4, 14_000, 0), Party::Member(4)), &[b4]);
    let owed: Vec<ContractId> =
        c.st.contracts
            .values()
            .filter(|k| k.debtor == row && k.status == ContractStatus::Active)
            .map(|k| k.id)
            .collect();
    assert!(owed.iter().any(|id| c.st.contracts[id].community_part() > 0), "a covered debt");
    assert!(owed.iter().any(|id| c.st.contracts[id].uncovered > 0), "and an IOU");
    assert!(owed.iter().all(|id| c.st.contracts[id].maturity_epoch > c.st.epoch), "neither due yet");

    vote(&mut c, ProposalKind::CloseCorridor { partner_chain_id: PEER.into() }).expect("a debt does not refuse");
    let closed_at = c.st.epoch;
    assert!(owed.iter().all(|id| c.st.contracts[id].maturity_epoch == closed_at), "both due at the close");
    c.goto(closed_at + 1);
    let expired: Vec<_> =
        c.st.contracts
            .values()
            .filter(|k| k.debtor == row && k.status == ContractStatus::Expired)
            .map(|k| (k.creditor, k.outstanding))
            .collect();
    assert!(expired.contains(&(0, 5_000)), "seed member 0 carries what the community covered: {expired:?}");
    assert!(expired.contains(&(4, 4_000)), "and the seller keeps what no one covered: {expired:?}");
    audit(&c.st).expect("the defaults audit clean");
}

// ------------------------------------------------------------ the envelope --

/// Who must sign each corridor transition, as the node's ingress asks it.
#[test]
fn the_corridor_transitions_name_who_signs_them() {
    let (c, peer, _) = world();
    let b3 = key(3);
    let ev = || sent(&peer, 0, &b3, 100, 0);
    let st = &c.st;
    assert!(edet_state::authorises(st, &send(0, b3, 1.0), &[key(0)]));
    assert!(!edet_state::authorises(st, &send(0, b3, 1.0), &[key(1)]));
    assert!(edet_state::authorises(st, &mirror(0, ev(), Party::Member(3)), &[b3]));
    assert!(!edet_state::authorises(st, &mirror(0, ev(), Party::Member(3)), &[]));
    assert!(edet_state::authorises(st, &mirror(0, ev(), Party::Key(stranger_key(1))), &[stranger_key(1)]));
    for tx in [refuse(0, ev()), settle(0, ev())] {
        assert!(edet_state::bond::is_permissionless(&tx));
        assert!(edet_state::authorises(st, &tx, &[]));
        assert_eq!(edet_state::bond::bond_multiple(st, &tx), 0.0);
    }
    let update = Tx::CorridorSetUpdate { partner: PEER.into(), evidence: ev() };
    assert!(edet_state::bond::is_permissionless(&update));
    // A forward is a crank priced to the corridor row: nobody signs it, and
    // it costs a mirror's bond.
    let forward = Tx::CorridorForward { partner: PEER.into(), n: 0, evidence: ev() };
    assert!(edet_state::bond::is_permissionless(&forward));
    assert!(edet_state::authorises(st, &forward, &[]));
    assert_eq!(edet_state::bond::bond_multiple(st, &forward), 1.0);
    // A send and a mirror are bonded as a sale is; a mirror is a signed class,
    // not a crank.
    assert_eq!(edet_state::bond::bond_multiple(st, &send(0, b3, 1.0)), 1.0);
    assert_eq!(edet_state::bond::bond_multiple(st, &mirror(0, ev(), Party::Member(3))), 1.0);
    assert!(!edet_state::bond::is_permissionless(&mirror(0, ev(), Party::Member(3))));
    assert!(!edet_state::bond::is_permissionless(&send(0, b3, 1.0)));
}

/// A non-finite amount never reaches consensus.
#[test]
fn a_send_of_a_non_number_is_not_finite() {
    assert!(send(0, [1u8; 32], 1.0).amounts_finite());
    assert!(!send(0, [1u8; 32], f64::NAN).amounts_finite());
    assert!(!send(0, [1u8; 32], f64::INFINITY).amounts_finite());
}

/// The encoding is append-only: the corridor transitions and votes take the
/// indices after the ones before them, the unit update after the set update,
/// the forward after the unit update, the rate vote after the repointing and
/// the forwarding switch after the rate, the call-off of an exit after the
/// forward, and the protocol is the twenty-sixth, on the state shape of the
/// twenty-fifth (`STATE_SHAPE_STAMP`). Evidence carries a height
/// on each attestation and none of its own.
#[test]
fn the_new_variants_are_appended_and_the_protocol_is_the_twenty_sixth() {
    use edet_state::codec::{decode, encode, PROTOCOL_VERSION, STATE_SHAPE_STAMP};
    assert_eq!((PROTOCOL_VERSION, STATE_SHAPE_STAMP), (26, 25));
    let index = |tx: &Tx| u32::from_le_bytes(encode(tx).unwrap()[..4].try_into().unwrap());
    assert_eq!(index(&Tx::Withdraw { author: 0, proposal: 0 }), 15, "Withdraw has not moved");
    let ev =
        Evidence { path: "/p".into(), body: vec![1, 2], nonce: [3; 16], attestations: vec![([4; 32], 9, [5; 64])] };
    let txs = [
        send(0, [1u8; 32], 1.0),
        mirror(0, ev.clone(), Party::Key([2u8; 32])),
        refuse(0, ev.clone()),
        settle(0, ev.clone()),
        Tx::CorridorSetUpdate { partner: "p".into(), evidence: ev.clone() },
        Tx::CorridorPartnerUnit { partner: "p".into(), evidence: ev.clone() },
        Tx::CorridorForward { partner: "p".into(), n: 0, evidence: ev.clone() },
    ];
    for (i, tx) in txs.iter().enumerate() {
        assert_eq!(index(tx), 16 + i as u32);
        // And each reads back as it was written.
        let back: Tx = decode(&encode(tx).unwrap()).unwrap();
        assert_eq!(encode(&back).unwrap(), encode(tx).unwrap());
    }
    assert_eq!(index(&Tx::Stay { member: 0 }), 23, "the call-off of an exit follows the forward");
    // Evidence in the consensus encoding: the path and body length-prefixed,
    // the nonce as it is, then the attestations behind their count, each the
    // key, its height and the signature, none of them prefixed.
    let bytes = encode(&ev).unwrap();
    assert_eq!(bytes.len(), (8 + 2) + (8 + 2) + 16 + 8 + 32 + 8 + 64);
    let at = (8 + 2) + (8 + 2) + 16 + 8 + 32;
    assert_eq!(u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()), 9, "the height follows the key");
    let back: Evidence = decode(&bytes).unwrap();
    assert_eq!(back, ev);
    // And in JSON, the wire the node's `/tx` reads: `[key, height, signature]`,
    // a signature 64 numbers.
    let json = serde_json::to_value(&ev).unwrap();
    assert_eq!(json["attestations"][0][1].as_u64(), Some(9));
    assert_eq!(json["attestations"][0][2].as_array().unwrap().len(), 64);
    assert_eq!(serde_json::from_value::<Evidence>(json).unwrap(), ev);

    let kinds = [
        ProposalKind::OpenCorridor {
            partner_chain_id: "p".into(),
            partner_set: vec![],
            partner_height: 0,
            partner_unit: UNIT,
            forwarding: false,
        },
        ProposalKind::CloseCorridor { partner_chain_id: "p".into() },
        ProposalKind::RepointCorridor {
            partner_chain_id: "p".into(),
            new_chain_id: "q".into(),
            partner_set: vec![],
            partner_height: 0,
            partner_unit: UNIT,
            forwarding: false,
        },
        ProposalKind::CorridorRate { partner_chain_id: "p".into(), rate_ppb: 7 },
        ProposalKind::CorridorForwards { partner_chain_id: "p".into(), forwarding: true },
    ];
    for (i, kind) in kinds.into_iter().enumerate() {
        let tx = Tx::Propose { author: 0, kind };
        let bytes = encode(&tx).unwrap();
        // Propose is variant 12; the kind follows `author` (eight bytes).
        assert_eq!(u32::from_le_bytes(bytes[12..16].try_into().unwrap()), 6 + i as u32);
    }
}

// ------------------------------------------------ the route and the hub --

/// The chain the route goes on to: this ledger's second corridor.
const NEXT: &str = "edet-c";

/// Open a corridor to `chain`, recording `peer`, with the forwarding dial as
/// the vote sets it.
fn open_to(c: &mut Chain, peer: &Peer, chain: &str, forwarding: bool) -> MemberId {
    vote(
        c,
        ProposalKind::OpenCorridor {
            partner_chain_id: chain.into(),
            partner_set: peer.set(),
            partner_height: 10,
            partner_unit: UNIT,
            forwarding,
        },
    )
    .expect("the corridor opens");
    c.st.corridors[chain].row
}

/// One row of a page routed on past this chain.
fn row_via(n: u64, beneficiary: &Key, amount_minor: u64, day: u64, route: &[&str]) -> Value {
    let mut r = row(n, beneficiary, amount_minor, day, "sent");
    r["route"] = json!(route);
    r
}

/// The partner's send `n`, routed on, as the whole set attests it.
fn sent_via(peer: &Peer, n: u64, beneficiary: &Key, amount_minor: u64, day: u64, route: &[&str]) -> Evidence {
    let body = page_body(n, vec![row_via(n, beneficiary, amount_minor, day, route)]);
    peer.attest(&peer.everyone(), PEER, 100 + n, &send_path(n), &body)
}

fn forward(n: u64, evidence: Evidence) -> Tx {
    Tx::CorridorForward { partner: PEER.into(), n, evidence }
}

/// How `chain` handled our number `n`, as its whole set attests it: the
/// evidence of a settlement on the corridor to `chain`.
fn handled_by(peer: &Peer, chain: &str, n: u64, status: &str) -> Evidence {
    peer.attest(&peer.everyone(), chain, 200 + n, &mirror_path(n), &mirror_body_of(chain, n, status))
}

fn settle_on(chain: &str, evidence: Evidence) -> Tx {
    Tx::CorridorSettle { partner: chain.into(), evidence }
}

/// A page of the partner's record of our line from `from`, `limit` wide,
/// with the rows given (`corridor::MirrorsPage`).
fn mirrors_page(peer: &Peer, from: u64, limit: u64, rows: &[(u64, &str)]) -> Evidence {
    let body = json!({
        "chain_id": PEER,
        "partner": OURS,
        "from": from,
        "next_mirror": from,
        "rows": rows.iter().map(|(n, s)| json!({ "n": n, "status": s })).collect::<Vec<_>>(),
        "protocol": edet_state::codec::PROTOCOL_VERSION,
    });
    peer.attest(&peer.everyone(), PEER, 300 + from, &mirrors_page_path(OURS, from, limit), &body)
}

/// The hub: this ledger with its corridor to the peer (inbound), a second to
/// `NEXT` with the forwarding dial on (outbound), and the inbound row funded
/// by member 3's send of 100.00 to the peer, which it holds as negative debt.
fn hub() -> (Chain, Peer, Peer, MemberId, MemberId) {
    let (mut c, peer, in_row) = world();
    let next = Peer::new(3, 60);
    let out_row = open_to(&mut c, &next, NEXT, true);
    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    assert_eq!(c.st.members[&in_row].pos, 10_000, "the inbound row holds what the send paid it");
    (c, peer, next, in_row, out_row)
}

/// **A send names its route, and a route that cannot stand is refused where
/// the send is made** (`ET-COR-016`): more than `MAX_ROUTE_HOPS` chains, a
/// chain twice, this chain, the partner, an id no path carries, an id too
/// long; a refused send takes no number, and a good route is recorded on
/// the send's row.
#[test]
fn a_send_names_its_route_and_a_route_that_cannot_stand_is_refused() {
    use edet_kernel::constants::MAX_ROUTE_HOPS;
    assert_eq!(MAX_ROUTE_HOPS, 3);
    let (mut c, _, _) = world();
    let via = |route: &[&str]| send_via(3, far(0xC1), 10.0, route.iter().map(|s| s.to_string()).collect());
    for bad in [
        vec!["a", "b", "c", "d"],
        vec!["a", "a"],
        vec!["a", "b", "a"],
        vec![OURS],
        vec!["a", OURS],
        vec![PEER],
        vec!["a b"],
        vec![""],
    ] {
        c.err(via(&bad), &[key(3)], ET_COR_ROUTE);
    }
    let long = "x".repeat(edet_state::corridor::MAX_CHAIN_ID_LEN + 1);
    c.err(via(&[long.as_str()]), &[key(3)], ET_COR_ROUTE);
    assert_eq!(c.st.corridors[PEER].next_send, 0, "a refused send takes no number");
    c.ok(via(&["a", "b", "c"]), &[key(3)]);
    assert_eq!(record(&c, 0).route, vec!["a", "b", "c"]);
    c.ok(via(&[]), &[key(3)]);
    assert!(record(&c, 1).route.is_empty());
    audit(&c.st).expect("clean");
}

/// **A hub forwards a routed send and the outcome follows the onward send.**
/// The partner's send names a route; a mirror of it is a claim the ledger
/// refuses; the forward has the inbound row buy from the outbound row the
/// amount at the corridor's rate, records a send of this ledger's own toward
/// the next chain (its sender the inbound row, the rest of the route with it,
/// `forwarded_from` naming the partner's number), handles the partner's
/// number at once (the watermark passes it, it reads `pending`) and takes
/// it once; the onward send settled mirrored folds the number as mirrored,
/// settled refused refunds the inbound row and folds it as refused.
///
/// Mutations that bite: leave the number unhandled until the onward send's
/// word (the window place is held); fold a refused onward send as mirrored.
#[test]
fn a_hub_forwards_a_routed_send_and_the_outcome_follows_the_onward_send() {
    let (mut c, peer, next, in_row, out_row) = hub();
    let (b4, c1) = (key(4), far(0xC1));
    // A routed send is no mirror's.
    c.err(mirror(0, sent_via(&peer, 0, &b4, 5_000, 0, &[NEXT]), Party::Member(4)), &[b4], ET_COR_CLAIM);
    assert_eq!(c.st.corridors[PEER].next_mirror, 0);

    let ev = sent_via(&peer, 0, &c1, 5_000, 0, &[NEXT]);
    c.ok(forward(0, ev.clone()), &[]);
    // On this ledger: the inbound row paid the outbound row.
    assert_eq!((c.st.members[&in_row].pos, c.st.members[&out_row].pos), (5_000, 5_000));
    assert_eq!(c.st.members[&in_row].debt_out, 0, "paid from what it held");
    // The onward send, numbered in this ledger's order toward the next chain.
    let onward = &c.st.corridors[NEXT];
    assert_eq!((onward.next_send, onward.in_flight.len()), (1, 1));
    let sent = record_on(&c, NEXT, 0);
    assert_eq!((sent.beneficiary, sent.amount_minor, sent.status), (c1, 5_000, SendStatus::Sent));
    assert!(sent.route.is_empty(), "the rest of the route");
    assert_eq!(sent.forwarded_from, Some((in_row, 0)));
    assert_eq!(
        c.st.contracts
            .values()
            .find(|k| k.send.as_ref().is_some_and(|s| s.row == out_row))
            .map(|k| k.debtor),
        Some(in_row)
    );
    assert_eq!(onward.waiting[&in_row].iter().copied().collect::<Vec<_>>(), vec![0]);
    // The partner's number: handled at once, pending its onward send's word.
    let inbound = &c.st.corridors[PEER];
    assert_eq!(
        (inbound.next_mirror, inbound.forwards[&0], handling_of(inbound, 0)),
        (1, Forward { row: out_row, m: 0 }, WireMirrorStatus::Pending)
    );
    assert!(inbound.handled.is_empty() && inbound.mirrored.is_empty());
    assert_eq!(unhandled_numbers(inbound)[0], 1, "the line moved on");
    // Once.
    c.err(forward(0, ev), &[], ET_COR_ORDER);

    // The next chain mirrored the onward send: the number reads mirrored.
    c.ok(settle_on(NEXT, handled_by(&next, NEXT, 0, "mirrored")), &[]);
    assert_eq!(record_on(&c, NEXT, 0).status, SendStatus::Mirrored);
    let inbound = &c.st.corridors[PEER];
    assert!(inbound.forwards.is_empty() && mirrored_below(inbound, 0));
    assert_eq!(handling_of(inbound, 0), WireMirrorStatus::Mirrored);
    assert_eq!(c.st.members[&out_row].pos, 5_000, "the outbound row keeps what it was paid");

    // A second forward, refused on the next chain: the outbound row refunds
    // the inbound row and the number reads refused.
    c.ok(forward(1, sent_via(&peer, 1, &far(0xC2), 3_000, 0, &[NEXT])), &[]);
    assert_eq!((c.st.members[&in_row].pos, c.st.members[&out_row].pos), (2_000, 8_000));
    assert_eq!(c.st.corridors[PEER].next_mirror, 2);
    c.ok(settle_on(NEXT, handled_by(&next, NEXT, 1, "refused")), &[]);
    assert_eq!(record_on(&c, NEXT, 1).status, SendStatus::Refunded);
    assert_eq!((c.st.members[&in_row].pos, c.st.members[&out_row].pos), (5_000, 5_000), "paid back");
    let inbound = &c.st.corridors[PEER];
    assert!(inbound.forwards.is_empty() && !mirrored_below(inbound, 1));
    assert_eq!(handling_of(inbound, 1), WireMirrorStatus::Refused);
    assert!(c.st.corridors[NEXT].in_flight.is_empty());
    audit(&c.st).expect("a hub audits clean");
}

/// **A forward is priced to the inbound row and waits where it cannot yet
/// apply.** Junk evidence costs the row nothing and is refused for its reason;
/// a forward that applies spends the row's allowance; a route to a chain this
/// ledger has no corridor to, or whose corridor does not forward, is refused
/// `ET-COR-015` and the send is refused after its wait (a vote turning the
/// dial on mends it); a row short of the amount is `ET-COR-002`, a row with
/// nothing is refused at the gate; a route that cannot stand from here is
/// `ET-COR-016` and refused at once; a row with `MAX_STALE_FORWARDS` stale
/// forwards waiting is `ET-COR-012`.
#[test]
fn a_forward_is_priced_to_the_inbound_row_and_waits_where_it_cannot_yet_apply() {
    use edet_kernel::constants::{MAX_STALE_FORWARDS, STALE_SEND_DAYS};
    let (mut c, peer, _, in_row, out_row) = hub();
    let c1 = far(0xC1);
    // Junk evidence: free, refused for its reason, the row untouched.
    let mut forged = sent_via(&peer, 0, &c1, 1_000, 0, &[NEXT]);
    forged.attestations[0].2 = [7u8; 64];
    c.err(forward(0, forged), &[], ET_COR_EVIDENCE);
    let r = &c.st.members[&in_row];
    assert_eq!((r.bond_free_used, r.bond_enc()), (0, 0));
    // One that applies spends the inbound row's allowance.
    c.ok(forward(0, sent_via(&peer, 0, &c1, 1_000, 0, &[NEXT])), &[]);
    assert_eq!((c.st.members[&in_row].bond_free_used, c.st.members[&out_row].bond_free_used), (1, 0));

    // No corridor to the route's chain: refused, and the send waits its wait.
    let nowhere = sent_via(&peer, 1, &c1, 1_000, 0, &["edet-x"]);
    c.err(forward(1, nowhere.clone()), &[], ET_COR_NO_FORWARD);
    c.err(refuse(1, nowhere.clone()), &[], ET_COR_WAIT);
    assert!(!edet_state::corridor::cannot_forward(&c.st, PEER, &c1, 1_000, &["edet-x".to_string()]));
    c.goto(WAIT);
    c.ok(refuse(1, nowhere), &[]);
    assert_eq!(handling_of(&c.st.corridors[PEER], 1), WireMirrorStatus::Refused);
    // The dial off: the same, until a vote turns it on.
    vote(&mut c, ProposalKind::CorridorForwards { partner_chain_id: NEXT.into(), forwarding: false }).unwrap();
    let day = c.st.calendar_epoch(c.st.epoch);
    let off = sent_via(&peer, 2, &c1, 1_000, day, &[NEXT]);
    c.err(forward(2, off.clone()), &[], ET_COR_NO_FORWARD);
    c.err(refuse(2, off.clone()), &[], ET_COR_WAIT);
    vote(&mut c, ProposalKind::CorridorForwards { partner_chain_id: NEXT.into(), forwarding: true }).unwrap();
    c.ok(forward(2, off), &[]);

    // A route that cannot stand from here: refused at once.
    let back = sent_via(&peer, 3, &c1, 1_000, day, &[NEXT, OURS]);
    c.err(forward(3, back.clone()), &[], ET_COR_ROUTE);
    assert!(edet_state::corridor::cannot_forward(&c.st, PEER, &c1, 1_000, &[NEXT.to_string(), OURS.to_string()]));
    c.ok(refuse(3, back), &[]);

    // Short of the amount: the row holds 8,000 and the forward asks 90,000.
    let big = sent_via(&peer, 4, &c1, 90_000, day, &[NEXT]);
    c.err(forward(4, big.clone()), &[], ET_COR_UNFUNDED);
    c.err(refuse(4, big), &[], ET_COR_WAIT);
    // A row with nothing: refused at the gate, free.
    let (mut fresh, peer2, _) = world();
    let next2 = Peer::new(3, 60);
    let fresh_in = fresh.st.corridors[PEER].row;
    open_to(&mut fresh, &next2, NEXT, true);
    let tx = forward(0, sent_via(&peer2, 0, &c1, 1_000, 0, &[NEXT]));
    assert!(matches!(fresh.apply(tx, &[]), Err(Error(code)) if code.starts_with("ET-BND")));
    assert_eq!(fresh.st.corridors[PEER].next_mirror, 0);
    assert!(!fresh.st.members[&fresh_in].bond_denied_this_epoch, "nobody arms a row's counter");

    // The cap: a hub row with `MAX_STALE_FORWARDS` stale forwards waiting on
    // the outbound corridor is refused another, until one settles. The row
    // is given the headroom sixty-four bonds take.
    let (mut c, peer, next, in_row, _) = hub();
    c.back(0, 3, 1500.0);
    c.ok(send(3, far(0xB2), 1000.0), &[key(3)]);
    let day = c.st.calendar_epoch(c.st.epoch);
    for n in 0..MAX_STALE_FORWARDS as u64 {
        c.ok(forward(n, sent_via(&peer, n, &far(0xC1), 100, day, &[NEXT])), &[]);
    }
    assert_eq!(c.st.corridors[NEXT].waiting[&in_row].len(), MAX_STALE_FORWARDS);
    c.goto(day + STALE_SEND_DAYS + 1);
    let today = c.st.calendar_epoch(c.st.epoch);
    let more = sent_via(&peer, MAX_STALE_FORWARDS as u64, &far(0xC1), 100, today, &[NEXT]);
    c.err(forward(MAX_STALE_FORWARDS as u64, more.clone()), &[], ET_COR_BUSY);
    c.err(refuse(MAX_STALE_FORWARDS as u64, more.clone()), &[], ET_COR_WAIT);
    c.ok(settle_on(NEXT, handled_by(&next, NEXT, 0, "mirrored")), &[]);
    c.ok(forward(MAX_STALE_FORWARDS as u64, more), &[]);
    audit(&c.st).expect("clean");
}

/// **A lost onward send reads refused to the partner it came from**: the
/// inbound row is the onward send's sender and bears a lost send as any
/// sender does (nothing is refunded on this ledger, the outbound row keeps
/// what it was paid), and the partner then refunds its sender. Lost by the
/// sweep, a retention of calendar days after the onward send, and lost by
/// the close of the outbound corridor, which sweeps the outbound row.
///
/// Mutation that bites: fold a lost onward send as mirrored.
#[test]
fn a_lost_onward_send_reads_refused_to_the_partner_it_came_from() {
    use edet_kernel::constants::CLOSED_RETENTION_EPOCHS as RETENTION;
    let (mut c, peer, _, in_row, out_row) = hub();
    c.ok(forward(0, sent_via(&peer, 0, &far(0xC1), 4_000, 0, &[NEXT])), &[]);
    let day = record_on(&c, NEXT, 0).day;
    c.goto(day + RETENTION);
    assert_eq!(record_on(&c, NEXT, 0).status, SendStatus::Lost);
    let inbound = &c.st.corridors[PEER];
    assert!(inbound.forwards.is_empty() && !mirrored_below(inbound, 0));
    assert_eq!(handling_of(inbound, 0), WireMirrorStatus::Refused);
    assert_eq!((c.st.members[&in_row].pos, c.st.members[&out_row].pos), (6_000, 4_000), "nothing refunded here");

    // The close of the outbound corridor loses the onward send the same way.
    read_again(&mut c, &peer);
    let day = c.st.calendar_epoch(c.st.epoch);
    c.ok(forward(1, sent_via(&peer, 1, &far(0xC2), 1_000, day, &[NEXT])), &[]);
    let reserve = c.st.recovered;
    vote(&mut c, ProposalKind::CloseCorridor { partner_chain_id: NEXT.into() }).unwrap();
    assert_eq!(record_on(&c, NEXT, 1).status, SendStatus::Lost);
    assert_eq!(handling_of(&c.st.corridors[PEER], 1), WireMirrorStatus::Refused);
    assert_eq!(c.st.recovered, reserve + 5_000, "the outbound row's holding went to the reserve");
    assert_eq!(c.st.members[&in_row].pos, 5_000);
    audit(&c.st).expect("clean");
}

/// **A page settles every send in flight it names** mirrored or refused,
/// leaves the pending ones in flight, ignores rows outside its range and
/// numbers not in flight, and a page settling nothing is refused; a page
/// that is not of this chain's line, of another reader, or whose `from` is
/// not its path's, does not verify or says nothing.
#[test]
fn a_page_settles_every_send_in_flight_it_names() {
    let (mut c, peer, row) = world();
    for i in 0..3u8 {
        c.ok(send(3, far(0xB1 + i), 10.0), &[key(3)]);
    }
    c.ok(send(4, far(0xB4), 10.0), &[key(4)]);
    let held = c.st.members[&row].pos;
    let page =
        mirrors_page(&peer, 0, 4, &[(0, "mirrored"), (1, "refused"), (2, "pending"), (3, "mirrored"), (7, "mirrored")]);
    let tx = settle(0, page.clone());
    assert_eq!(screen_crank(&c.st, &tx), Ok(true));
    c.ok(tx, &[]);
    assert_eq!(
        (0..4).map(|n| record(&c, n).status).collect::<Vec<_>>(),
        vec![SendStatus::Mirrored, SendStatus::Refunded, SendStatus::Sent, SendStatus::Mirrored]
    );
    assert_eq!(c.st.corridors[PEER].in_flight.keys().copied().collect::<Vec<_>>(), vec![2]);
    assert_eq!(c.st.members[&row].pos, held - 1_000, "one refund paid");
    // Again: nothing left to settle on it.
    c.err(settle(0, page), &[], ET_COR_ORDER);
    // A page naming only pending, or numbers outside its range.
    c.err(settle(0, mirrors_page(&peer, 0, 4, &[(2, "pending")])), &[], ET_COR_ORDER);
    c.err(settle(0, mirrors_page(&peer, 0, 2, &[(2, "mirrored")])), &[], ET_COR_ORDER);
    assert_eq!(screen_crank(&c.st, &settle(0, mirrors_page(&peer, 3, 4, &[]))), Err(Error(ET_COR_ORDER)));
    // The body's `from` is the path's, and the body names this reader.
    let body = |from: u64, partner: &str| json!({ "chain_id": PEER, "partner": partner, "from": from, "next_mirror": from, "rows": [{ "n": 2, "status": "mirrored" }], "protocol": edet_state::codec::PROTOCOL_VERSION });
    let at = |path: &str, body: &Value| peer.attest(&peer.everyone(), PEER, 300, path, body);
    c.err(settle(2, at(&mirrors_page_path(OURS, 2, 1), &body(0, OURS))), &[], ET_COR_CLAIM);
    c.err(settle(2, at(&mirrors_page_path(OURS, 2, 1), &body(2, "edet-other"))), &[], ET_COR_CLAIM);
    // Another reader's page, a sends page, a page asking too much or nothing.
    for bad in [
        mirrors_page_path("edet-other", 2, 1),
        sends_page_path(OURS, 2, 1),
        mirrors_page_path(OURS, 2, W + 1),
        mirrors_page_path(OURS, 2, 0),
        format!("/corridor/{OURS}/mirrors?limit=1&from=2"),
    ] {
        c.err(settle(2, at(&bad, &body(2, OURS))), &[], ET_COR_EVIDENCE);
    }
    c.ok(settle(2, mirrors_page(&peer, 2, 1, &[(2, "mirrored")])), &[]);
    assert!(c.st.corridors[PEER].in_flight.is_empty());
    audit(&c.st).expect("clean");
}

/// **A page refuses every due number it names**: the ones lost or that can
/// never be mirrored at once, the rest after their wait; a page naming only
/// numbers inside their wait is `ET-COR-006`, one naming no number to
/// refuse `ET-COR-003`.
#[test]
fn a_page_refuses_every_due_number_it_names() {
    let (mut c, peer, _) = world();
    let rows = vec![
        row(0, &key(3), 1_000, 0, "sent"),
        row(1, &not_a_point(), 1_000, 0, "sent"),
        row(2, &key(4), 1_000, 0, "lost"),
        row(3, &key(3), 1_000, 0, "sent"),
    ];
    let page = peer.attest(&peer.everyone(), PEER, 100, &sends_page_path(OURS, 0, 4), &page_body(0, rows));
    let tx = refuse(u64::MAX, page.clone());
    assert_eq!(screen_crank(&c.st, &tx), Ok(true));
    c.ok(tx, &[]);
    let corridor = &c.st.corridors[PEER];
    assert_eq!(corridor.next_mirror, 0, "0 still waits");
    assert_eq!(corridor.refused.iter().copied().collect::<Vec<_>>(), vec![1, 2]);
    assert_eq!(unhandled_numbers(corridor)[..2], [0, 3]);
    // Only waits left on it.
    c.err(refuse(u64::MAX, page.clone()), &[], ET_COR_WAIT);
    c.goto(WAIT);
    c.ok(refuse(u64::MAX, page.clone()), &[]);
    assert_eq!(c.st.corridors[PEER].next_mirror, 4);
    // Nothing on it the corridor has not handled.
    c.err(refuse(u64::MAX, page.clone()), &[], ET_COR_ORDER);
    assert_eq!(screen_crank(&c.st, &refuse(u64::MAX, page)), Err(Error(ET_COR_ORDER)));
    audit(&c.st).expect("clean");
}

/// **The forwarding dial is a switch at the ordinary bar on an open
/// corridor**: half the seed flips it either way, a quarter does not; the
/// opening and the repointing votes carry it; a closed corridor takes no vote.
#[test]
fn the_forwarding_dial_is_a_switch_at_the_half_on_an_open_corridor() {
    let mut c = Chain::founded(4, 0);
    let peer = Peer::new(3, 40);
    let on = |forwarding| ProposalKind::CorridorForwards { partner_chain_id: PEER.into(), forwarding };
    assert_eq!(c.apply(Tx::Propose { author: 0, kind: on(true) }, &[key(0)]), Err(Error(ET_COR_NOT_OPEN)));
    vote(
        &mut c,
        ProposalKind::OpenCorridor {
            partner_chain_id: PEER.into(),
            partner_set: peer.set(),
            partner_height: 10,
            partner_unit: UNIT,
            forwarding: true,
        },
    )
    .expect("three of four open it");
    assert!(c.st.corridors[PEER].forwarding, "the opening carries the dial");
    assert!(edet_state::apply::adoption_threshold(&c.st, 0, &on(false)) < 0.6);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: on(false) }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert!(c.st.corridors[PEER].forwarding, "a quarter does not flip it");
    c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
    assert!(c.st.corridors[PEER].forwarding, "half is a tie, and does not");
    c.ok(Tx::Assent { member: 2, proposal: pid }, &[key(2)]);
    assert!(!c.st.corridors[PEER].forwarding, "more than half does");
    vote(&mut c, on(true)).unwrap();
    assert!(c.st.corridors[PEER].forwarding, "and back, with no cooldown");
    vote(
        &mut c,
        ProposalKind::RepointCorridor {
            partner_chain_id: PEER.into(),
            new_chain_id: PEER.into(),
            partner_set: peer.set(),
            partner_height: 20,
            partner_unit: UNIT,
            forwarding: false,
        },
    )
    .unwrap();
    assert!(!c.st.corridors[PEER].forwarding, "the repointing carries it");
    let open_vote = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: on(true) }, &[key(0)]);
    vote(&mut c, ProposalKind::CloseCorridor { partner_chain_id: PEER.into() }).unwrap();
    c.ok(Tx::Assent { member: 0, proposal: open_vote }, &[key(0)]);
    c.ok(Tx::Assent { member: 1, proposal: open_vote }, &[key(1)]);
    c.err(Tx::Assent { member: 2, proposal: open_vote }, &[key(2)], ET_COR_NOT_OPEN);
}

/// **Mirrored numbers below the watermark are runs split by the refused
/// ones**, stamped with the newest mirror each holds; a refused number
/// leaves a gap that reads refused; a record ahead of the watermark stays a
/// record until the watermark folds it; and a run is dropped two retentions
/// after its newest mirror.
#[test]
fn mirrored_numbers_below_the_watermark_are_runs_split_by_refusals() {
    use edet_kernel::constants::CLOSED_RETENTION_EPOCHS as RETENTION;
    let (mut c, peer, _) = world();
    let b4 = key(4);
    for n in [0, 1, 2] {
        c.ok(mirror(n, sent(&peer, n, &b4, 100, 0), Party::Member(4)), &[b4]);
    }
    let first = c.st.epoch;
    c.ok(refuse(3, sent(&peer, 3, &not_a_point(), 100, 0)), &[]);
    c.goto(first + 2);
    c.ok(mirror(5, sent(&peer, 5, &b4, 100, 0), Party::Member(4)), &[b4]);
    c.ok(mirror(4, sent(&peer, 4, &b4, 100, 0), Party::Member(4)), &[b4]);
    let second = c.st.epoch;
    let corridor = &c.st.corridors[PEER];
    assert_eq!(corridor.next_mirror, 6);
    assert_eq!(corridor.mirrored, vec![(0, 2, first), (4, 5, second)]);
    assert!(corridor.handled.is_empty() && corridor.refused.is_empty());
    for n in [0, 1, 2, 4, 5] {
        assert_eq!(handling_of(corridor, n), WireMirrorStatus::Mirrored, "{n}");
    }
    assert_eq!(handling_of(corridor, 3), WireMirrorStatus::Refused);
    assert_eq!(handling_of(corridor, 6), WireMirrorStatus::Pending);
    // Ahead of the watermark a record stays a record.
    c.ok(mirror(8, sent(&peer, 8, &b4, 100, 0), Party::Member(4)), &[b4]);
    assert!(c.st.corridors[PEER].handled.contains_key(&8));
    assert_eq!(handling_of(&c.st.corridors[PEER], 8), WireMirrorStatus::Mirrored);
    audit(&c.st).expect("clean");
    // The first run goes two retentions after its newest mirror, the second
    // outlives it.
    c.goto(first + 2 * RETENTION + 1);
    assert_eq!(c.st.corridors[PEER].mirrored, vec![(4, 5, second)]);
    c.goto(second + 2 * RETENTION + 1);
    assert!(c.st.corridors[PEER].mirrored.is_empty());
    assert!(c.st.corridors[PEER].handled.contains_key(&8), "ahead of the watermark, kept whatever its age");
    audit(&c.st).expect("clean");
}

/// **A corridor is a leaf of the root keyed by its row**: provable against
/// the root, moved by a send, patched in place by a block that moves it (no
/// section is reshaped by a send or by an opening, which appends: the
/// driver's cache, which every transition refreshes and holds to the
/// definition, counts no structural rebuild).
#[test]
fn a_corridor_is_a_leaf_of_the_root_keyed_by_its_row() {
    use edet_state::root::{prove, state_root, verify, Section};
    let (mut c, _, row) = world();
    assert_eq!(c.root.structural_rebuilds(), 0, "the opening appended the first corridor leaf");
    let root = state_root(&c.st).unwrap();
    let proof = prove(&c.st, Section::Corridors, &row.to_be_bytes())
        .expect("prove")
        .expect("a corridor leaf");
    assert_eq!((proof.section, proof.index, proof.leaf_count), (Section::Corridors, 0, 1));
    assert!(verify(&root, &proof));
    assert!(prove(&c.st, Section::Corridors, &0u64.to_be_bytes()).unwrap().is_none(), "a member is no corridor");

    // A send moves the corridor's leaf and no section's shape.
    c.ok(send(3, far(0xB1), 10.0), &[key(3)]);
    let after = state_root(&c.st).unwrap();
    assert_ne!(after, root);
    assert_eq!(c.root.structural_rebuilds(), 0, "a send patches the corridor's leaf in place");
    let proof = prove(&c.st, Section::Corridors, &row.to_be_bytes()).unwrap().unwrap();
    assert!(verify(&after, &proof) && !verify(&root, &proof));
    // An opening appends a leaf.
    let next = Peer::new(3, 60);
    let row2 = open_to(&mut c, &next, NEXT, true);
    assert!(row2 > row);
    let opened = state_root(&c.st).unwrap();
    assert_eq!(c.root.structural_rebuilds(), 0, "an opening appends, by the row id");
    let proof = prove(&c.st, Section::Corridors, &row2.to_be_bytes()).unwrap().unwrap();
    assert_eq!((proof.index, proof.leaf_count), (1, 2));
    assert!(verify(&opened, &proof));
}

// ------------------------------------------------------ the review's findings --

/// **A page names each number once**: a mirrors page naming one of our
/// numbers twice would settle it twice (two refunds, the second an IOU the
/// row originates on nobody's signature), and a sends page naming a number
/// twice is no page a ledger served; both are refused as claims, and nothing
/// is written.
///
/// Mutation that bites: drop the `seen` set in `settle`; the row pays twice.
#[test]
fn a_page_naming_a_number_twice_is_refused_whole() {
    let (mut c, peer, row_id) = world();
    c.ok(send(3, far(0xB1), 10.0), &[key(3)]);
    let held = c.st.members[&row_id].pos;
    c.err(settle(0, mirrors_page(&peer, 0, 2, &[(0, "refused"), (0, "refused")])), &[], ET_COR_CLAIM);
    c.err(settle(0, mirrors_page(&peer, 0, 2, &[(0, "mirrored"), (0, "refused")])), &[], ET_COR_CLAIM);
    assert_eq!(c.st.members[&row_id].pos, held, "nothing paid");
    assert_eq!(record(&c, 0).status, SendStatus::Sent, "and nothing settled");
    let rows = vec![row(0, &not_a_point(), 1_000, 0, "sent"), row(0, &not_a_point(), 1_000, 0, "sent")];
    let page = peer.attest(&peer.everyone(), PEER, 100, &sends_page_path(OURS, 0, 2), &page_body(0, rows));
    c.err(refuse(u64::MAX, page), &[], ET_COR_CLAIM);
    assert_eq!(c.st.corridors[PEER].next_mirror, 0);
    c.ok(settle(0, mirrors_page(&peer, 0, 2, &[(0, "refused")])), &[]);
    assert_eq!(c.st.members[&row_id].pos, held - 1_000, "once");
    audit(&c.st).expect("clean");
}

/// **A forward refused at dispatch costs the inbound row nothing and is
/// forgotten**: the gate's charge is refunded (its allowance slot, its bond),
/// its replay id released, and the same envelope applies the day the row
/// can fund it; the refusal names its reason. Only a forward that applies
/// spends the row's allowance.
///
/// Mutation that bites: drop the forward from `apply`'s refund branch; the
/// unfundable attempts spend the row's allowance and then its headroom.
#[test]
fn a_forward_refused_for_its_reason_costs_the_inbound_row_nothing() {
    let (mut c, peer, _, in_row, _) = hub();
    let c1 = far(0xC1);
    let day = c.st.calendar_epoch(c.st.epoch);
    // Short of the amount, six times: the row's allowance is untouched.
    let big = sent_via(&peer, 0, &c1, 90_000, day, &[NEXT]);
    for i in 0..6u8 {
        let id = [0xD0 + i; 32];
        let not_after = c.st.epoch + 5;
        assert_eq!(c.apply_raw(forward(0, big.clone()), id, not_after, &[]), Err(Error(ET_COR_UNFUNDED)));
        assert!(!c.st.is_applied(&id, not_after), "a refused forward is forgotten");
    }
    let r = &c.st.members[&in_row];
    assert_eq!((r.bond_free_used, r.bond_enc()), (0, 0), "nothing charged for what did not apply");
    // Past the allowance, a bond would be taken and refunded alike.
    for n in 0..edet_kernel::constants::BOND_FREE_ALLOWANCE as u64 {
        c.ok(forward(n + 1, sent_via(&peer, n + 1, &c1, 10, day, &[NEXT])), &[]);
    }
    let r = &c.st.members[&in_row];
    assert_eq!(
        (u64::from(r.bond_free_used), r.bond_enc()),
        (u64::from(edet_kernel::constants::BOND_FREE_ALLOWANCE), 0)
    );
    let big = sent_via(&peer, 40, &c1, 90_000, day, &[NEXT]);
    c.err(forward(40, big), &[], ET_COR_UNFUNDED);
    assert_eq!(c.st.members[&in_row].bond_enc(), 0, "no bond stays on a refused forward");
    // Funded, the same envelope applies: member 3's second send pays the row.
    let same = forward(0, sent_via(&peer, 0, &c1, 90_000, day, &[NEXT]));
    c.back(0, 3, 1500.0);
    c.ok(send(3, far(0xB2), 1000.0), &[key(3)]);
    c.ok(same, &[]);
    assert!(c.st.members[&in_row].bond_enc() > 0, "a forward that applies is bonded past the allowance");
    audit(&c.st).expect("clean");
}

/// **A hub's onward send is lost before the send it carries**: a forward
/// with no chain ahead is lost `MAX_ROUTE_HOPS × FORWARD_LOST_LEAD_DAYS`
/// days before the retention, one with a chain ahead a lead later, while a
/// sender's own send keeps the retention whole; so the last hop's loss walks
/// back as a refusal, hop by hop, to a sender whose ledger still holds the
/// send in flight.
///
/// Mutation that bites: lose every send at the retention; the sender's
/// ledger loses its send first and refunds nothing.
#[test]
fn a_hubs_onward_send_is_lost_before_the_send_it_carries() {
    use edet_kernel::constants::{
        CLOSED_RETENTION_EPOCHS as RETENTION, FORWARD_LOST_LEAD_DAYS as LEAD, MAX_ROUTE_HOPS,
    };
    use edet_state::corridor::lost_day;
    let (mut c, peer, _, in_row, out_row) = hub();
    // The sender's own send, routed or not: the retention whole.
    c.ok(send(3, far(0xB1), 10.0), &[key(3)]);
    c.ok(send_via(3, far(0xB1), 10.0, vec!["a".into(), "b".into()]), &[key(3)]);
    assert_eq!(lost_day(&record(&c, 0)), RETENTION);
    assert_eq!(lost_day(&record(&c, 1)), RETENTION);
    // A forward with no chain ahead: three leads sooner; with one ahead, two.
    c.ok(forward(0, sent_via(&peer, 0, &far(0xC1), 1_000, 0, &[NEXT])), &[]);
    c.ok(forward(1, sent_via(&peer, 1, &far(0xC2), 1_000, 0, &[NEXT, "edet-d"])), &[]);
    let (last, middle) = (record_on(&c, NEXT, 0), record_on(&c, NEXT, 1));
    assert_eq!(lost_day(&last), RETENTION - MAX_ROUTE_HOPS as u64 * LEAD);
    assert_eq!(lost_day(&middle), RETENTION - (MAX_ROUTE_HOPS as u64 - 1) * LEAD);
    // The day before its lead, in flight; on it, lost and read refused by
    // the partner it came from, nothing refunded on this ledger.
    c.goto(lost_day(&last) - 1);
    assert_eq!(record_on(&c, NEXT, 0).status, SendStatus::Sent);
    let held = (c.st.members[&in_row].pos, c.st.members[&out_row].pos);
    c.goto(lost_day(&last));
    assert_eq!(record_on(&c, NEXT, 0).status, SendStatus::Lost);
    assert_eq!(record_on(&c, NEXT, 1).status, SendStatus::Sent, "a lead later");
    assert_eq!(handling_of(&c.st.corridors[PEER], 0), WireMirrorStatus::Refused);
    assert_eq!((c.st.members[&in_row].pos, c.st.members[&out_row].pos), held);
    assert_eq!(record(&c, 0).status, SendStatus::Sent, "the sender's own sends are still in flight");
    c.goto(lost_day(&middle));
    assert_eq!(record_on(&c, NEXT, 1).status, SendStatus::Lost);
    assert_eq!(record(&c, 1).status, SendStatus::Sent);
    audit(&c.st).expect("clean");
}

/// **A route through a corridor closed here can never be carried**: a
/// closed corridor is final for its id, so the send is refused at once and
/// not after a wait.
#[test]
fn a_route_through_a_closed_corridor_is_refused_at_once() {
    let (mut c, peer, _, _, _) = hub();
    vote(&mut c, ProposalKind::CloseCorridor { partner_chain_id: NEXT.into() }).unwrap();
    let day = c.st.calendar_epoch(c.st.epoch);
    let ev = sent_via(&peer, 0, &far(0xC1), 1_000, day, &[NEXT]);
    assert!(edet_state::corridor::cannot_forward(&c.st, PEER, &far(0xC1), 1_000, &[NEXT.to_string()]));
    c.err(forward(0, ev.clone()), &[], ET_COR_NO_FORWARD);
    c.ok(refuse(0, ev), &[]);
    assert_eq!(c.st.corridors[PEER].next_mirror, 1);
}

/// The audit holds a pending forward to the onward send that carries it, and
/// a forward in flight to the entry that names it, on both paths.
#[test]
fn the_audit_halts_on_a_forward_that_names_no_onward_send_and_the_reverse() {
    let (mut c, peer, _, in_row, out_row) = hub();
    c.ok(forward(0, sent_via(&peer, 0, &far(0xC1), 1_000, 0, &[NEXT])), &[]);
    audit(&c.st).expect("a forward in flight audits clean");
    let (in_id, out_id) = (PEER.to_string(), NEXT.to_string());
    // The entry names a number the onward send does not carry.
    let mut st = c.st.clone();
    st.corridors
        .get_mut(&in_id)
        .unwrap()
        .forwards
        .insert(0, Forward { row: out_row, m: 7 });
    assert!(audit(&st).is_err(), "a forward naming no onward send");
    // The onward send's record names another number than the entry.
    let mut st = c.st.clone();
    let id = st.corridors[NEXT].in_flight[&0];
    st.contracts.get_mut(&id).unwrap().send.as_mut().unwrap().forwarded_from = Some((in_row, 9));
    assert!(audit(&st).is_err(), "an onward send its forward does not name");
    // The entry is gone while the onward send still carries the number.
    let mut st = c.st.clone();
    st.corridors.get_mut(&in_id).unwrap().forwards.clear();
    assert!(audit(&st).is_err(), "a forward in flight with no pending entry");
    // The delta path sees a corridor written with a stranded entry.
    let mut st = c.st.clone();
    let mut cache = AuditCache::default();
    audit_with_cache(&mut st, &mut cache).expect("clean");
    st.corridors.get_mut(&out_id).unwrap().in_flight.clear();
    assert!(audit_with_cache(&mut st, &mut cache).is_err(), "the delta audit lets through an onward send gone");
}

/// **A page is read only by a ledger on its own stamp**: a partner on another
/// may read its rows another way, so its pages are refused, and a page that
/// names no protocol is refused alike.
///
/// Mutation that bites: drop the protocol test in `partner_page` or in
/// `settle`; the page of another stamp is mirrored or settled.
#[test]
fn a_page_from_another_stamp_is_refused() {
    let (mut c, peer, _) = world();
    let b4 = key(4);
    let mut body = send_body(0, &b4, 5_000, 0, "sent");
    body["protocol"] = json!(edet_state::codec::PROTOCOL_VERSION - 1);
    let ev = peer.attest(&peer.everyone(), PEER, 100, &send_path(0), &body);
    c.err(mirror(0, ev, Party::Member(4)), &[b4], ET_COR_CLAIM);
    let mut body = send_body(0, &b4, 5_000, 0, "sent");
    body.as_object_mut().unwrap().remove("protocol");
    let ev = peer.attest(&peer.everyone(), PEER, 100, &send_path(0), &body);
    c.err(mirror(0, ev, Party::Member(4)), &[b4], ET_COR_CLAIM);

    c.ok(send(3, far(0xB1), 100.0), &[key(3)]);
    let mut body = mirror_body(0, "refused");
    body["protocol"] = json!(edet_state::codec::PROTOCOL_VERSION - 1);
    let ev = peer.attest(&peer.everyone(), PEER, 200, &mirror_path(0), &body);
    c.err(settle(0, ev), &[], ET_COR_CLAIM);
}

/// **A send to a key its account retired is mirrored to that account**, which
/// signs with its current key; the old key signs nothing.
///
/// Mutation that bites: name a member in `vet_mirror` by the keys it signs
/// with alone; the send to its retired key is refused as no claim of its.
#[test]
fn a_send_to_a_retired_key_is_mirrored_to_its_account() {
    let (mut c, peer, _) = world();
    let (old, fresh) = (key(4), edet_swarm::keys::stranger_key(9));
    c.ok(Tx::RegisterGuardians { member: 4, guardians: vec![0, 1], threshold: 2, veto_window_epochs: 30 }, &[old]);
    c.ok(Tx::RotateRequest { member: 4, new_keys: vec![fresh] }, &[key(0), key(1), fresh]);
    let at = c.st.epoch + 31;
    c.goto(at);
    c.ok(Tx::RotateFinalize { member: 4 }, &[]);
    // The old key signs nothing, so it bills nobody and consents to nothing:
    // the mirror is refused whichever gate meets it first.
    assert!(
        c.apply(mirror(0, sent(&peer, 0, &old, 5_000, at), Party::Member(4)), &[old])
            .is_err(),
        "the retired key signs for nobody"
    );
    c.ok(mirror(0, sent(&peer, 0, &old, 5_000, at), Party::Member(4)), &[fresh]);
}

// ---------------------------------------------------- the trusting period --

/// The refusal of evidence read against a record older than its trusting
/// period, and the trusting period, in epochs.
const STALE: Code = ET_COR_STALE_SET;
const TRUST: u64 = edet_kernel::constants::CORRIDOR_TRUST_EPOCHS;

/// A send of member 3's that outlives the trusting period, so the settlement
/// has a number in flight to name: booked at a term past it.
fn long_send(c: &mut Chain) {
    let tx = Tx::CorridorSend {
        sender: 3,
        partner: PEER.into(),
        beneficiary: far(0xB1),
        amount: 1.0,
        maturity_epochs: TRUST + 40,
        route: vec![],
    };
    c.ok(tx, &[key(3)]);
}

/// **A recorded set is trusted for `CORRIDOR_TRUST_EPOCHS` epochs from the day
/// it was recorded, and past them it proves nothing**: a mirror, a refusal, a
/// settlement and a unit update each carry evidence the whole set signed and
/// are refused `ET-COR-017` at the first epoch past it; at the limit itself
/// they apply. Only a set update is not refused for it, the way the set is
/// read again.
///
/// Mutation that bites: drop the staleness check from `vet_mirror`,
/// `refuse`, `settle` or `partner_unit`; the evidence applies on a record
/// nobody has confirmed for a quarter of a year.
#[test]
fn a_recorded_set_past_its_trusting_period_proves_nothing_until_it_is_read_again() {
    let (mut c, peer, _) = world();
    let (b4, b3) = (key(4), key(3));
    long_send(&mut c);
    c.goto(TRUST);
    // At the limit the record still counts.
    c.ok(mirror(0, sent(&peer, 0, &b4, 100, TRUST), Party::Member(4)), &[b4]);

    c.goto(TRUST + 1);
    let late = |c: &mut Chain, tx: Tx, signers: &[Key]| c.err(tx, signers, STALE);
    late(&mut c, mirror(1, sent(&peer, 1, &b4, 100, TRUST + 1), Party::Member(4)), &[b4]);
    late(&mut c, refuse(1, sent(&peer, 1, &b3, 100, 0)), &[]);
    late(&mut c, settle(0, handled(&peer, 0, "mirrored")), &[]);
    let moved = unit_body(PEER, UNIT * 3 / 2);
    let all_three = [(0, 60), (1, 60), (2, 60)];
    late(&mut c, unit_update(peer.attest_at(&all_three, PEER, UNIT_PATH, &moved)), &[]);
    // Screened where the ingress screens, before a signature is read.
    let refusal = refuse(1, sent(&peer, 1, &b3, 100, 0));
    assert_eq!(screen_crank(&c.st, &refusal), Err(Error(STALE)));
    let settlement = settle(0, handled(&peer, 0, "mirrored"));
    assert_eq!(screen_crank(&c.st, &settlement), Err(Error(STALE)));
    let unit = unit_update(peer.attest_at(&all_three, PEER, UNIT_PATH, &moved));
    assert_eq!(screen_crank(&c.st, &unit), Err(Error(STALE)));
    assert_eq!(
        edet_state::corridor::screen_mirror(&c.st, &mirror(1, sent(&peer, 1, &b4, 1, 0), Party::Member(4))),
        Err(Error(STALE))
    );
    assert_eq!(c.st.corridors[PEER].next_mirror, 1, "nothing above applied");
    assert_eq!(record(&c, 0).status, SendStatus::Sent);

    // Reading the set again is what mends it: the same set at a higher height.
    let all = peer.everyone();
    c.ok(update(peer.attest(&all, PEER, 20, VALIDATORS, &network_body(PEER, &peer.set()))), &[]);
    c.ok(mirror(1, sent(&peer, 1, &b4, 100, TRUST + 1), Party::Member(4)), &[b4]);
    c.ok(settle(0, handled(&peer, 0, "mirrored")), &[]);
    assert_eq!(record(&c, 0).status, SendStatus::Mirrored);
    c.ok(unit_update(peer.attest_at(&all_three, PEER, UNIT_PATH, &moved)), &[]);
    audit(&c.st).expect("clean");
}

/// **A forward is refused on a record past its trusting period**, as a mirror
/// is, and applies once the set is read again.
#[test]
fn a_forward_on_a_record_past_its_trusting_period_is_refused() {
    let (mut c, peer, _, _, _) = hub();
    let c1 = far(0xC1);
    c.goto(TRUST + 1);
    let stale = forward(0, sent_via(&peer, 0, &c1, 5_000, 0, &[NEXT]));
    assert_eq!(screen_crank(&c.st, &stale), Err(Error(STALE)), "screened before a signature is read");
    c.err(stale, &[], STALE);
    let all = peer.everyone();
    c.ok(update(peer.attest(&all, PEER, 20, VALIDATORS, &network_body(PEER, &peer.set()))), &[]);
    c.ok(forward(0, sent_via(&peer, 0, &c1, 5_000, 0, &[NEXT])), &[]);
}

/// **The same set read again at a higher height confirms the record**: it
/// moves the height and the day it was recorded and nothing else, at more than
/// two thirds of the recorded set, once a height; a lower or equal height is
/// refused as any update is.
///
/// Mutation that bites: keep refusing the set already recorded.
#[test]
fn the_same_set_at_a_higher_height_confirms_the_record() {
    let (mut c, peer, _) = world();
    let all = peer.everyone();
    c.goto(TRUST + 1);
    let before = c.st.corridors[PEER].clone();
    let same = network_body(PEER, &peer.set());
    // Exactly two thirds is not more; a height not higher is no update.
    c.err(update(peer.attest(&all[..2], PEER, 20, VALIDATORS, &same)), &[], ET_COR_EVIDENCE);
    c.err(update(peer.attest(&all, PEER, 10, VALIDATORS, &same)), &[], ET_COR_SET);
    c.ok(update(peer.attest(&all, PEER, 20, VALIDATORS, &same)), &[]);
    let after = &c.st.corridors[PEER];
    assert_eq!((after.partner_set.clone(), after.partner_height), (peer.set(), 20));
    assert_eq!(
        (before.recorded_epoch, after.recorded_epoch),
        (0, TRUST + 1),
        "the record is dated by the day it was read again"
    );
    assert_eq!(
        (after.row, after.rate_ppb, after.partner_unit, after.unit_height, after.next_send, after.next_mirror),
        (before.row, before.rate_ppb, before.partner_unit, before.unit_height, before.next_send, before.next_mirror),
        "nothing else moved"
    );
    // And it is trusted again for a period from that day, and not past it.
    let b4 = key(4);
    c.goto(2 * TRUST + 1);
    c.ok(mirror(0, sent(&peer, 0, &b4, 100, 0), Party::Member(4)), &[b4]);
    c.goto(2 * TRUST + 2);
    c.err(mirror(1, sent(&peer, 1, &b4, 100, 0), Party::Member(4)), &[b4], STALE);
    // The same height again: the precondition is destroyed.
    c.err(update(peer.attest(&all, PEER, 20, VALIDATORS, &same)), &[], ET_COR_SET);
    audit(&c.st).expect("clean");
}

/// **A renewal of the recorded set is screened out until it is due**: past
/// half its trusting period a same-set update clears the ingress screen and
/// confirms the record; the next partner height the same day is refused at
/// the screen (`ET-COR-010`), as it is until half the period has passed again,
/// though the ledger, unchanged, would still take it. A changed set is not
/// held to it, and a unit update naming the recorded unit is refused at the
/// screen as the ledger refuses it.
///
/// Mutation that bites: drop the `confirm_due` clause from `screen_crank`; the
/// renewal at the next height clears the screen, one a partner block.
#[test]
fn a_same_set_renewal_is_screened_out_until_it_is_due() {
    let (mut c, peer, _) = world();
    let all = peer.everyone();
    let same = network_body(PEER, &peer.set());
    let at = |h: u64| update(peer.attest(&all, PEER, h, VALIDATORS, &same));
    c.goto(TRUST / 2 + 1);
    assert_eq!(screen_crank(&c.st, &at(20)), Ok(true), "due: half the trusting period has passed");
    c.ok(at(20), &[]);
    assert_eq!(screen_crank(&c.st, &at(21)), Err(Error(ET_COR_SET)), "the next height, the same day");
    let mut ledger = c.clone_for_control();
    ledger.ok(at(21), &[]);
    assert_eq!(ledger.st.corridors[PEER].partner_height, 21, "which the ledger, unchanged, takes");
    c.goto(TRUST + 1);
    assert_eq!(screen_crank(&c.st, &at(22)), Err(Error(ET_COR_SET)), "not past half the period");
    c.goto(TRUST + 2);
    assert_eq!(screen_crank(&c.st, &at(22)), Ok(true), "past it");
    // The unit the record holds is no update, at the screen as at the ledger.
    let units =
        |v: u64| unit_update(peer.attest_at(&[(0, 50), (1, 50), (2, 50)], PEER, UNIT_PATH, &unit_body(PEER, v)));
    assert_eq!(screen_crank(&c.st, &units(UNIT)), Err(Error(ET_COR_UNIT)));
    assert_eq!(screen_crank(&c.st, &units(UNIT * 3 / 2)), Ok(true));
}

/// **A record is dated by the epoch it was written**: the opening writes it,
/// a refused update leaves it, a changed set and a repointing (to the same
/// id or another) write it, and a record dated ahead of the ledger fails the
/// audit.
///
/// Mutation that bites: leave `recorded_epoch` out of the repointing's anchor
/// or the opening.
#[test]
fn the_record_is_dated_by_the_epoch_it_was_written() {
    let mut c = Chain::founded(3, 3);
    let peer = Peer::new(3, 40);
    c.goto(7);
    open(&mut c, &peer);
    assert_eq!(c.st.corridors[PEER].recorded_epoch, 7, "the opening dates the record");

    c.goto(20);
    let all = peer.everyone();
    let stranger = Peer::new(3, 120);
    c.err(update(peer.attest(&all, PEER, 30, VALIDATORS, &network_body(PEER, &stranger.set()))), &[], ET_COR_SET);
    assert_eq!(c.st.corridors[PEER].recorded_epoch, 7, "a refused update dates nothing");
    let mut heavier = peer.set();
    heavier[0].1 = 2;
    c.ok(update(peer.attest(&all, PEER, 31, VALIDATORS, &network_body(PEER, &heavier))), &[]);
    assert_eq!(c.st.corridors[PEER].recorded_epoch, 20, "a changed set dates the record too");

    c.goto(25);
    let repoint = |new: &str| ProposalKind::RepointCorridor {
        partner_chain_id: PEER.into(),
        new_chain_id: new.into(),
        partner_set: stranger.set(),
        partner_height: 40,
        partner_unit: UNIT,
        forwarding: false,
    };
    vote(&mut c, repoint(PEER)).expect("the same id re-anchors");
    assert_eq!(c.st.corridors[PEER].recorded_epoch, 25, "a re-anchoring dates the record");
    c.goto(30);
    vote(&mut c, repoint("edet-peer-2")).expect("another id");
    assert_eq!(c.st.corridors["edet-peer-2"].recorded_epoch, 30, "so does a move to the recovered chain");

    // The audit holds a record to the clock it was written on.
    audit(&c.st).expect("clean");
    let ahead = c.st.epoch + 1;
    c.st.corridors
        .get_mut(&"edet-peer-2".to_string())
        .expect("corridor")
        .recorded_epoch = ahead;
    assert!(audit(&c.st).is_err_and(|why| why.0.contains("recorded at epoch")), "a record dated ahead of the ledger");
}

/// **A changed set needs a third of its own power among the attesters**, beside
/// more than two thirds of the recorded one: validators the record names who
/// are not in the new set vouch for nothing in it. A set the recorded keys
/// attest and keep nothing of is refused; one that keeps more than a third of
/// its power under them is followed.
///
/// Mutation that bites: count the attesters against the recorded set alone.
#[test]
fn a_changed_set_needs_a_third_of_its_own_power_among_the_attesters() {
    let (mut c, peer, _) = world();
    let all = peer.everyone();
    let strangers = Peer::new(6, 120);
    let with = |kept: usize, new: usize| -> Vec<(Key, u64)> {
        let mut set: Vec<(Key, u64)> = (0..kept).map(|i| (peer.public(i), 1)).collect();
        set.extend((0..new).map(|i| (strangers.public(i), 1)));
        set
    };
    let change = |c: &mut Chain, height: u64, set: &[(Key, u64)]| {
        c.apply(update(peer.attest(&all, PEER, height, VALIDATORS, &network_body(PEER, set))), &[])
    };
    // None of the attesters is in the new set.
    assert_eq!(change(&mut c, 20, &with(0, 4)), Err(Error(ET_COR_SET)));
    // Three of nine is exactly a third: not more.
    assert_eq!(change(&mut c, 21, &with(3, 6)), Err(Error(ET_COR_SET)));
    assert_eq!(c.st.corridors[PEER].partner_set, peer.set(), "nothing above moved the set");
    assert_eq!(c.st.corridors[PEER].partner_height, 10);
    // Three of eight is more.
    change(&mut c, 22, &with(3, 5)).expect("a set that keeps more than a third of its power under the record");
    let corridor = &c.st.corridors[PEER];
    assert_eq!(
        (corridor.partner_set.clone(), corridor.partner_height),
        (
            with(3, 5)
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>(),
            22
        )
    );
    audit(&c.st).expect("clean");
}
