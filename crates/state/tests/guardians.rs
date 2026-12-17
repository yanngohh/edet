//! **A seed member's guardians are seed members.** A threshold of guardians
//! rotates a member's keys, which is to act for the member; a seed member's
//! acts carry the community's weight — its seed votes, and its declaration
//! stands behind others — so the electorate stays a listed set: nobody
//! outside the roll of seed members holds a threshold over a seat on it, and
//! a guardian who is not on the roll when a rotation is asked for counts for
//! nothing (`apply::register_guardians`, `apply::rotate_request`).
//!
//! Restricted rather than refused: a seed member recovers a lost key the way
//! anybody does, through guardians it chose, chosen among its peers.

mod common;
use common::*;
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

/// A seed member's guardian set names seed members only, refused otherwise;
/// a member that declares no seed names whom it likes.
///
/// Mutation that bites: drop the roll check in `register_guardians`; the
/// founder names two ordinary members.
#[test]
fn a_seed_members_guardians_are_seed_members() {
    let mut c = Chain::founded(3, 2);
    // Backed, so that the ordinary member has a write budget of its own.
    c.back(0, 3, 500.0);
    c.err(
        Tx::RegisterGuardians { member: 0, guardians: vec![3, 4], threshold: 2, veto_window_epochs: 30 },
        &[key(0)],
        ET_ROT_SEED_GUARDIANS,
    );
    c.err(
        Tx::RegisterGuardians { member: 0, guardians: vec![1, 3], threshold: 2, veto_window_epochs: 30 },
        &[key(0)],
        ET_ROT_SEED_GUARDIANS,
    );
    assert!(c.st.members[&0].guardian.is_none(), "nothing was written on the way to the refusal");
    c.ok(Tx::RegisterGuardians { member: 0, guardians: vec![1, 2], threshold: 2, veto_window_epochs: 30 }, &[key(0)]);
    // A member that declares no seed names whom it likes, seed members included.
    c.ok(Tx::RegisterGuardians { member: 3, guardians: vec![4, 1], threshold: 2, veto_window_epochs: 30 }, &[key(3)]);
}

/// **A guardian counts for a seed member only while it is on the roll.** A
/// member that named ordinary guardians and then declared a seed keeps its
/// set, and a rotation their signatures ask for is short of the threshold
/// until the set is seed members' again.
///
/// Mutation that bites: count every signing guardian in `rotate_request`
/// whatever the member declares; the two ordinary members rotate a seed
/// member's keys.
#[test]
fn a_guardian_off_the_roll_counts_for_nothing_on_a_seed_member() {
    let mut c = Chain::founded(3, 3);
    let (m, g1, g2) = (3u64, 4u64, 5u64);
    for x in [m, g1, g2] {
        c.back(0, x, 500.0);
    }
    c.ok(
        Tx::RegisterGuardians { member: m, guardians: vec![g1, g2], threshold: 2, veto_window_epochs: 30 },
        &[key(m as usize)],
    );
    // The member is admitted to the roll by a ceremony.
    let amount = (edet_state::seed::headroom(&c.st) / 2.0 * 100.0).floor() / 100.0;
    assert!(amount > 1.0, "the amendment must be worth a row: {amount}");
    let proposal = c.st.next_proposal;
    c.ok(Tx::Propose { author: m, kind: ProposalKind::SeedAmendment { amount } }, &[key(m as usize)]);
    for u in [0u64, 1, 2] {
        if c.st.seed_members.contains_key(&m) {
            break;
        }
        c.ok(Tx::Assent { member: u, proposal }, &[key(u as usize)]);
    }
    assert!(c.st.seed_members.contains_key(&m), "the ceremony seated the member on the roll");

    let fresh: Key = [0xC1; 32];
    c.err(
        Tx::RotateRequest { member: m, new_keys: vec![fresh] },
        &[key(g1 as usize), key(g2 as usize)],
        ET_ROT_THRESHOLD,
    );
    assert!(c.st.members[&m].pending_rotation.is_none());
    // Named again among its peers, the member is recoverable as anybody is.
    c.ok(
        Tx::RegisterGuardians { member: m, guardians: vec![0, 1], threshold: 2, veto_window_epochs: 30 },
        &[key(m as usize)],
    );
    c.ok(Tx::RotateRequest { member: m, new_keys: vec![fresh] }, &[key(0), key(1), fresh]);
}

/// Founders 0..3, seed member 0 with guardians 1 and 2 at threshold 2, and an
/// IOU of 100 that seed member 3 owes it.
fn creditor_with_guardians() -> (Chain, ContractId) {
    let mut c = Chain::founded(4, 0);
    c.ok(Tx::RegisterGuardians { member: 0, guardians: vec![1, 2], threshold: 2, veto_window_epochs: 30 }, &[key(0)]);
    let iou = c.lend(0, 3, 100.0);
    assert_eq!(c.st.edges.get(&(0, 3)).copied().unwrap_or(0), 0, "an IOU alone stakes nobody");
    (c, iou)
}

/// **A creditor's guardians do not sign its repayment; they rotate its key,
/// and the new key signs.** A repayment in kind is a discharge, authorised by
/// the party who loses if it is wrong, and that is the creditor. A threshold
/// of its guardians recovers a lost key, which waits out the creditor's veto
/// window, and the new key then signs the repayment and stakes the debtor on
/// the row's whole repayment, as the creditor's signature always has. A
/// debtor is never left unable to pay meanwhile: every receipt pays its
/// receiver's debts, the IOU among them. Signed by the creditor and its
/// guardians both, the creditor signed.
///
/// Mutation that bites: let a threshold of the buyer's guardians stand for
/// the buyer in `sale::repay` and `apply::authorises`; the guardians'
/// repayment discharges the IOU.
#[test]
fn a_creditors_guardians_rotate_its_key_and_do_not_sign_its_repayment() {
    let (mut c, iou) = creditor_with_guardians();
    let cure = Tx::repayment(3, 0, 60.0);
    assert!(!edet_state::authorises(&c.st, &cure, &[key(3), key(1), key(2)]), "the guardians are not the creditor");
    c.err(cure, &[key(3), key(1), key(2)], ET_MEM_NOT_SIGNER);
    assert_eq!(c.outstanding(iou), 100.0, "and nothing was discharged");

    // The guardians rotate the creditor's key; past the window, the new key
    // signs the repayment, and the creditor stakes the debtor on it.
    let fresh: Key = [0xC7; 32];
    c.ok(Tx::RotateRequest { member: 0, new_keys: vec![fresh] }, &[key(1), key(2), fresh]);
    let at = c.st.epoch + 31;
    c.goto(at);
    c.ok(Tx::RotateFinalize { member: 0 }, &[]);
    c.ok(Tx::repayment(3, 0, 100.0), &[key(3), fresh]);
    assert_eq!(c.st.contracts[&iou].status, ContractStatus::Cured, "the row, fallen due during the window, is cured");
    assert_eq!(
        c.st.edges.get(&(0, 3)).copied().unwrap_or(0),
        State::to_minor(100.0),
        "the creditor's new key signed, and stakes on the whole row"
    );

    // Signed by the creditor and its guardians both, the creditor signed.
    let (mut c, _) = creditor_with_guardians();
    c.ok(Tx::repayment(3, 0, 100.0), &[key(3), key(0), key(1), key(2)]);
    assert_eq!(c.st.edges.get(&(0, 3)).copied().unwrap_or(0), State::to_minor(100.0));
}

/// **A threshold is met by distinct guardians.** The set is what is stored and
/// what a rotation counts, so the threshold is checked against the set: a
/// guardian named twice is one guardian, and `[G, G]` at threshold two is a
/// set no rotation can ever meet, refused where it is registered.
///
/// Mutation that bites: check `guardians.len()` of the list as sent, before it
/// is collected into the set; `[g, g]` at threshold two is stored.
#[test]
fn a_guardian_named_twice_is_one_guardian() {
    let mut c = Chain::founded(3, 2);
    c.back(0, 3, 500.0);
    c.err(
        Tx::RegisterGuardians { member: 3, guardians: vec![1, 1], threshold: 2, veto_window_epochs: 30 },
        &[key(3)],
        ET_ROT_THRESHOLD,
    );
    c.err(
        Tx::RegisterGuardians { member: 3, guardians: vec![1, 2, 1], threshold: 3, veto_window_epochs: 30 },
        &[key(3)],
        ET_ROT_THRESHOLD,
    );
    assert!(c.st.members[&3].guardian.is_none(), "nothing was written on the way to the refusal");
    // Distinct guardians enough: the repeat is one entry of the stored set.
    c.ok(
        Tx::RegisterGuardians { member: 3, guardians: vec![1, 2, 1], threshold: 2, veto_window_epochs: 30 },
        &[key(3)],
    );
    let stored = &c.st.members[&3].guardian.as_ref().expect("registered").guardians;
    assert_eq!(stored.len(), 2, "the set holds each guardian once");
}

/// **Whether a key is spoken for is answered by the claimed-keys index as by
/// the walk over every member**, over random states: a seeded walk of
/// consensus-key registrations and retirements, guardian sets, rotation
/// requests, vetoes and finalizes, epoch boundaries and a trip through the
/// encoding (which leaves the index stale), each followed by the question for
/// every key the walk can name, asked both ways. The driver holds the index to
/// cover every holder after each transition (`journal::ClaimedKeys::
/// index_covers`), and the state roots do not move (`just swarm-pin`): the
/// index is not in the encoding.
///
/// Mutation that bites: drop the note `RotateRequest` or `SetConsensusKey`
/// makes (`apply::rotate_request`, `apply::set_consensus_key`); a parked or
/// registered key reads as free until the next boundary, and the walk finds it.
#[test]
fn whether_a_key_is_spoken_for_is_answered_by_the_index_as_by_the_walk() {
    use edet_swarm::rng::Rng;
    for seed in 1..=6u64 {
        let mut rng = Rng::seeded(seed);
        let mut pick = |n: u64| (rng.next() % n) as usize;
        let mut c = Chain::founded(4, 4);
        for m in 4..8 {
            c.back(0, m, 500.0);
        }
        let probes: Vec<Key> = (0..8)
            .map(key)
            .chain((0..10).map(consensus_key))
            .chain((0..16).map(stranger_key))
            .collect();
        for step in 0..400 {
            let m = pick(8) as MemberId;
            let signer = |c: &Chain, id: MemberId| c.st.members.get(&id).and_then(|r| r.keys.first().copied());
            let Some(own) = signer(&c, m) else { continue };
            let _ = match pick(9) {
                0 | 1 => {
                    let tx = c.set_key(m, pick(10));
                    c.apply(tx, &[own])
                }
                2 => c.apply(Chain::clear_key(m), &[own]),
                3 => {
                    let (a, b) = (pick(4) as MemberId, pick(4) as MemberId);
                    let tx = Tx::RegisterGuardians {
                        member: m,
                        guardians: vec![a, b],
                        threshold: 2,
                        veto_window_epochs: 30,
                    };
                    c.apply(tx, &[own])
                }
                4 | 5 => {
                    let fresh = stranger_key(pick(16) as u8);
                    let mut signers: Vec<Key> = c.st.members[&m]
                        .guardian
                        .iter()
                        .flat_map(|g| g.guardians.iter().copied())
                        .filter_map(|g| signer(&c, g))
                        .collect();
                    signers.push(fresh);
                    c.apply(Tx::RotateRequest { member: m, new_keys: vec![fresh] }, &signers)
                }
                6 => c.apply(Tx::RotateVeto { member: m }, &[own]),
                7 => c.apply(Tx::RotateFinalize { member: m }, &[]),
                _ => {
                    if pick(4) == 0 {
                        // Off the wire the index is stale until a block rebuilds it.
                        let bytes = edet_state::codec::encode(&c.st).expect("encode");
                        c.0.st = edet_state::codec::decode(&bytes).expect("decode");
                        assert!(!c.st.claimed.is_indexed(), "seed {seed} step {step}: stale off the wire");
                    } else {
                        let next = c.st.epoch + 1 + pick(40) as u64;
                        c.goto(next);
                        assert!(c.st.claimed.is_indexed(), "seed {seed} step {step}: a boundary rebuilds it");
                    }
                    Ok(())
                }
            };
            for k in &probes {
                assert_eq!(
                    c.st.key_claimed(k),
                    c.st.key_claimed_by_walk(k),
                    "seed {seed} step {step}: key {:02x?}",
                    &k[..4]
                );
            }
        }
        let parked = c.st.members.values().filter(|r| r.pending_rotation.is_some()).count();
        let registered = c.st.members.values().filter(|r| r.consensus_key.is_some()).count();
        assert!(parked + registered > 0, "seed {seed}: the walk reached the states it is about");
    }
}
