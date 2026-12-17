//! Tests of the ledger state: the genesis checks, the stake and seed readings against their
//! whole readings, and the block boundary.

use super::*;

fn one_member_state() -> State {
    let mut st = State::default();
    let id = st.add_seed_member(vec![[1u8; 32]], 2500.0).expect("founding seed member");
    st.set_consensus_key(id, [0xC1u8; 32]).expect("consensus key");
    st.set_genesis_validator(id, 1).expect("genesis validator");
    st
}

/// **A genesis validator holds no more power than a vote could grant it**:
/// past `k::MAX_VALIDATOR_POWER` the ledger would found a set no node can
/// build, and the ceremony is refused where the vote would be.
///
/// Mutation that bites: drop the ceiling from `set_genesis_validator`; the
/// power past it is accepted.
#[test]
fn a_genesis_validator_past_the_power_ceiling_is_refused() {
    use crate::errors::{Error, ET_VAL_POWER_TOO_HIGH};
    let mut st = State::default();
    let id = st.add_seed_member(vec![[1u8; 32]], 2500.0).expect("founding seed member");
    st.set_consensus_key(id, [0xC1u8; 32]).expect("consensus key");
    assert_eq!(st.set_genesis_validator(id, k::MAX_VALIDATOR_POWER + 1), Err(Error(ET_VAL_POWER_TOO_HIGH)));
    assert!(st.validators.is_empty(), "nothing is written by a refusal");
    st.set_genesis_validator(id, k::MAX_VALIDATOR_POWER)
        .expect("the ceiling itself is legal");
}

/// Zero is absorbing, and it is the first thing to get right: a community
/// that seeds nothing has no source arc, so no member can ever earn
/// capacity, so no member can ever declare a seed. There is no path out
/// of it from inside the ledger — which is the free-signature bound in its
/// most concrete form.
#[test]
fn a_community_with_no_seed_members_stays_at_zero() {
    let mut st = State::default();
    let a = st.new_account(vec![[1u8; 32]]);
    let b = st.new_account(vec![[2u8; 32]]);
    // Every settlement between them, forever.
    for _ in 0..1000 {
        let conf = st.conferrable_minor(a);
        st.record_stake(a, b, State::to_minor(1_000_000.0), conf);
        let conf = st.conferrable_minor(b);
        st.record_stake(b, a, State::to_minor(1_000_000.0), conf);
    }
    assert!(st.edges.is_empty(), "nothing may be conferred, so nothing is staked");
    assert_eq!(st.capacity_of(a), 0.0);
    assert_eq!(st.capacity_of_set(&[a, b]), 0.0);
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// A random ledger: `k` seed members and the rest ordinary accounts, random
/// stakes between them, and pooled draws standing on the pool (a seed
/// member's own as a fixed hold), so the reading a stake is capped by has
/// reverse arcs to open and reservations to net.
fn ledger(rng: &mut Rng) -> (State, usize) {
    let n = 8 + rng.below(40) as usize;
    let k = 1 + rng.below(4) as usize;
    let mut st = State::default();
    for i in 0..n {
        let key = vec![[i as u8 + 1; 32]];
        if i < k {
            st.add_seed_member(key, (1 + rng.below(3_000)) as f64).expect("seed member");
        } else {
            st.new_account(key);
        }
    }
    for _ in 0..rng.below(4 * n as u64) {
        let (c, d) = (rng.below(n as u64) as usize, rng.below(n as u64) as usize);
        if c != d {
            st.edges.insert((c, d), 1 + rng.below(200_000));
        }
    }
    for _ in 0..1 + rng.below(8) {
        let debtor = rng.below(n as u64);
        let _ = st.reserve_capacity_up_to_minor(debtor, 1 + rng.below(80_000));
    }
    (st, n)
}

/// [`ledger`]'s stakes and seats alone, no draw standing: a ledger the audit
/// passes, since a draw with no row to own it is refused.
fn stake_ledger(rng: &mut Rng) -> (State, usize) {
    let (mut st, n) = ledger(rng);
    st.reserved = Default::default();
    st.committed.clear();
    st.pool_reserved = Default::default();
    st.pool_committed.clear();
    (st, n)
}

/// **A stake read up to its amount writes what the whole read writes**,
/// byte for byte: this is what keeps the state root where it was. Two
/// ledgers evolve in lockstep over random graphs with draws standing, one
/// capping every stake by `conferrable_minor`, the other by
/// `conferrable_minor_up_to` the amount, over amounts that fall under,
/// at and past what the creditor may confer; the edges and the root
/// agree after every stake, and the capped reading is the least of the
/// limit and the whole one at every limit.
///
/// Mutations that bite: cap the read one unit short of the limit in
/// `conferrable_minor_up_to`; answer the limit for a seed member whose
/// declaration is under it.
#[test]
fn a_stake_read_up_to_its_amount_writes_what_the_whole_read_writes() {
    let mut rng = Rng(0xA076_1D64_78BD_642F);
    let (mut raised, mut cut, mut under) = (0u32, 0u32, 0u32);
    for round in 0..300 {
        let (mut whole, n) = ledger(&mut rng);
        let mut capped = whole.clone();
        for act in 0..12 {
            let (creditor, debtor) = (rng.below(n as u64), rng.below(n as u64));
            let scale = [50, 5_000, 500_000, 50_000_000][rng.below(4) as usize];
            let amount = 1 + rng.below(scale);
            let conferrable = whole.conferrable_minor(creditor);
            for limit in [0, 1, amount, conferrable.saturating_sub(1), conferrable, conferrable + 1, u64::MAX] {
                assert_eq!(
                    capped.conferrable_minor_up_to(creditor, limit),
                    conferrable.min(limit),
                    "round {round}, act {act}: another reading of {creditor} at {limit}"
                );
            }
            let read = capped.conferrable_minor_up_to(creditor, amount);
            if read == amount {
                cut += 1;
            } else {
                under += 1;
            }
            let before = whole.edges.len();
            whole.record_stake(creditor, debtor, amount, conferrable);
            capped.record_stake(creditor, debtor, amount, read);
            raised += (whole.edges.len() != before) as u32;
            assert!(
                whole.edges.iter().eq(capped.edges.iter()),
                "round {round}, act {act}: the capped reading wrote another stake"
            );
        }
        assert_eq!(
            crate::root::state_root(&whole).expect("root"),
            crate::root::state_root(&capped).expect("root"),
            "round {round}: the roots parted"
        );
    }
    assert!(raised > 300 && cut > 300 && under > 300, "the test reads all three cases: {raised} {cut} {under}");
}

/// **An act reads each payer once, up to what it stakes, and writes what
/// the whole reading writes.** The act is the one the writers keep: a
/// payer's stakes together, payer by payer, each debtor with its own
/// amount. The reference is the reading each payer's figure memoised
/// whole; `Conferrable` reads up to the amount, with the act's largest
/// declared first and without it, asking again where a later amount
/// passes a limit that was reached. The edges and the root agree.
///
/// **Under φ too** (`ParamKey::StakeFraction`): the whole reading writes
/// `min(amount, floor(φ × conferrable))`, and the act reads each payer up
/// to `ceil(amount / φ)`, at a half, a quarter, three tenths (no power of
/// two, so the division rounds) and one.
///
/// Mutations that bite: keep the first figure whatever a later amount
/// asks (drop `need <= limit` from `Conferrable::stake`); a later stake
/// is capped by the first amount. Read up to the amount instead of
/// `ceil(amount / φ)` (`Params::stake_read_limit` answering `amount`); a
/// payer who may stake the amount is capped at φ of it.
#[test]
fn an_act_reads_each_payer_up_to_what_it_stakes_and_writes_what_the_whole_reading_writes() {
    let mut rng = Rng(0xE703_7ED1_A0B4_28DB);
    let (mut asked_again, mut stakes) = (0u32, 0u32);
    for round in 0..300 {
        let (mut base, n) = ledger(&mut rng);
        let phi = [1.0, 0.5, 0.25, 0.3][round % 4];
        base.params.stake_fraction = phi;
        let mut act: Vec<(MemberId, MemberId, u64)> = Vec::new();
        for _ in 0..1 + rng.below(4) {
            let payer = rng.below(n as u64);
            let scale = [50, 5_000, 500_000, 50_000_000][rng.below(4) as usize];
            for _ in 0..1 + rng.below(5) {
                act.push((payer, rng.below(n as u64), 1 + rng.below(scale)));
            }
        }
        act.sort_by_key(|&(payer, debtor, _)| (payer, debtor));
        act.dedup_by_key(|&mut (payer, debtor, _)| (payer, debtor));
        let mut whole = base.clone();
        let mut memo = std::collections::BTreeMap::new();
        for &(payer, debtor, amount) in &act {
            if amount <= whole.params.dust_minor()
                || payer == debtor
                || whole
                    .edges
                    .get(&(payer as usize, debtor as usize))
                    .is_some_and(|&e| e >= amount)
            {
                continue;
            }
            let conferrable = *memo.entry(payer).or_insert_with(|| whole.conferrable_minor(payer));
            let cap = if phi >= 1.0 { conferrable } else { ((conferrable as f64) * phi).floor() as u64 };
            whole.record_stake(payer, debtor, amount, cap);
        }
        for declared in [true, false] {
            let mut capped = base.clone();
            let mut confer = crate::apply::Conferrable::default();
            if declared {
                for &(payer, _, amount) in &act {
                    confer.expect(payer, amount);
                }
            }
            for &(payer, debtor, amount) in &act {
                confer.stake(&mut capped, debtor, payer, amount);
            }
            assert!(
                whole.edges.iter().eq(capped.edges.iter()),
                "round {round}, declared {declared}: the act wrote another stake"
            );
            assert_eq!(
                crate::root::state_root(&whole).expect("root"),
                crate::root::state_root(&capped).expect("root"),
                "round {round}, declared {declared}: the roots parted"
            );
            stakes += capped.edges.len() as u32 - base.edges.len() as u32;
            asked_again += (!declared) as u32;
        }
    }
    assert!(stakes > 300 && asked_again == 300, "the acts wrote stakes: {stakes}");
}

/// The founding seed reaches a newcomer through ordinary trade, and the
/// set of everyone it reached can still only owe what one seed carried.
#[test]
fn the_seed_propagates_but_the_cut_does_not_move() {
    let mut st = State::default();
    let u = st.add_seed_member(vec![[1u8; 32]], 2500.0).expect("seed_member");
    let chain: Vec<MemberId> = (0..5).map(|i| st.new_account(vec![[10 + i as u8; 32]])).collect();
    // The seed member backs the first, who backs the second, and so on.
    let mut creditor = u;
    for &d in &chain {
        let conf = st.conferrable_minor(creditor);
        st.record_stake(creditor, d, State::to_minor(1_000_000.0), conf);
        creditor = d;
    }
    for &d in &chain {
        assert_eq!(st.capacity_of(d), 2500.0, "limits propagate undiminished");
    }
    assert_eq!(st.capacity_of_set(&chain), 2500.0, "but simultaneous use is one seed");
}

/// **A loss is netted once per pair, and never across two defaults.** A
/// seed member of 2,500 keeps two pairs: the first default's leg paid with
/// its piece still holding 1,000 on the arc, and the second's piece cured
/// with its leg of 1,500 unpaid — the crossed state a re-denomination
/// reaches when it floors a piece below its leg and a cure then pays both
/// down together. Each pair counts once, as whichever mark still stands:
/// the first as its hold, which the committed flow already carries, the
/// second as its leg, which the seed is read net of. So new cover reads
/// 2,500 less the unpaid leg; netted per member, the paid leg of one
/// default would be set against the cured piece of the other.
///
/// Mutation that bites: net a member's legs and holds as
/// `max(Σ legs, Σ holds)` in `State::seed_available` — the crossed state
/// reads 2,000 and covers 1,000 it has already lost.
#[test]
fn a_loss_is_netted_once_per_pair_and_never_across_two_defaults() {
    let mut st = State::default();
    let u = st.add_seed_member(vec![[1u8; 32]], 2500.0).expect("seed member");
    let (d, e) = (st.new_account(vec![[2u8; 32]]), st.new_account(vec![[3u8; 32]]));
    let row = |id: ContractId, debtor: MemberId, owed: Owed, status: ContractStatus, outstanding: u64| Contract {
        id,
        debtor,
        creditor: u,
        outstanding,
        original: outstanding.max(1),
        maturity_epoch: 30,
        status,
        created_epoch: 0,
        accepted_epoch: 0,
        covered: owed == Owed::Creditor && outstanding > 0,
        uncovered: if owed == Owed::Community { outstanding } else { 0 },
        held: if owed == Owed::Creditor && outstanding > 0 {
            flow::Held {
                edges: vec![((u as usize, debtor as usize), outstanding)],
                seed: vec![(u as usize, outstanding)],
            }
        } else {
            Default::default()
        },
        pooled: 0,
        sources: Vec::new(),
        arb: None,
        arb_attestations: Default::default(),
        arb_awarded: false,
        arb_award: 0,
        guarantor: None,
        owed,
        lent: 0,
        send: None,
    };
    let (paid_leg, held_piece) = (0, 1);
    let (unpaid_leg, cured_piece) = (2, 3);
    st.contracts
        .insert(paid_leg, row(paid_leg, u, Owed::Community, ContractStatus::Settled, 0));
    st.contracts
        .insert(held_piece, row(held_piece, d, Owed::Creditor, ContractStatus::Expired, 100_000));
    st.contracts
        .insert(unpaid_leg, row(unpaid_leg, u, Owed::Community, ContractStatus::Active, 150_000));
    st.contracts
        .insert(cured_piece, row(cured_piece, e, Owed::Creditor, ContractStatus::Cured, 0));
    let m = st.members.get_mut(&u).expect("seed member");
    m.legs = vec![(paid_leg, held_piece), (unpaid_leg, cured_piece)];
    m.debt_out = 150_000;
    assert_eq!(st.leg_overlap(u, &st.members[&u]), 0, "neither pair has two marks standing");
    assert_eq!(
        st.seed_available(),
        vec![(u as usize, 200_000)],
        "2,500 less the unpaid leg, and the hold its paid leg's piece stands on lifted (`State::lifted`)"
    );
}

/// **A threshold read answers what the whole figure answers.** A seed
/// member, a member it stakes, one that member stakes, and a stranger; at
/// every limit around each one's reach, the reach read up to the limit is
/// the least of the two; and over a grid of negative debt, debt,
/// encumbrance, forfeit and status, the headroom test answers at and
/// around each member's headroom exactly what the whole headroom answers.
///
/// Mutation that bites: leave the forfeit, or the bond, out of
/// `State::headroom_needs`; a bond at the headroom answers otherwise.
#[test]
fn a_threshold_read_answers_what_the_whole_figure_answers() {
    let mut st = State::default();
    let u = st.add_seed_member(vec![[1u8; 32]], 2500.0).expect("seed member");
    let (b, c) = (st.new_account(vec![[2u8; 32]]), st.new_account(vec![[3u8; 32]]));
    let z = st.new_account(vec![[4u8; 32]]);
    let conf = st.conferrable_minor(u);
    st.record_stake(u, b, State::to_minor(1000.0), conf);
    let conf = st.conferrable_minor(b);
    st.record_stake(b, c, State::to_minor(400.0), conf);
    let ids = [u, b, c, z];
    for &id in &ids {
        let r = st.seed_reach_minor(id);
        for limit in [0, 1, r.saturating_sub(1), r, r + 1, 2 * r + 7, u64::MAX] {
            assert_eq!(st.seed_reach_minor_up_to(id, limit), r.min(limit), "member {id}, limit {limit}");
        }
    }
    let grid = [
        (0u64, 0u64, 0u64, 0u64),
        (5_000, 0, 0, 0),
        (0, 30_000, 0, 0),
        (0, 0, 7_000, 0),
        (0, 0, 0, 9_000),
        (2_000, 40_000, 3_000, 1_000),
        (900_000, 10_000, 0, 0),
    ];
    for (pos, debt, enc, forfeit) in grid {
        for status in [MemberStatus::Active, MemberStatus::Suspended] {
            let mut s2 = st.clone();
            for &id in &ids {
                let m = s2.members.get_mut(&id).expect("member");
                m.pos = pos;
                m.debt_out = debt;
                m.bonds = if enc > 0 { [(9u64, enc)].into() } else { BTreeMap::new() };
                m.status = status;
                if forfeit > 0 {
                    s2.forfeit_reserve.insert(id, forfeit);
                }
            }
            for &id in &ids {
                let h = s2.bond_headroom_minor(id);
                for bond in [0, 1, h.saturating_sub(1), h, h + 1, h + 1_000] {
                    assert_eq!(
                        s2.headroom_covers(id, bond),
                        bond <= h,
                        "member {id}, {status:?}, pos {pos} debt {debt} enc {enc} forfeit {forfeit}, headroom {h}, bond {bond}"
                    );
                }
            }
        }
    }
}

/// **The pairs are found without reading every account.** The two pairs
/// of `a_loss_is_netted_once_per_pair_and_never_across_two_defaults`, on a
/// ledger of a thousand accounts more that hold none: the seed reads as it
/// does on the small ledger, and finding the pairs reads their holder, not
/// the thousand. Every purchase reads the seed, and an ordinary block's
/// audit reads it too.
///
/// Mutation that bites: read the holders off `self.members.values()` in
/// `State::lifted`; it reads every account.
#[test]
fn the_pairs_are_found_without_reading_every_account() {
    let mut st = State::default();
    let u = st.add_seed_member(vec![[1u8; 32]], 2500.0).expect("seed member");
    let (d, e) = (st.new_account(vec![[2u8; 32]]), st.new_account(vec![[3u8; 32]]));
    for i in 0..1_000u32 {
        let mut k = [0x55u8; 32];
        k[..4].copy_from_slice(&i.to_be_bytes());
        st.new_account(vec![k]);
    }
    let row = |id: ContractId, debtor: MemberId, owed: Owed, status: ContractStatus, outstanding: u64| Contract {
        id,
        debtor,
        creditor: u,
        outstanding,
        original: outstanding.max(1),
        maturity_epoch: 30,
        status,
        created_epoch: 0,
        accepted_epoch: 0,
        covered: owed == Owed::Creditor && outstanding > 0,
        uncovered: if owed == Owed::Community { outstanding } else { 0 },
        held: if owed == Owed::Creditor && outstanding > 0 {
            flow::Held {
                edges: vec![((u as usize, debtor as usize), outstanding)],
                seed: vec![(u as usize, outstanding)],
            }
        } else {
            Default::default()
        },
        pooled: 0,
        sources: Vec::new(),
        arb: None,
        arb_attestations: Default::default(),
        arb_awarded: false,
        arb_award: 0,
        guarantor: None,
        owed,
        lent: 0,
        send: None,
    };
    st.contracts.insert(0, row(0, u, Owed::Community, ContractStatus::Settled, 0));
    st.contracts
        .insert(1, row(1, d, Owed::Creditor, ContractStatus::Expired, 100_000));
    st.contracts
        .insert(2, row(2, u, Owed::Community, ContractStatus::Active, 150_000));
    st.contracts.insert(3, row(3, e, Owed::Creditor, ContractStatus::Cured, 0));
    let m = st.members.get_mut(&u).expect("seed member");
    m.legs = vec![(0, 1), (2, 3)];
    m.debt_out = 150_000;
    LIFTED_VISITS.with(|c| c.set(0));
    assert_eq!(st.seed_available(), vec![(u as usize, 200_000)], "the seed reads as on the small ledger");
    let visits = LIFTED_VISITS.with(|c| c.get());
    assert!(visits <= 2, "finding the pairs read {visits} accounts of {}", st.members.len());
}

/// A re-denomination must carry the reservations exactly, or the two
/// views of one fact drift and both floors quietly stop holding.
#[test]
fn redenomination_keeps_the_reservations_exact() {
    let mut st = State::default();
    let u = st.add_seed_member(vec![[1u8; 32]], 2500.0).expect("seed_member");
    let d = st.new_account(vec![[2u8; 32]]);
    let conf = st.conferrable_minor(u);
    st.record_stake(u, d, State::to_minor(2500.0), conf);
    let taken = st.reserve_capacity(d, 2000.0).expect("within the cut");
    let mut row = Contract {
        id: 0,
        debtor: d,
        creditor: u,
        outstanding: State::to_minor(2000.0),
        original: State::to_minor(2000.0),
        maturity_epoch: 30,
        status: ContractStatus::Active,
        created_epoch: 0,
        accepted_epoch: 0,
        covered: true,
        uncovered: 0,
        held: Default::default(),
        pooled: 0,
        sources: Vec::new(),
        arb: None,
        arb_attestations: Default::default(),
        arb_awarded: false,
        arb_award: 0,
        guarantor: None,
        owed: Owed::Purchase,
        lent: 0,
        send: None,
    };
    row.hold(taken);
    st.contracts.insert(0, row);
    st.rescale(0.5);
    let c = &st.contracts[&0];
    assert_eq!(st.committed_total(), State::from_minor(c.holds()), "invariant 2 is exact");
    assert!(st.seed_floor(u) <= st.seed_members[&u], "invariant 5 survives the rescale");
    for (k, r) in &st.reserved {
        assert!(*r <= st.edges[k], "invariant 4: no edge below its live reservation");
    }
    // And releasing gives every unit back, with nothing stranded.
    let c = st.contracts[&0].clone();
    st.release_hold(&c);
    assert_eq!(st.reserved_total(), 0.0);
    assert_eq!(st.committed_total(), 0.0);
}

/// The clamp's structural backstop, and the anti-hang proof: applying a block
/// carrying `time_secs = u64::MAX` must return promptly and advance the
/// epoch by EXACTLY `MAX_EPOCH_ADVANCE_PER_BLOCK`, not the ~2.135e14
/// epochs the raw timestamp would otherwise demand (at `EPOCH_SECS =
/// 86_400`, that unbounded loop is measured elsewhere at ~2.76 µs/epoch —
/// on the order of 18 years of CPU for one call). Without the clamp this
/// test would not fail an assertion, it would simply never return; the
/// wall-clock bound below is what actually catches a regression.
#[test]
fn begin_block_clamps_a_u64_max_timestamp_to_the_structural_bound() {
    // **The property is that the call RETURNS**, and a wall-clock budget
    // could never assert it: unclamped this does not run slowly, it does
    // not come back, and the assertion after it never executes. So the
    // call goes on a thread and the test waits with a deadline — which
    // FAILS, naming the clamp, where a budget would have hung the run.
    //
    // The deadline is a liveness bound and not a measurement: ~60 s
    // against the ~28 ms this costs (`MAX_EPOCH_ADVANCE_PER_BLOCK` epochs
    // at the ~2.76 µs/epoch measured above), so roughly 2,000x. The old
    // `< 2.0 s` was 70x, which is a figure about this box — and the loaded
    // runner that turned the ingress flood probe red is exactly where a
    // margin like that goes.
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut st = one_member_state();
        st.begin_block(u64::MAX);
        let _ = done.send(st.epoch);
    });
    let epoch = wait
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("begin_block must RETURN on a u64::MAX timestamp — unclamped, it never does");

    assert_eq!(
        epoch,
        k::MAX_EPOCH_ADVANCE_PER_BLOCK,
        "epoch must advance by EXACTLY the clamp, not the raw (astronomical) target"
    );
}

/// The clamp bounds the ADVANCE per call, not an absolute epoch ceiling:
/// a second oversized block from an already-advanced epoch still only
/// advances by another clamp's worth, proving `target` is computed
/// relative to `self.epoch` (`self.epoch.saturating_add(..)`), not from
/// zero. Both blocks are a climb's: the first leaves the ledger short of
/// its own clock, so the second pauses nothing (`pauses`).
#[test]
fn begin_block_clamp_is_relative_to_the_current_epoch_not_absolute() {
    let mut st = one_member_state();

    st.begin_block(u64::MAX - 1);
    assert_eq!(st.epoch, k::MAX_EPOCH_ADVANCE_PER_BLOCK);

    st.begin_block(u64::MAX);
    assert_eq!(
        st.epoch,
        2 * k::MAX_EPOCH_ADVANCE_PER_BLOCK,
        "a second oversized block must advance by another clamp's worth, not jump straight to the raw target"
    );
    assert!(st.pauses.is_empty(), "a climb pauses nothing");
}

/// No regression on the ordinary path: a ledger-plausible timestamp well
/// under the clamp still advances to the exact target epoch.
#[test]
fn begin_block_advances_to_the_exact_target_when_well_under_the_clamp() {
    let mut st = one_member_state();
    st.begin_block(k::epoch_start(10));
    assert_eq!(st.epoch, 10);
}

/// The cover index of `st` built from nothing, and the seed vector it reads.
fn indexed(st: &mut State) -> Vec<(usize, u64)> {
    let seeds = st.seed_available();
    assert!(st.cover_rebuild(&seeds), "the stakes keep their debtor-side index");
    seeds
}

/// Whether the kept index is a fresh pass over the maps as they stand.
fn index_exact(st: &State, seeds: &[(usize, u64)]) -> bool {
    let maps = flow::index::Maps::new(st.edges.graph(), &st.reserved, &st.committed, &st.pool_reserved, seeds)
        .expect("indexed");
    st.cover.index().expect("kept").first_difference(&maps, st.flow_n()).is_none()
}

/// **The kept index follows every write the ledger's doors make**: random
/// ledgers taken through random pooled draws (a seed member's own as a fixed
/// hold), repayments that withdraw a pooled draw, stakes placed and new
/// accounts, each heard through the journals' index channels and the seed
/// vector, the index brought in step after each and held to a fresh pass.
/// It must stay kept through most of the steps, or this says nothing.
///
/// Mutation that bites: skip the index channel in `Journal::mark` (a write
/// goes unheard and the index is stale).
#[test]
fn the_kept_index_follows_every_write_the_doors_make() {
    let mut rng = Rng(0xC0FE_1DE5_0000_0001);
    let (mut kept, mut steps) = (0usize, 0usize);
    for _ in 0..120 {
        let (mut st, n) = ledger(&mut rng);
        let _ = indexed(&mut st);
        for _ in 0..25 {
            let who = rng.below(n as u64);
            match rng.below(5) {
                0 | 1 => {
                    let _ = st.reserve_capacity_up_to_minor(who, 1 + rng.below(60_000));
                }
                2 => {
                    let drawn: u64 = st
                        .pool_reserved
                        .iter()
                        .filter(|&(&(_, d), _)| d == who as usize)
                        .map(|(_, &f)| f)
                        .sum();
                    if drawn > 0 {
                        let _ = st.withdraw_pooled(who, 1 + rng.below(drawn));
                    }
                }
                3 => {
                    let other = rng.below(n as u64);
                    if other != who {
                        st.place_stake(who, other, (1 + rng.below(500)) as f64);
                    }
                }
                _ => {
                    st.new_account(vec![[200 + (steps % 50) as u8; 32]]);
                }
            }
            let seeds = st.seed_available();
            if st.cover_in_step(&seeds) {
                assert!(index_exact(&st, &seeds), "after a write the kept index is a fresh pass");
                kept += 1;
            } else {
                let _ = st.cover_rebuild(&seeds);
            }
            steps += 1;
        }
    }
    assert!(kept * 10 > steps * 9, "the index stays kept: {kept} of {steps}");
}

/// **A write the index did not hear drops it**, whatever door it came
/// through: a whole-map write (`All`), a journal made afresh (its channel
/// closed), a drain by a reader that is not the keeper (its token), and the
/// epoch boundary's decay; each leaves the index absent and counted.
///
/// Mutation that bites: accept a drain whose token is not the keeper's in
/// `State::cover_in_step`.
#[test]
fn a_write_the_index_did_not_hear_drops_it() {
    use edet_kernel::constants::{EPOCH_OFFSET_SECS, EPOCH_SECS};
    type Unheard = (&'static str, fn(&mut State));
    let cases: [Unheard; 4] = [
        ("a whole-map write", |st| st.reserved.retain(|_, _| true)),
        ("a journal made afresh", |st| {
            let map = (*st.pool_reserved).clone();
            st.pool_reserved = map.into();
        }),
        ("a drain by another reader", |st| {
            let _ = st.edges.take_index();
        }),
        ("the epoch boundary's decay", |st| {
            st.begin_block(1_000);
            st.begin_block(1_000 + EPOCH_SECS + EPOCH_OFFSET_SECS);
        }),
    ];
    let mut rng = Rng(0xC0FE_1DE5_0000_0002);
    for (what, unheard) in cases {
        let (mut st, _) = ledger(&mut rng);
        let seeds = indexed(&mut st);
        assert!(st.cover_in_step(&seeds), "{what}: kept before");
        let before = st.cover.counts();
        unheard(&mut st);
        let seeds = st.seed_available();
        assert!(!st.cover_in_step(&seeds), "{what}: the index is not in step");
        assert!(!st.cover.present(), "{what}: and is dropped");
        assert_eq!(st.cover.counts().unheard, before.unheard + 1, "{what}: counted as unheard");
    }
}

/// A ledger of a seed member, `size` accounts staking each other, and one
/// stake of `bridge` from the seed member into them.
fn satellite_ledger(size: usize, bridge: u64) -> State {
    let mut st = State::default();
    st.add_seed_member(vec![[1u8; 32]], 10_000.0).expect("seed member");
    for i in 1..=size {
        let mut k = [0u8; 32];
        k[0..8].copy_from_slice(&(i as u64 + 7).to_be_bytes());
        st.new_account(vec![k]);
    }
    st.edges.insert((0, 1), bridge);
    for c in 1..=size {
        for j in 1..=4usize {
            let d = 1 + (c * 7 + j * 131) % size;
            if d != c {
                st.edges.insert((c, d), 10_000);
            }
        }
    }
    st
}

/// **A relabel past its budget drops the index, and the rebuild waits**: the
/// draw that saturates the bridge to a satellite of 3,000 accounts takes them
/// all out of reach, a relabel past the budget; the index is dropped and
/// counted, the next rebuild waits for one whole build today pays, and three
/// after a second strike; a guided answer clears the strikes.
///
/// Mutations that bite: leave `wait` at nothing after a drop for the budget;
/// never clear the strikes on an answer.
#[test]
fn a_relabel_past_its_budget_drops_the_index_and_the_rebuild_waits() {
    let mut st = satellite_ledger(3_000, 100_000);
    let seeds = indexed(&mut st);
    st.reserve_capacity_up_to_minor(1, 100_000).expect("the bridge carries");
    assert!(!st.cover_in_step(&seeds), "the bridge's relabel is past the budget");
    assert_eq!(st.cover.counts().overflows, 1);
    assert!(!st.cover_rebuild_instead(&seeds), "the first strike waits one whole build");
    assert!(st.cover_rebuild_instead(&seeds), "then rebuilds");
    // A second strike before any answer: three whole builds.
    st.cover.drop_index_for_test(true);
    for _ in 0..3 {
        assert!(!st.cover_rebuild_instead(&seeds), "the second strike waits three");
    }
    assert!(st.cover_rebuild_instead(&seeds));
    st.cover.answered_for_test();
    st.cover.drop_index_for_test(true);
    assert!(!st.cover_rebuild_instead(&seeds), "an answer cleared the strikes: one whole build again");
    assert!(st.cover_rebuild_instead(&seeds));
}

/// **A seed member's cover and the declared seed are today's**: a seed
/// member's own reading leaves its own seed arc out and its reservation is a
/// fixed hold, and a re-take reads the declared seed; none is answered by
/// the index, which stays kept and exact.
#[test]
fn a_seed_members_cover_and_the_declared_seed_are_todays() {
    let mut rng = Rng(0xC0FE_1DE5_0000_0003);
    let mut checked = 0;
    for _ in 0..40 {
        let (mut st, _) = ledger(&mut rng);
        let _ = indexed(&mut st);
        let guided = st.cover.counts().guided;
        let seed_member = 0u64;
        let _ = st.cover_reader(seed_member, 50_000);
        let _ = st.reserve_capacity_up_to_minor(seed_member, 1 + rng.below(50_000));
        let _ = st.reserve_capacity_again_minor(3, 1 + rng.below(50_000));
        assert_eq!(st.cover.counts().guided, guided, "none answered by the index");
        let seeds = st.seed_available();
        if st.cover_in_step(&seeds) {
            assert!(index_exact(&st, &seeds), "and it is still exact");
            checked += 1;
        }
    }
    assert!(checked > 20, "checked {checked}");
}

/// **The audit refuses a wrong cover index**, on the delta path where the
/// block wrote next to the wrong level, on the whole path, and in the cold
/// definition; an exact index passes and an absent one passes. The probe
/// places a stake onto an account, brings the index in step (the relabel
/// reads it right), and only then lowers that account's level by one, so the
/// audit's own sync has nothing to relabel and the wrong level is the delta
/// certificate's alone to find: the stake's key names the account.
///
/// Mutations that bite: skip the certificate in `audit_with_cache`; leave a
/// written key's endpoints out of the delta in `certify_at`.
#[test]
fn the_audit_refuses_a_wrong_cover_index() {
    use crate::invariants::{audit, audit_with_cache, AuditCache};
    let mut rng = Rng(0xC0FE_1DE5_0000_0004);
    let mut refused = 0;
    for _ in 0..80 {
        let (mut st, n) = stake_ledger(&mut rng);
        let _ = indexed(&mut st);
        let mut cache = AuditCache::default();
        audit_with_cache(&mut st, &mut cache).expect("an exact index passes");
        audit(&st).expect("and the definition passes it");
        // A seed member stakes an account it does not back yet, which the
        // relabel then reads at level 2.
        let Some(v) = (1..n).find(|&v| !st.edges.contains_key(&(0, v)) && !st.is_seed_member(v as u64)) else {
            continue;
        };
        st.place_stake(0, v as u64, 2_000.0);
        if !st.edges.contains_key(&(0, v)) {
            continue;
        }
        let seeds = st.seed_available();
        assert!(st.cover_in_step(&seeds), "the stake is heard");
        let l = st.cover.index().expect("kept").levels(v).0;
        assert!((2..u32::MAX).contains(&l), "the staked account is reached");
        st.cover.index_mut().expect("kept").corrupt_forward(v, l + 1);
        assert!(audit(&st).is_err(), "the definition refuses the wrong level");
        let got = audit_with_cache(&mut st, &mut cache);
        assert!(
            got.as_ref().is_err_and(|e| e.0.contains("cover index")),
            "the delta's certificate refuses it: {got:?}"
        );
        refused += 1;
        // Whole path: a cold cache reads everything.
        let mut cold = AuditCache::default();
        assert!(audit_with_cache(&mut st, &mut cold).is_err(), "the whole path refuses it too");
        // Absent, it passes.
        st.cover.forget();
        let mut fresh = AuditCache::default();
        audit_with_cache(&mut st, &mut fresh).expect("an absent index passes");
        audit(&st).expect("and so does the definition");
    }
    assert!(refused > 30, "refused {refused}");
}
