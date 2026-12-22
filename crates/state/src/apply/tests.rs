//! Tests of the transitions: the validator floor on exit, and the retire sweep against its
//! frozen oracle.

use std::collections::{BTreeMap, BTreeSet};

use edet_kernel::constants as k;

use crate::errors::*;
use crate::state::State;
use crate::types::*;

use super::cranks::{retire_empty_rows, retire_row};
use super::membership::guaranteeing;
use super::*;

mod min_validators_tests {
    use super::*;

    /// `id` asked to leave and its wait has run out: the next `exit` is the
    /// second act, on today's checks.
    fn exit_due(st: &mut State, id: MemberId) {
        let now = st.epoch;
        st.members.get_mut(&id).expect("a member").exit_at = Some(now);
    }

    /// `exit` is unilateral (no governance, no other signer) — the
    /// sharpest of the three removal paths, since a single member can drive
    /// it alone. Refused rather than silently applied when the exiting
    /// member is the last validator standing.
    #[test]
    fn exit_refuses_to_remove_the_last_validator() {
        let mut st = State::default();
        let key = [7u8; 32];
        // Ordering the chain and funding it are two roles, and this test needs
        // the validator one: a seed member is refused an exit earlier, by the
        // seed floor, before the validator floor is ever reached.
        st.add_seed_member(vec![[9u8; 32]], 2500.0).expect("founding seed member");
        let id = st.new_account(vec![key]);
        st.set_consensus_key(id, {
            let mut k = [0xC0u8; 32];
            k[0] = id as u8;
            k
        })
        .expect("consensus key");
        st.set_genesis_validator(id, 1).expect("genesis validator");

        exit_due(&mut st, id);
        let err = exit(&mut st, id, &[key]).expect_err("PROVEN: draining the last validator must be refused");
        assert_eq!(err, Error(ET_VAL_LAST_VALIDATOR));
        assert!(st.validators.contains_key(&id), "the set must stay untouched, not emptied then rejected");
    }

    /// The other floor, and the one that is new: leaving the community and
    /// leaving the SEED MEMBER role are two acts, and the second has a floor
    /// the first must not be able to jump. A member walking out while credit
    /// stands on their seed would break the cut bound by exactly the §Stability
    /// route, through a transition that never mentions seed at all.
    #[test]
    fn exit_refuses_a_member_still_carrying_a_declared_seed() {
        let mut st = State::default();
        let key = [7u8; 32];
        let id = st.add_seed_member(vec![key], 2500.0).expect("founding seed member");
        exit_due(&mut st, id);
        let err = exit(&mut st, id, &[key]).expect_err("PROVEN: a seed member may not simply leave");
        assert_eq!(err, Error(ET_SED_STILL_DECLARED));
        assert_eq!(st.seed_members.get(&id), Some(&250_000), "the seed must stay, not be dropped then refused");

        // Withdrawing first is the way out, and it is legal because nothing
        // is drawn through them.
        assert_eq!(st.seed_floor(id), 0);
        declare_seed(&mut st, id, 0.0, &[key]).expect("nothing is committed, so the floor is zero");
        assert!(!st.seed_members.contains_key(&id));
    }

    /// **The guarantor guard answers the same off a stale index.** `apply`
    /// rebuilds the contract book's index before every transition
    /// (`State::begin_block`, ahead of its same-timestamp return), so a guarded
    /// `Exit` reads it fresh; but the answer must not depend on how the book
    /// happened to be held in memory, since a replica restored from a snapshot
    /// and one that replayed hold it differently. A book marked stale refuses
    /// by a walk of its rows, and a fresh one by the index, alike.
    ///
    /// Mutation that bites: `None => false` for the stale branch of the guard
    /// in `exit`; a guarantor leaves while its row stands.
    #[test]
    fn exit_refuses_a_guarantor_off_a_stale_index_as_off_a_fresh_one() {
        let mut st = State::default();
        let (inviter_key, invitee_key) = ([7u8; 32], [8u8; 32]);
        st.add_seed_member(vec![[9u8; 32]], 2500.0).expect("founding seed member");
        let inviter = st.new_account(vec![inviter_key]);
        let invitee = st.new_account(vec![invitee_key]);
        let today = st.epoch;
        let row = open_obligation(&mut st, invitee, inviter, 100, today + 30, None, None, today, Owed::Purchase)
            .expect("a row on the invitee");
        // Named off the index and the index marked stale, as a pass over every
        // row leaves it: only a walk of the rows can find the guarantee.
        st.contracts.get_mut(&row).expect("the row").guarantor = Some(inviter);
        st.contracts.values_mut().for_each(|_| ());
        assert!(st.contracts.guarantor_rows().is_none(), "the index is stale");
        exit_due(&mut st, inviter);
        let refused = exit(&mut st, inviter, &[inviter_key]);
        assert_eq!(refused, Err(Error(ET_SED_GUARANTOR)), "a walk of the rows finds the guarantee");
        st.contracts.reindex();
        assert!(st.contracts.guarantor_rows().is_some_and(|mut ids| ids.any(|id| id == row)));
        assert_eq!(exit(&mut st, inviter, &[inviter_key]), Err(Error(ET_SED_GUARANTOR)), "and the index does");
        assert_eq!(st.members[&inviter].status, MemberStatus::Active, "a refused exit leaves the row as it was");
    }
}

mod retire_oracle_tests {
    use super::*;
    use crate::types::{Contract, ContractStatus, GuardianConfig, Owed, Seat, Stood};

    /// **The sweep as it stood before it read its candidates first**, frozen:
    /// `retire_empty_rows` copied whole, renamed and nothing else, but for
    /// what it does with the rows it finds empty, which is the rule as it
    /// stands (an active row marked, and retired a whole exit delay after its
    /// mark; a mark cleared on a row no longer empty), and is not what the
    /// walk it checks reads.
    fn frozen_retire_empty_rows(state: &mut State) {
        let epoch = state.epoch;
        let floor = State::to_minor(state.params.v_base * crate::bond::ESTABLISHED_FRACTION);
        let mut named: BTreeSet<MemberId> = BTreeSet::new();
        // The stakes under the floor, by each end they name: what a retired row
        // takes out of the graph with it.
        let mut faint: BTreeMap<MemberId, Vec<(usize, usize)>> = BTreeMap::new();
        for (&(c, d), &w) in state.edges.iter() {
            if w >= floor || state.reserved.get(&(c, d)).is_some_and(|&r| r > 0) {
                named.insert(c as MemberId);
                named.insert(d as MemberId);
            } else {
                faint.entry(c as MemberId).or_default().push((c, d));
                faint.entry(d as MemberId).or_default().push((c, d));
            }
        }
        for c in state.contracts.values() {
            named.insert(c.debtor);
            named.insert(c.creditor);
            // The member standing behind a newcomer's first purchase, until the
            // row closes or the loss lands on it.
            if let Some(g) = guaranteeing(c) {
                named.insert(g);
            }
            if let Some(a) = &c.arb {
                named.extend(a.arbiters.iter().copied());
                // The parties the panel binds, which a subrogated row's own no
                // longer name: an award is minted between them at the window's
                // close, and a party retired before then would be a claim on a
                // row that is gone.
                named.insert(a.debtor);
                named.insert(a.creditor);
            }
        }
        // A corridor's row is never retired (below), and neither is the sender of a
        // send still in flight, whose refund the row pays.
        named.extend(crate::corridor::named_members(state));
        for p in state.proposals.values() {
            named.insert(p.author);
            named.extend(p.assents.iter().copied());
            match p.kind {
                ProposalKind::Suspend { member }
                | ProposalKind::Unsuspend { member }
                | ProposalKind::ValidatorPower { member, .. } => {
                    named.insert(member);
                }
                _ => {}
            }
        }
        for m in state.members.values() {
            if let Some(g) = &m.guardian {
                named.extend(g.guardians.iter().copied());
            }
            // A row that sponsors a live seat is not empty: the seat names its
            // sponsor for the life of the row it bought, and invariant 7 asks that
            // a sponsor be a member. Retiring the sponsor first would orphan the
            // seat and halt every node at this very sweep.
            if let Some(seat) = &m.seat {
                named.insert(seat.sponsor);
                // And the member standing behind the row's first purchase, while
                // the window is open: the audit holds it to a member.
                if let Some(stood) = seat.stood {
                    named.insert(stood.by);
                }
            }
        }
        let empty: Vec<MemberId> = state
            .members
            .values()
            .filter(|m| matches!(m.status, MemberStatus::Active | MemberStatus::Exited))
            .filter(|m| epoch > horizon(m.joined_epoch, k::ROW_RETENTION_EPOCHS))
            .filter(|m| !named.contains(&m.id))
            // A corridor row is the registry's, whatever it holds.
            .filter(|m| m.corridor.is_none())
            .filter(|m| {
                m.debt_out == 0
                    && m.pos == 0
                    && m.rep.open_default == 0
                    && m.bond_enc() == 0
                    && m.pending_rotation.is_none()
                    // A tally is what the levy owes the row back: a holder the
                    // levy wiped to zero holds nothing and is named by nothing,
                    // and the hand-back pays only members it can find.
                    && m.levied == 0
                    // **A row that rotated keeps the keys it rotated from**, each
                    // claimed by it for good: retired, the row would free them
                    // for a later seating, and the holder of one — the thief a
                    // rotation answers — would take the account's address back.
                    && m.retired_keys.is_empty()
            })
            .filter(|m| {
                !state.forfeit_reserve.contains_key(&m.id)
                    && !state.seed_members.contains_key(&m.id)
                    && !state.validators.contains_key(&m.id)
            })
            .map(|m| m.id)
            .collect();
        let marked: Vec<MemberId> = state
            .members
            .values()
            .filter(|m| m.empty_since.is_some())
            .map(|m| m.id)
            .collect();
        for id in marked {
            if !empty.contains(&id) {
                state.members.get_mut(&id).expect("marked").empty_since = None;
            }
        }
        for id in empty {
            let m = state.members.get_mut(&id).expect("empty");
            let due = match (m.status, m.empty_since) {
                (MemberStatus::Exited, _) => true,
                (_, Some(at)) => epoch >= horizon(at, crate::sale::count::EXIT_DELAY_EPOCHS),
                (_, None) => {
                    m.empty_since = Some(epoch);
                    false
                }
            };
            if due {
                let stakes = faint.remove(&id).unwrap_or_default();
                retire_row(state, id, &stakes);
            }
        }
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    /// A random ledger at a random day: rows of every age, some empty and
    /// some holding something of their own, stakes on both sides of the
    /// establishment floor, reserved and not, rows named by obligations, a
    /// guarantee, a panel, guardians and a seat, support listed both ways, a
    /// self-stake now and then, and the debtor-side index fresh or stale.
    fn ledger(rng: &mut Rng) -> State {
        let mut st = State::default();
        let n = 4 + rng.below(40) as usize;
        for i in 0..n {
            let mut key = [0u8; 32];
            key[..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
            st.new_account(vec![key]);
        }
        st.epoch = k::ROW_RETENTION_EPOCHS + rng.below(3 * k::ROW_RETENTION_EPOCHS);
        let floor = State::to_minor(st.params.v_base * crate::bond::ESTABLISHED_FRACTION);
        for id in 0..n as MemberId {
            let joined = rng.below(st.epoch + 1);
            let pick = rng.below(16);
            let m = st.members.get_mut(&id).expect("seated");
            m.joined_epoch = joined;
            match pick {
                0 => m.debt_out = 1,
                1 => m.pos = 1,
                2 => m.rep.open_default = 1,
                3 => {
                    m.bonds.insert(5, 1);
                }
                4 => m.levied = 1,
                5 => m.status = MemberStatus::Suspended,
                6 => m.status = MemberStatus::Exited,
                7 => m.retired_keys.push([0xEE; 32]),
                _ => {}
            }
            // Found empty at an earlier sweep, some a whole exit delay ago.
            if rng.below(3) != 0 {
                m.empty_since = Some(st.epoch - rng.below(2 * crate::sale::count::EXIT_DELAY_EPOCHS));
            }
        }
        for _ in 0..rng.below(4 * n as u64) {
            let (c, d) = (rng.below(n as u64) as usize, rng.below(n as u64) as usize);
            if c == d && rng.below(8) != 0 {
                continue;
            }
            let w = match rng.below(3) {
                0 => floor + rng.below(1_000),
                _ => 1 + rng.below(floor.max(2) - 1),
            };
            st.edges.insert((c, d), w);
            if rng.below(6) == 0 {
                st.reserved.insert((c, d), 1 + rng.below(w));
            }
        }
        for _ in 0..rng.below(4) {
            let (a, b) = (rng.below(n as u64), rng.below(n as u64));
            let id = st.next_contract;
            st.next_contract += 1;
            st.contracts.insert(
                id,
                Contract {
                    id,
                    debtor: a,
                    creditor: b,
                    outstanding: 0,
                    original: 1,
                    maturity_epoch: st.epoch,
                    status: ContractStatus::Settled,
                    created_epoch: st.epoch,
                    accepted_epoch: st.epoch,
                    covered: false,
                    uncovered: 0,
                    held: Default::default(),
                    pooled: 0,
                    sources: Vec::new(),
                    arb: None,
                    arb_attestations: Default::default(),
                    arb_awarded: false,
                    arb_award: 0,
                    guarantor: (rng.below(2) == 0).then(|| rng.below(n as u64)),
                    owed: Owed::Creditor,
                    lent: 0,
                    send: None,
                },
            );
        }
        for _ in 0..rng.below(3) {
            let (who, by) = (rng.below(n as u64), rng.below(n as u64));
            let guardians = [by].into_iter().collect();
            st.members.get_mut(&who).expect("seated").guardian =
                Some(GuardianConfig { guardians, threshold: 1, veto_window_epochs: 1 });
        }
        for _ in 0..rng.below(4) {
            let (row, sponsor, by) = (rng.below(n as u64), rng.below(n as u64), rng.below(n as u64));
            let stood = (rng.below(2) == 0).then_some(Stood { by, until: st.epoch, up_to: 1 });
            st.members.get_mut(&row).expect("seated").seat =
                Some(Seat { sponsor, held: Default::default(), drawn_for: None, stood });
        }
        for _ in 0..rng.below(6) {
            let (a, b) = (rng.below(n as u64), rng.below(n as u64));
            if a != b {
                st.members.get_mut(&a).expect("seated").beneficiaries.insert(b, 0.5);
                st.members.get_mut(&b).expect("seated").supporters_of.insert(a);
            }
        }
        for _ in 0..rng.below(3) {
            match rng.below(3) {
                0 => {
                    st.seed_members.insert(rng.below(n as u64), 1);
                }
                1 => {
                    st.validators.insert(rng.below(n as u64), 1);
                }
                _ => {
                    st.forfeit_reserve.insert(rng.below(n as u64), 1);
                }
            }
        }
        if rng.below(3) == 0 {
            // A write the index cannot attribute: stale until a reindex.
            let _ = &mut *st.edges;
        }
        st
    }

    /// **The sweep leaves the state the frozen sweep leaves**, the whole of
    /// it: over random ledgers, rows found empty at earlier sweeps among
    /// them, the frozen sweep on one copy and today's on another, and the two
    /// states equal in their consensus encoding and in every field, the
    /// journals' records of what was written included. The rounds must retire
    /// rows over a fresh index and over a stale one, and find days with no
    /// row to retire, or the comparison says nothing.
    ///
    /// Mutations that bite: read a candidate's out-stakes alone in the indexed
    /// walk; skip the guardians' names. (A stake from a row to itself, which
    /// the audit refuses, the whole walk lists twice for its one row; dropped
    /// once, it is gone either way.)
    #[test]
    fn the_sweep_leaves_the_state_the_frozen_sweep_leaves() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let (mut indexed, mut stale, mut quiet) = (0u32, 0u32, 0u32);
        for round in 0..3_000 {
            let st = ledger(&mut rng);
            let (mut old, mut new) = (st.clone(), st.clone());
            frozen_retire_empty_rows(&mut old);
            retire_empty_rows(&mut new);
            assert_eq!(
                crate::codec::encode(&old).expect("encodes"),
                crate::codec::encode(&new).expect("encodes"),
                "round {round}: the encoding"
            );
            assert_eq!(format!("{old:?}"), format!("{new:?}"), "round {round}: the fields");
            let retired = st.members.len() - new.members.len();
            match (retired, st.edges.is_indexed()) {
                (0, _) => quiet += 1,
                (_, true) => indexed += 1,
                (_, false) => stale += 1,
            }
        }
        assert!(
            indexed > 300 && stale > 150 && quiet > 150,
            "{indexed} sweeps retired over a fresh index, {stale} over a stale one, {quiet} retired nothing"
        );
    }
}
