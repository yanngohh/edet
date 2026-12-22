//! Tests of the pass's view: who is issued one, what it states, and the member's own
//! count beside it on its detail.

use std::collections::BTreeMap;

use edet_state::count::{round_down, Figures};
use edet_state::types::{Count, MemberStatus, Recorded};

use crate::serve::core::NodeCore;
use crate::serve::views::members::member;
use crate::serve::views::{pass_draft, PassRefusal};

/// A sealed ledger in which member 0 is backed for 1,000.00 by member 1, its
/// count recorded from 300.00 to 400.00 under a pass read in epoch 0, the
/// 300.00 below it held for offline promises not yet ordered. Member 3 validates; member 2 is a bystander.
fn counted() -> edet_state::State {
    let key = |i: u8| crate::block::pubkey_of(&crate::block::dev_secret(i));
    let mut st = edet_state::State::default();
    for i in 0..4u8 {
        st.add_seed_member(vec![key(i)], 25_000.0).expect("founder");
    }
    st.set_consensus_key(3, [0xC3u8; 32]).expect("consensus key");
    st.set_genesis_validator(3, 1).expect("member 3 validates");
    st.params.seal_amounts = 1.0;
    st.place_stake(1, 0, 1_000.0);
    st.begin_block(60);
    st.members.get_mut(&0).expect("member 0").count =
        Count { settled: 0, stretches: BTreeMap::from([(30_000, Recorded { hi: 40_000, pass_epoch: 0 })]) };
    st
}

/// **The member alone reads its own count, with the ceiling a pass read now
/// would state**: the floor, the top, what is held below it and the ceiling
/// the cut reaches, positions in minor units. Another member, a validator and
/// an anonymous caller are served none of it; a pending exit is the member's
/// and a validator's to read.
///
/// Mutations that bite: serve `count` on `own_access` in
/// `disclose::member_view` (the validator reads it); read the ceiling off the
/// sealed capacity rather than the raw cut in `MemberDetail::finish` (the
/// ceiling moves).
#[test]
fn the_member_alone_reads_its_count_and_the_ceiling_a_pass_would_state() {
    let st = counted();
    let cut = st.capacity_raw_minor(0);
    assert!(cut > 30_000, "fixture: a cut past what is held ({cut})");
    let core = NodeCore::new(0, st);

    let mine = member(&core, 0, Some(0));
    let want_ceiling = 40_000 + round_down(cut - 30_000);
    assert_eq!(
        mine["count"],
        serde_json::json!({ "floor": 0, "top": 40_000, "held": 30_000, "ceiling": want_ceiling }),
        "{mine}"
    );
    assert_eq!(mine["exit_at"], serde_json::Value::Null, "no exit pending, and the member reads so");
    for viewer in [Some(2), Some(3), None] {
        let v = member(&core, 0, viewer);
        assert!(v.get("count").is_none(), "{viewer:?} reads no count: {v}");
    }
    assert!(member(&core, 0, Some(3)).get("exit_at").is_some(), "a validator reads a pending exit");
    assert!(member(&core, 0, Some(2)).get("exit_at").is_none(), "a bystander does not");
}

/// **A pass is issued to an active member with no exit pending, on its own
/// read, and states the ledger as it stands**: the keys, the epoch, the pass
/// life the dial names, the top and the ceiling of the cut it is given.
///
/// Mutations that bite: drop the `ExitPending` refusal in `pass_draft` (a
/// member that asked to leave is issued a pass the wait may not outlast);
/// read `good_until` off the kernel's longest life rather than the dial.
#[test]
fn a_pass_is_issued_to_an_active_member_with_no_exit_pending_on_its_own_read() {
    let mut st = counted();
    st.params.pass_life = 5.0;
    let pass = pass_draft(&st, 0, Some(0)).expect("a pass").finish(90_000);
    assert_eq!(pass.member, 0);
    assert_eq!(pass.keys, st.members[&0].keys);
    assert_eq!((pass.read_epoch, pass.good_until), (st.epoch, st.epoch + 5), "the dial's life");
    assert_eq!((pass.top, pass.ceiling), (40_000, 40_000 + round_down(60_000)));
    assert_eq!(pass.chain_id, st.chain_id);

    assert_eq!(pass_draft(&st, 0, Some(2)).err(), Some(PassRefusal::NotOwn), "another member");
    assert_eq!(pass_draft(&st, 0, Some(3)).err(), Some(PassRefusal::NotOwn), "a validator");
    assert_eq!(pass_draft(&st, 0, None).err(), Some(PassRefusal::NotOwn), "nobody");

    let mut leaving = st.clone();
    leaving.members.get_mut(&0).expect("member 0").exit_at = Some(st.epoch + 38);
    assert_eq!(pass_draft(&leaving, 0, Some(0)).err(), Some(PassRefusal::ExitPending));
    let mut suspended = st.clone();
    suspended.members.get_mut(&0).expect("member 0").status = MemberStatus::Suspended;
    assert_eq!(pass_draft(&suspended, 0, Some(0)).err(), Some(PassRefusal::NotActive));
    let mut exited = st;
    exited.members.get_mut(&0).expect("member 0").status = MemberStatus::Exited;
    assert_eq!(pass_draft(&exited, 0, Some(0)).err(), Some(PassRefusal::NotActive));
}

/// **Validators reading cuts a little apart sign the same pass**: a
/// neighbour's draw that moves the member's cut by less than its step leaves
/// the bytes as they were, and one that crosses a step changes the ceiling,
/// never by more than an eighth.
///
/// Mutation that bites: state the allowance exactly in `Figures::ceiling`
/// (no `round_down`); the two validators' bytes differ.
#[test]
fn validators_reading_cuts_a_little_apart_sign_the_same_pass() {
    let st = counted();
    let at = |cut: u64| pass_draft(&st, 0, Some(0)).expect("a pass").finish(cut).to_bytes();
    // A cut of 1,000.00 less the 300.00 held: 700.00, whose step is 81.92.
    assert_eq!(at(100_000), at(99_000), "a draw of 10.00 moves no step");
    assert_eq!(at(100_000), at(96_000), "nor one of 40.00");
    assert_ne!(at(100_000), at(105_000), "a cut that crossed a step");
    for cut in [30_001u64, 31_000, 77_777, 100_000, 1 << 40] {
        let ceiling = Figures { floor: 0, top: 40_000, held: 30_000 }.ceiling(cut);
        let exact = 40_000 + (cut - 30_000);
        assert!(ceiling <= exact && (exact - ceiling) * 8 <= cut - 30_000, "{cut}: {ceiling} against {exact}");
    }
}

/// **No pass is issued to a row the ledger found empty, nor to a member a
/// guardian rotation waits on.** A row found empty is retired a whole exit
/// delay later, so a pass issued to it could carry a purchase past the row;
/// a pass issued while a rotation waits would name keys the rotation retires
/// before the purchases under it arrive, and the ledger takes a retired key's
/// signature only under a pass read no later than the epoch the rotation was
/// asked for in. Each is answered with its own sentence.
///
/// Mutations that bite: drop the `Empty` refusal in `pass_draft` (the marked
/// row is issued a pass); drop the `RotationPending` refusal (the member is
/// issued a pass naming the keys the rotation retires).
#[test]
fn no_pass_is_issued_to_a_row_found_empty_or_while_a_rotation_waits() {
    let st = counted();
    assert!(pass_draft(&st, 0, Some(0)).is_ok(), "fixture: the member is issued a pass");
    let mut empty = st.clone();
    empty.members.get_mut(&0).expect("member 0").empty_since = Some(st.epoch);
    assert_eq!(pass_draft(&empty, 0, Some(0)).err(), Some(PassRefusal::Empty));
    let mut rotating = st;
    rotating.members.get_mut(&0).expect("member 0").pending_rotation =
        Some(edet_state::types::PendingRotation { new_keys: vec![[0xA7; 32]], opened_epoch: rotating.epoch });
    assert_eq!(pass_draft(&rotating, 0, Some(0)).err(), Some(PassRefusal::RotationPending));
    assert_ne!(PassRefusal::Empty.say(), PassRefusal::RotationPending.say(), "each its own sentence");
}
