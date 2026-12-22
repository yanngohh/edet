//! **One account, one person, on one ledger.** An account's address is bound
//! to its chain and fixed when the row is seated (`Member.address`,
//! `State::address_of`), so the same key seated on another ledger is another
//! account there and a guardian rotation keeps the address. A key a rotation
//! takes the account off stays the account's for good (`Member.retired_keys`):
//! it names the account, so nobody can seat it again and be paid in the
//! account's name, and it signs nothing but the buyer's side of a purchase
//! taken with no node answering on a pass read no later than the epoch the
//! rotation was asked for in (`Member::signs_under_pass`).

mod common;

use common::*;
use edet_state::errors::*;
use edet_state::invariants::audit;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;
use edet_swarm::keys::stranger_key;
use std::collections::BTreeMap;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Guardians `guardians` move `member` onto `fresh`: registered by the member,
/// requested by both guardians, finalized past the window.
fn rotate(c: &mut Chain, member: MemberId, signer: Key, guardians: [MemberId; 2], fresh: Key) {
    c.ok(
        Tx::RegisterGuardians { member, guardians: guardians.to_vec(), threshold: 2, veto_window_epochs: 30 },
        &[signer],
    );
    c.ok(
        Tx::RotateRequest { member, new_keys: vec![fresh] },
        &[key(guardians[0] as usize), key(guardians[1] as usize), fresh],
    );
    let at = c.st.epoch + 31;
    c.goto(at);
    c.ok(Tx::RotateFinalize { member }, &[]);
}

/// **An address is bound to its chain**: one key seated on two ledgers is two
/// accounts, so nobody can hold another's account on a ledger it never
/// joined; a keyless row has none; and the derivation is the one pinned here
/// for the views and the wallet to derive alike (`edet-addr-v4`).
///
/// Mutation that bites: drop the chain id from `State::address_of`; the two
/// ledgers' accounts share an address.
#[test]
fn an_address_is_bound_to_its_chain() {
    let k = stranger_key(1);
    let mut here = State::default();
    let mut there = State { chain_id: "edet-elsewhere".into(), ..Default::default() };
    let a = here.new_account(vec![k]);
    let b = there.new_account(vec![k]);
    let (on_here, on_there) = (here.members[&a].address, there.members[&b].address);
    assert_eq!(on_here, Some(State::address_of("edet-dev", &k)), "seated with the address of its chain and key");
    assert_ne!(on_here, on_there, "one key on two ledgers is two accounts");
    let row = here.new_account(Vec::new());
    assert_eq!(here.members[&row].address, None, "a keyless row has no address");

    // The vector the views and the wallet pin beside this one.
    assert_eq!(
        hex(&State::address_of("edet-dev", &[7u8; 32])),
        "143bfff97438ec89bfd6961207ead7571823648f",
        "the address of [7; 32] on edet-dev"
    );
    // Each part is framed by its length, so a byte moved from the chain id into
    // the key is another preimage.
    let mut shifted = [7u8; 32];
    shifted[0] = b'v';
    assert_ne!(State::address_of("edet-dev", &[7u8; 32]), State::address_of("edet-de", &shifted));
}

/// **An address is fixed when the row is seated**: a guardian rotation keeps
/// it, so a code or a contact naming the account still reaches it.
///
/// Mutation that bites: re-derive the address from the first current key.
#[test]
fn a_rotation_keeps_the_accounts_address() {
    let mut c = Chain::founded(1, 3);
    for m in 1..=3 {
        c.back(0, m, SEED);
    }
    let before = c.st.members[&1].address;
    assert_eq!(before, Some(State::address_of(&c.st.chain_id, &key(1))));
    rotate(&mut c, 1, key(1), [2, 3], stranger_key(9));
    assert_eq!(c.st.members[&1].keys, vec![stranger_key(9)]);
    assert_eq!(c.st.members[&1].address, before, "a guardian rotation keeps the account's address");
}

/// **A key a rotation retired names its account for good, and signs
/// nothing.** The thief a rotation answers still holds the old key: it cannot
/// act as the account, cannot be seated with it and paid in the account's
/// name, and no account can rotate onto it; a payment naming it reaches the
/// account, which signs with its current key.
///
/// Mutation that bites: drop the retired key from `key_index` in
/// `rotate_finalize`; the thief's sale seats a row with the old key.
#[test]
fn a_retired_key_names_its_account_and_signs_nothing() {
    let mut c = Chain::founded(1, 4);
    for m in 1..=4 {
        c.back(0, m, SEED);
    }
    let (old, fresh) = (key(1), stranger_key(9));
    rotate(&mut c, 1, old, [2, 3], fresh);
    assert_eq!(c.st.member_of_key(&old), Some(1), "the old key still names the account");
    assert_eq!(c.st.members[&1].retired_keys, vec![old]);

    // It signs nothing: the account's own act under it is refused, for want
    // of anybody to bill.
    c.err(Tx::ListBeneficiaries { supporter: 1, entries: vec![] }, &[old], ET_BOND_NO_PAYER);
    c.ok(Tx::ListBeneficiaries { supporter: 1, entries: vec![] }, &[fresh]);

    // Whoever holds it cannot be seated with it: naming it names the account,
    // whose signature it is not.
    let members = c.st.members.len();
    let thief_sells = Tx::Sale {
        seller: Party::Key(old),
        buyer: Party::Member(4),
        amount: 10.0,
        maturity_epochs: MATURITY,
        arb: None,
        offline: None,
    };
    c.err(thief_sells, &[old, key(4)], ET_MEM_NOT_SIGNER);
    assert_eq!(c.st.members.len(), members, "nobody is seated with a retired key");

    // No account rotates onto it.
    c.ok(Tx::RegisterGuardians { member: 2, guardians: vec![3, 4], threshold: 2, veto_window_epochs: 30 }, &[key(2)]);
    c.err(Tx::RotateRequest { member: 2, new_keys: vec![old] }, &[key(3), key(4), old], ET_ADM_DUP_KEY);

    // A payment to the old key reaches the account, signed by its current key.
    let paid_before = (c.st.members[&1].pos, c.st.members[&1].debt_out);
    c.ok(
        Tx::Sale {
            seller: Party::Key(old),
            buyer: Party::Member(4),
            amount: 10.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[fresh, key(4)],
    );
    let paid_after = (c.st.members[&1].pos, c.st.members[&1].debt_out);
    assert_ne!(paid_before, paid_after, "the account was paid");
    assert_eq!(c.st.members.len(), members, "and nobody new was seated");
}

/// What billing, seating, the silence clock and relief write on an account:
/// its allowance and bonds, its stamp, its relief, and the seat reservations on
/// the arcs into it.
#[derive(Debug, PartialEq)]
struct Footprint {
    free_used: u32,
    bonds: BTreeMap<u64, u64>,
    stamp: u64,
    relieved: BTreeMap<MemberId, u64>,
    seats: Vec<((usize, usize), u64)>,
}

fn footprint(c: &Chain, id: MemberId) -> Footprint {
    let m = &c.st.members[&id];
    Footprint {
        free_used: m.bond_free_used,
        bonds: m.bonds.clone(),
        stamp: m.last_signed_epoch,
        relieved: m.relieved.clone(),
        seats: c
            .st
            .seat_reserved
            .iter()
            .filter(|((_, to), _)| *to as MemberId == id)
            .map(|(k, v)| (*k, *v))
            .collect(),
    }
}

/// A chain whose member 1 rotated away from `key(1)` after the epoch moved, so
/// the retired key's account has a `last_signed_epoch` the probe can watch.
fn rotated() -> (Chain, Key, Key) {
    let mut c = Chain::founded(1, 4);
    for m in 1..=4 {
        c.back(0, m, SEED);
    }
    let (old, fresh) = (key(1), stranger_key(9));
    rotate(&mut c, 1, old, [2, 3], fresh);
    let next = c.st.epoch + 1;
    c.goto(next);
    (c, old, fresh)
}

/// **A retired key bills, seats and stamps nothing.** The thief a rotation
/// answers still holds the old key and can add it to any envelope: the
/// account it named must not be billed for the bond and the two seats the
/// trade writes, must not be stamped as having signed, and the envelope,
/// which nobody who signs for an account can pay, is refused and forgotten.
///
/// Mutation that bites: resolve signers through `key_index` in
/// `bond::payers`; the old account is billed and two rows are seated on its
/// reach.
#[test]
fn a_retired_key_bills_and_seats_nothing() {
    let (mut c, old, _fresh) = rotated();
    let (f1, f2) = (stranger_key(21), stranger_key(22));
    let before = footprint(&c, 1);
    let (members, applied) = (c.st.members.len(), c.st.applied_count());
    let sale = Tx::Sale {
        seller: Party::Key(f1),
        buyer: Party::Key(f2),
        amount: 1.0,
        maturity_epochs: MATURITY,
        arb: None,
        offline: None,
    };
    c.err(sale, &[f1, f2, old], ET_BOND_NO_PAYER);
    assert_eq!(footprint(&c, 1), before, "the retired key's account is billed, seated and stamped for nothing");
    assert_eq!(c.st.members.len(), members, "and no row is seated on its reach");
    assert_eq!(c.st.applied_count(), applied, "the refused envelope's id is forgotten");
}

/// **A retired key cannot be the one a co-signed trade seats on.** An
/// established member's trade with a newcomer seats the newcomer on the
/// signer that can pay; the retired key, first in canonical order, is not a
/// signer, so the established co-signer carries the seat and the bond.
///
/// Mutation that bites: resolve signers through `key_index` in
/// `bond::payers`; the seat is spent on the retired key's account.
#[test]
fn a_retired_key_cannot_sponsor_a_seat() {
    let (mut c, old, _fresh) = rotated();
    let newcomer = stranger_key(23);
    let (before, spare) = (footprint(&c, 1), footprint(&c, 4));
    let sale = Tx::Sale {
        seller: Party::Key(newcomer),
        buyer: Party::Member(4),
        amount: 1.0,
        maturity_epochs: MATURITY,
        arb: None,
        offline: None,
    };
    c.ok(sale, &[newcomer, key(4), old]);
    let seated = c.st.member_of_key(&newcomer).expect("the trade seated the newcomer");
    assert_eq!(footprint(&c, 1), before, "the retired key's account paid for nothing");
    assert_ne!(footprint(&c, 4), spare, "the established co-signer paid");
    assert_eq!(c.st.members[&seated].seat.as_ref().map(|s| s.sponsor), Some(4));
}

/// **A retired key stamps nobody and stakes nobody.** The silence clock
/// (`Member.last_signed_epoch`) and a listing's relief (`Member.relieved`) are
/// written for a member that signed; a retired key signs nothing, so an
/// envelope it rides on moves neither.
///
/// Mutations that bite: resolve signers through `member_of_key` in
/// `apply::stamp_signers` (the account is stamped as having signed) or in
/// `sale::stake_relieved` (its relief is staked and cleared).
#[test]
fn a_retired_key_stamps_nothing() {
    let (mut c, old, _fresh) = rotated();
    let stamped = c.st.members[&1].last_signed_epoch;
    assert!(stamped < c.st.epoch, "the account last signed before this epoch");
    // A listing's run-down earned stakes on member 2, written at the account's
    // next signed transaction.
    let owed = BTreeMap::from([(2, State::to_minor(50.0))]);
    // The listing the run-down paid into: a relief names a member its holder lists.
    c.st.members.get_mut(&1).expect("the account").beneficiaries.insert(2, 1.0);
    c.st.members.get_mut(&2).expect("the beneficiary").supporters_of.insert(1);
    c.st.members.get_mut(&1).expect("the account").relieved = owed.clone();
    c.ok(
        Tx::Sale {
            seller: Party::Member(2),
            buyer: Party::Member(3),
            amount: 1.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(2), key(3), old],
    );
    assert_eq!(c.st.members[&1].last_signed_epoch, stamped, "the retired key did not sign for its account");
    assert_eq!(c.st.members[&1].relieved, owed, "nor stake what its listing relieved");
    assert_eq!(c.st.members[&2].last_signed_epoch, c.st.epoch, "and the keys that did, did");
}

/// **A row that rotated is never retired**: retired, it would free the keys it
/// rotated from for a later seating. A row like it that never rotated is
/// retired as an empty row is, once its standing has decayed under the floor.
///
/// Mutation that bites: drop the `retired_keys` condition in
/// `retire_empty_rows`; the rotated row is retired and its old key resolves to
/// nobody.
#[test]
fn a_row_that_rotated_is_never_retired() {
    let mut c = Chain::founded(1, 4);
    // Members 1 and 2 are the guardians; 3 rotates, 4 is its control: both
    // backed by just over the establishment floor, so the guardian
    // registration is within their allowance and the stake decays under the
    // floor long before the sweep looks.
    for m in 1..=4 {
        c.back(0, m, 100.0);
    }
    let old = key(3);
    rotate(&mut c, 3, old, [1, 2], stranger_key(9));
    let far = c.st.epoch + 2_000;
    c.goto(far);
    assert!(c.st.members.contains_key(&3), "the rotated row stays");
    assert_eq!(c.st.member_of_key(&old), Some(3), "and so does its claim on the key it rotated from");
    assert!(!c.st.members.contains_key(&4), "its control, empty and never rotated, is retired");
    assert_eq!(c.st.member_of_key(&key(4)), None);
}

/// **The audit holds a retired key to the account it left**: indexed to it,
/// never signing for it; and a keyed row has an address.
#[test]
fn the_audit_holds_a_retired_key_and_the_address() {
    let mut c = Chain::founded(1, 3);
    for m in 1..=3 {
        c.back(0, m, SEED);
    }
    rotate(&mut c, 1, key(1), [2, 3], stranger_key(9));
    audit(&c.st).expect("a rotation audits clean");

    let mut st = c.st.clone();
    st.members.get_mut(&1).unwrap().keys.push(key(1));
    assert!(audit(&st).is_err(), "a key both retired and signing");

    let mut st = c.st.clone();
    st.key_index.remove(&key(1));
    assert!(audit(&st).is_err(), "a retired key the index has dropped");

    let mut st = c.st.clone();
    st.members.get_mut(&1).unwrap().address = None;
    assert!(audit(&st).is_err(), "a keyed row with no address");
}

// -------------------------------------------- a claimed key proves possession --

/// A newcomer's published key and a community that can recover its members.
fn recoverable() -> (Chain, Key) {
    let mut c = Chain::founded(1, 4);
    for m in 1..=4 {
        c.back(0, m, SEED);
    }
    c.ok(Tx::RegisterGuardians { member: 1, guardians: vec![2, 3], threshold: 2, veto_window_epochs: 30 }, &[key(1)]);
    (c, stranger_key(9))
}

/// **A rotation parks a key only if that key signed it.** The key a rotation
/// names is claimed from the moment it is parked, so a threshold of guardians
/// naming a newcomer's published key would deny the newcomer the account and
/// every payment that names it, and after the finalize pay whoever holds the
/// account to a key that never agreed to it. The new device co-signs through
/// the pending pool; one that did not is refused, nothing is parked, and the
/// refusal is an under-signed envelope's: the bond comes back and the id is
/// forgotten, so stripping the new key's signature off a pending request
/// kills nothing.
///
/// Mutation that bites: drop the signer check from `rotate_request`; the
/// guardians park the key. Drop the new keys from `authorises`; an envelope
/// without the new device's signature reaches a block.
#[test]
fn a_rotation_parks_only_a_key_that_signed_it() {
    let (mut c, published) = recoverable();
    let tx = Tx::RotateRequest { member: 1, new_keys: vec![published] };
    let guardians = [key(2), key(3)];
    let with_new_key = [key(2), key(3), published];

    assert!(!edet_state::authorises(&c.st, &tx, &guardians), "the guardians alone authorise nothing");
    assert!(edet_state::authorises(&c.st, &tx, &with_new_key), "with the new key they do");

    let (id, window) = (c.tx_id(), c.st.epoch + 5);
    // What the guardians were charged, by bond and by allowance.
    let charged = |c: &Chain| -> Vec<(u64, u32)> {
        [2, 3]
            .iter()
            .map(|m| (c.st.members[m].bond_enc(), c.st.members[m].bond_free_used))
            .collect()
    };
    let (applied, before) = (c.st.applied_count(), charged(&c));
    assert_eq!(
        c.apply_raw(tx.clone(), id, window, &guardians),
        Err(Error(ET_ROT_NEW_KEY_UNSIGNED)),
        "the guardians name a key that did not sign"
    );
    assert!(c.st.members[&1].pending_rotation.is_none(), "nothing is parked");
    assert_eq!(c.st.member_of_key(&published), None);
    assert_eq!(c.st.applied_count(), applied, "the id is forgotten");
    assert_eq!(charged(&c), before, "and what it charged returned, bond and allowance alike");

    // The same envelope with the new device's signature added is the same id,
    // and it applies.
    c.apply_raw(tx, id, window, &with_new_key)
        .expect("the completed envelope applies");
    assert_eq!(c.st.members[&1].pending_rotation.as_ref().expect("parked").new_keys, vec![published]);

    // Every key of the list signs, not one of them.
    let (mut c, published) = recoverable();
    let second = stranger_key(10);
    let two = Tx::RotateRequest { member: 1, new_keys: vec![published, second] };
    c.err(two.clone(), &[key(2), key(3), published], ET_ROT_NEW_KEY_UNSIGNED);
    c.ok(two, &[key(2), key(3), published, second]);
}

/// **The guardians and the claim come first, as they do for a trade**: whether
/// a key is spoken for is answered to the party that signs for it and to
/// nobody else, so a key parked in a rotation and a free one are refused alike
/// to guardians who cannot say they hold it.
///
/// Mutation that bites: move `key_is_claimed` above the signer check in
/// `rotate_request`; the parked key answers `ET-ADM-002`.
#[test]
fn an_unsigned_new_key_is_refused_alike_whether_or_not_it_is_parked() {
    let (mut c, parked) = recoverable();
    let free = stranger_key(11);
    c.ok(Tx::RotateRequest { member: 1, new_keys: vec![parked] }, &[key(2), key(3), parked]);
    c.ok(Tx::RegisterGuardians { member: 2, guardians: vec![1, 3], threshold: 2, veto_window_epochs: 30 }, &[key(2)]);
    for k in [parked, free] {
        c.err(Tx::RotateRequest { member: 2, new_keys: vec![k] }, &[key(1), key(3)], ET_ROT_NEW_KEY_UNSIGNED);
    }
}

/// The member and chain an operator's proof is made for.
fn proof_for(c: &Chain, member: MemberId, i: usize) -> [u8; 64] {
    edet_swarm::keys::consensus_proof(i, &c.st.chain_id, &c.st.members[&member].address.expect("an address"))
}

/// **A consensus key registers with its own signature**, over the chain and
/// the registering member's address, and with nothing else: a key registered
/// is claimed, so a key anybody could register is a key anybody could take
/// from the operator who published it. The proof is the key's signature,
/// strict; a proof of zeros, another key's, another member's or another
/// chain's is `ET-ADM-006`; the proof comes before the claim, so a squatter
/// learns nothing about a key it cannot sign for; a restatement proves it
/// again; and a retirement has no key and no proof.
///
/// Mutation that bites: drop the proof check from `set_consensus_key`.
#[test]
fn a_consensus_key_registers_with_its_own_proof() {
    let (mut c, _) = recoverable();
    let ck = common::consensus_key(50);
    let tx = |member, proof| Tx::SetConsensusKey { member, key: Some(ck), proof };

    // Wrong proofs: none, another key's, for another member, for another chain.
    c.err(tx(2, [0u8; 64]), &[key(2)], ET_ADM_BAD_PROOF);
    c.err(tx(2, proof_for(&c, 2, 51)), &[key(2)], ET_ADM_BAD_PROOF);
    c.err(tx(2, proof_for(&c, 1, 50)), &[key(2)], ET_ADM_BAD_PROOF);
    let elsewhere = edet_swarm::keys::consensus_proof(50, "edet-elsewhere", &c.st.members[&2].address.unwrap());
    c.err(tx(2, elsewhere), &[key(2)], ET_ADM_BAD_PROOF);
    let mut flipped = proof_for(&c, 2, 50);
    flipped[63] ^= 1;
    c.err(tx(2, flipped), &[key(2)], ET_ADM_BAD_PROOF);
    assert_eq!(c.st.members[&2].consensus_key, None, "no refusal parked anything");

    // A key that is no point on the curve proves nothing, whoever signs.
    c.err(Tx::SetConsensusKey { member: 2, key: Some([0xFF; 32]), proof: [0u8; 64] }, &[key(2)], ET_ADM_BAD_PROOF);

    // The proof before the claim: member 3 holds the key's secret too, and
    // while it is registered to member 2 its proof for member 3 meets the claim.
    c.ok(tx(2, proof_for(&c, 2, 50)), &[key(2)]);
    assert_eq!(c.st.members[&2].consensus_key, Some(ck));
    c.err(tx(3, proof_for(&c, 3, 50)), &[key(3)], ET_VAL_KEY_IN_USE);
    c.err(tx(3, [0u8; 64]), &[key(3)], ET_ADM_BAD_PROOF);

    // Restating one's own key proves it again.
    c.err(tx(2, [0u8; 64]), &[key(2)], ET_ADM_BAD_PROOF);
    c.ok(tx(2, proof_for(&c, 2, 50)), &[key(2)]);

    // A retirement has no key to prove: zeros, and nothing else.
    c.err(Tx::SetConsensusKey { member: 2, key: None, proof: proof_for(&c, 2, 50) }, &[key(2)], ET_ADM_BAD_PROOF);
    c.ok(Chain::clear_key(2), &[key(2)]);
    assert_eq!(c.st.members[&2].consensus_key, None);
}

/// **The proof of possession is checked strictly.** The identity point is a
/// public key of small order, and `R = identity, S = 0` satisfies Ed25519's
/// verification equation for it over every message: a proof anybody can write,
/// for any chain and any address, which the plain check accepts and the strict
/// one refuses. A key registered on such a proof is claimed by nobody's secret,
/// and as a validator's key one that signs for everybody. A signature whose
/// scalar is not canonical (`S + L`) is refused by both, and is pinned beside
/// it.
///
/// Mutation that bites: check the proof with `Verifier::verify` instead of
/// `verify_strict` in `possession::consensus_key_proves`; the registration is
/// accepted.
#[test]
fn a_small_order_consensus_key_cannot_prove_possession() {
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};

    // The identity point (y = 1) as a key, and R = identity with S = 0.
    let mut weak = [0u8; 32];
    weak[0] = 1;
    let mut proof = [0u8; 64];
    proof[0] = 1;

    // The premise, in the library: the plain check accepts it, the strict one
    // does not, so this vector separates the two.
    let (c, _) = recoverable();
    let address = c.st.members[&2].address.expect("an address");
    let message = edet_state::possession::consensus_key_message(&c.st.chain_id, &address);
    let verifying = VerifyingKey::from_bytes(&weak).expect("the identity point is on the curve");
    assert!(verifying.verify(&message, &Signature::from_bytes(&proof)).is_ok(), "the plain check accepts it");
    assert!(verifying.verify_strict(&message, &Signature::from_bytes(&proof)).is_err(), "the strict one refuses it");

    // And so does the ledger, for any chain and any address.
    assert!(!edet_state::possession::consensus_key_proves(&weak, &c.st.chain_id, &address, &proof));
    assert!(!edet_state::possession::consensus_key_proves(&weak, "edet-elsewhere", &[9u8; 20], &proof));
    let mut c = c;
    for member in [2u64, 3] {
        c.err(Tx::SetConsensusKey { member, key: Some(weak), proof }, &[key(member as usize)], ET_ADM_BAD_PROOF);
        assert_eq!(c.st.members[&member].consensus_key, None, "nothing was parked");
    }

    // A signature with a scalar past the group order (S + L) is refused by the
    // plain check as well as the strict one: no second encoding of a proof.
    let secret = [0x21u8; 32];
    let honest_key = edet_state::possession::consensus_key_public(&secret);
    let honest = edet_state::possession::prove_consensus_key(&secret, &c.st.chain_id, &address);
    const L: [u8; 32] = [
        0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
    ];
    let mut carry = 0u16;
    let mut malleable = honest;
    for i in 0..32 {
        let sum = honest[32 + i] as u16 + L[i] as u16 + carry;
        malleable[32 + i] = sum as u8;
        carry = sum >> 8;
    }
    assert!(edet_state::possession::consensus_key_proves(&honest_key, &c.st.chain_id, &address, &honest));
    assert!(!edet_state::possession::consensus_key_proves(&honest_key, &c.st.chain_id, &address, &malleable));
}

/// **The message a consensus key signs is pinned**: a domain tag no vote,
/// proposal, transaction digest or attestation shares, the chain id behind its
/// length as a little-endian `u64`, then the member's 20 address bytes. The
/// node's `keygen --prove` signs it, so a drift here is a proof the ledger
/// refuses.
#[test]
fn the_consensus_key_message_is_the_pinned_one() {
    let message = edet_state::possession::consensus_key_message("edet-dev", &[7u8; 20]);
    assert_eq!(
        hex(&message),
        "656465742d636f6e73656e7375732d6b65792d76310800000000000000656465742d6465760707070707070707070707070707070707070707"
    );
    let secret = [0x21u8; 32];
    let key = edet_state::possession::consensus_key_public(&secret);
    let proof = edet_state::possession::prove_consensus_key(&secret, "edet-dev", &[7u8; 20]);
    assert!(edet_state::possession::consensus_key_proves(&key, "edet-dev", &[7u8; 20], &proof));
    assert!(!edet_state::possession::consensus_key_proves(&key, "edet-dev", &[8u8; 20], &proof));
    assert!(!edet_state::possession::consensus_key_proves(&key, "edet-dev-2", &[7u8; 20], &proof));
}

/// The wire: the proof is the last field of the variant, 64 bytes with no
/// prefix in the consensus encoding and a list of 64 numbers in JSON, and a
/// proof of any other length does not parse.
#[test]
fn the_proof_is_sixty_four_bytes_on_the_wire() {
    let tx = Tx::SetConsensusKey { member: 7, key: Some([0xC7; 32]), proof: [0x5A; 64] };
    let bytes = edet_state::codec::encode(&tx).expect("encodes");
    // Variant index (4), member (8), Some tag (1), key (32), proof (64).
    assert_eq!(bytes.len(), 4 + 8 + 1 + 32 + 64);
    assert_eq!(&bytes[4 + 8 + 1 + 32..], &[0x5A; 64][..]);
    let json = serde_json::to_value(&tx).expect("serializes");
    assert_eq!(json["SetConsensusKey"]["proof"].as_array().expect("a list").len(), 64);
    let back: Tx = serde_json::from_value(json.clone()).expect("round trips");
    assert!(matches!(back, Tx::SetConsensusKey { proof, .. } if proof == [0x5A; 64]));
    let mut short = json;
    short["SetConsensusKey"]["proof"].as_array_mut().unwrap().pop();
    assert!(serde_json::from_value::<Tx>(short).is_err(), "63 bytes are not a proof");
}

// ------------------------------------------------- a purchase under a pass --

/// **A purchase as a wallet signs it with no node answering**: member
/// `buyer` buys `amount` from member `seller` as an IOU from the start (an
/// empty stretch where its count stands), under a pass read at `pass_epoch`.
fn offline_sale(c: &Chain, seller: MemberId, buyer: MemberId, amount: f64, pass_epoch: u64) -> Tx {
    let top = c.st.members[&buyer].count.top();
    Tx::Sale {
        seller: Party::Member(seller),
        buyer: Party::Member(buyer),
        amount,
        maturity_epochs: MATURITY,
        arb: None,
        offline: Some(OfflineTerms { pass_epoch, stretch: Stretch { lo: top, hi: top } }),
    }
}

/// **A purchase signed under a pass with the key a later rotation retired is
/// booked.** Member 1 registers guardians 2 and 3 under the shortest window,
/// is read a pass, and buys 80.00 from member 4 with no node answering,
/// signing with the key it holds. In the same epoch its guardians ask to move
/// it onto a new key; the window runs out and the rotation is finalized. Member
/// 4 reaches a node in the last epoch the ledger takes the purchase in: the
/// key the buyer signed with was the account's when its pass was read, so the
/// purchase is booked and member 4 holds its IOU.
///
/// Fails today: a retired key signs nothing (`Member::has_key` reads the
/// live keys alone), and the purchase is refused for want of the buyer's
/// signature (`ET-MEM-003`).
///
/// Mutation that bites: read the buyer's live keys alone in
/// `apply::signs_as_buyer`; the purchase is refused `ET-MEM-003`.
#[test]
fn a_purchase_signed_under_a_pass_with_a_key_a_later_rotation_retired_is_booked() {
    let mut c = Chain::founded(1, 4);
    for m in 1..=4 {
        c.back(0, m, SEED);
    }
    let (old, fresh) = (key(1), stranger_key(9));
    c.ok(Tx::RegisterGuardians { member: 1, guardians: vec![2, 3], threshold: 2, veto_window_epochs: 30 }, &[old]);
    let pass_epoch = c.st.epoch;
    let last = pass_epoch + edet_state::count::OFFLINE_WINDOW_EPOCHS;
    let tx = offline_sale(&c, 4, 1, 80.0, pass_epoch);
    let held = c.tx_id();
    c.ok(Tx::RotateRequest { member: 1, new_keys: vec![fresh] }, &[key(2), key(3), fresh]);
    c.goto(pass_epoch + 30);
    c.ok(Tx::RotateFinalize { member: 1 }, &[]);
    assert_eq!(c.st.members[&1].retired_keys, vec![old], "fixture: the key the buyer signed with is retired");

    c.goto(last);
    let row = c.st.next_contract;
    assert_eq!(c.apply_raw(tx, held, last, &[old, key(4)]), Ok(()), "booked in the last epoch of its window");
    let r = &c.st.contracts[&row];
    assert_eq!((r.debtor, r.creditor, r.uncovered), (1, 4, State::to_minor(80.0)), "the seller holds its IOU");
}

/// **A retired key signs no purchase but the one its pass covers.** As above,
/// member 1's key is retired by a rotation its guardians asked for in the
/// epoch its pass was read. Whoever still holds the key, the thief a rotation
/// answers, cannot use it for anything else: an offline purchase naming a pass
/// read after the rotation was asked for, an online purchase, and a sale with
/// the account as seller are all refused for want of the account's signature
/// (`ET-MEM-003`), and the block rule says so too.
///
/// Mutation that bites: drop the clause on the pass's epoch in
/// `Member::signs_under_pass`; the purchase under the later pass is booked.
#[test]
fn a_retired_key_signs_no_purchase_but_the_one_its_pass_covers() {
    let mut c = Chain::founded(1, 4);
    for m in 1..=4 {
        c.back(0, m, SEED);
    }
    let (old, fresh) = (key(1), stranger_key(9));
    c.ok(Tx::RegisterGuardians { member: 1, guardians: vec![2, 3], threshold: 2, veto_window_epochs: 30 }, &[old]);
    let asked = c.st.epoch;
    c.ok(Tx::RotateRequest { member: 1, new_keys: vec![fresh] }, &[key(2), key(3), fresh]);
    c.goto(asked + 30);
    c.ok(Tx::RotateFinalize { member: 1 }, &[]);
    let opened = c.st.members[&1]
        .last_rotation
        .as_ref()
        .map(|r| (r.opened_epoch, r.retired.clone()));
    assert_eq!(opened, Some((asked, vec![old])), "the rotation is kept with the keys it retired");

    // Each offline one carried no longer than an offline purchase may be, so
    // that the window is not the reason it is refused.
    let sent = |c: &mut Chain, tx: Tx, pass_epoch: u64| {
        let id = c.tx_id();
        c.apply_raw(tx, id, pass_epoch + edet_state::count::OFFLINE_WINDOW_EPOCHS, &[old, key(4)])
    };
    let later = offline_sale(&c, 4, 1, 80.0, asked + 1);
    assert!(!edet_state::authorises(&c.st, &later, &[old, key(4)]), "the block rule refuses it");
    assert_eq!(sent(&mut c, later, asked + 1), Err(Error(ET_MEM_NOT_SIGNER)));
    let online = Tx::Sale {
        seller: Party::Member(4),
        buyer: Party::Member(1),
        amount: 80.0,
        maturity_epochs: MATURITY,
        arb: None,
        offline: None,
    };
    c.err(online, &[old, key(4)], ET_MEM_NOT_SIGNER);
    let selling = offline_sale(&c, 1, 4, 80.0, asked);
    assert_eq!(sent(&mut c, selling, asked), Err(Error(ET_MEM_NOT_SIGNER)));
    let covered = offline_sale(&c, 4, 1, 80.0, asked);
    assert!(edet_state::authorises(&c.st, &covered, &[old, key(4)]), "the one its pass covers");
}

/// **The audit holds a last rotation to the account it moved**: asked for no
/// later than the epoch the ledger stands at, and naming only keys the
/// account retired.
///
/// Mutation that bites: drop the `last_rotation` clause from
/// `invariants::wait_row`; both doctored states pass the audit.
#[test]
fn the_audit_holds_a_last_rotation_to_the_keys_its_account_retired() {
    let mut c = Chain::founded(1, 3);
    for m in 1..=3 {
        c.back(0, m, SEED);
    }
    rotate(&mut c, 1, key(1), [2, 3], stranger_key(9));
    audit(&c.st).expect("a rotation audits clean");

    let mut st = c.st.clone();
    st.members
        .get_mut(&1)
        .unwrap()
        .last_rotation
        .as_mut()
        .unwrap()
        .retired
        .push(key(2));
    assert!(audit(&st).is_err(), "a key the account never retired");

    let mut st = c.st.clone();
    st.members.get_mut(&1).unwrap().last_rotation.as_mut().unwrap().opened_epoch = st.epoch + 1;
    assert!(audit(&st).is_err(), "a rotation asked for in the future");
}
