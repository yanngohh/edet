//! Replication properties: determinism across replicas, durable recovery,
//! torn-tail tolerance, and order sensitivity of the state commitment.

use edet_kernel::constants::{epoch_at, epoch_start, EPOCH_SECS};
use edet_node::block::{hex32, Block, SignedTx};
use edet_node::replica::Replica;
use edet_state::tx::Tx;
use edet_state::types::{Key, Party};
use edet_state::State;

fn key(n: u8) -> Key {
    [n; 32]
}

fn genesis(n: u8) -> State {
    let mut st = State::default();
    for i in 0..n {
        let id = st.add_seed_member(vec![key(i + 1)], 25_000.0).expect("unique genesis");
        // The last founder has carried and paid a debt to each of the others,
        // so everybody has standing behind them. Placed rather than declared:
        // a stake is what a settlement leaves behind, and `place_stake` caps
        // it by what the creditor may actually confer.
        st.place_stake((n - 1) as u64, id, 2500.0);
    }
    st
}

fn consensus_key(id: u8) -> Key {
    edet_node::block::pubkey_of(&edet_node::block::dev_consensus_secret(id))
}

/// Like `genesis`, but every founder is also seated as a genesis validator
/// (power 1) — what the history tests need, since `genesis` above never
/// registers anyone in `state.validators`.
fn genesis_with_validators(n: u8) -> State {
    let mut st = State::default();
    for i in 0..n {
        let id = st.add_seed_member(vec![key(i + 1)], 25_000.0).expect("unique genesis");
        st.set_consensus_key(id, edet_node::block::pubkey_of(&edet_node::block::dev_consensus_secret(id as u8)))
            .expect("consensus key");
        st.set_genesis_validator(id, 1).expect("genesis validator");
    }
    st
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn pick(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// A deterministic stream of blocks mixing valid and invalid transactions.
/// Every generated tx gets its own nonce (a running counter — this test
/// cares about determinism, not unpredictability) and a validity window
/// generous enough for the whole stream, so replay/expiry never becomes the
/// (unintended) reason a generated transaction is rejected.
fn block_stream(members: u8, blocks: u64, txs_per_block: u64, seed: u64) -> Vec<Block> {
    let mut rng = Lcg(seed);
    let mut out = Vec::new();
    let mut next_contract: u64 = 0;
    let mut nonce_counter: u64 = 0;
    // Every block in the stream must carry the app_hash the state
    // actually held before it. A scratch replica tracks that exactly the
    // way a live commit chain would — every caller of this helper builds its
    // OWN separate replica(s) from the same deterministic `genesis(members)`,
    // so the chain this produces is exactly what those replicas expect.
    let mut scratch = Replica::new(genesis(members));
    for h in 1..=blocks {
        let mut txs = Vec::new();
        let not_after_epoch = epoch_at(h * EPOCH_SECS / 2) + edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS;
        for _ in 0..txs_per_block {
            let a = rng.pick(members as u64);
            let b = rng.pick(members as u64);
            // A contract's own parties, so the envelope carries the signatures
            // the transition requires. A block whose envelopes authorise
            // nothing is refused before it is applied
            // (`block::deterministic_validity`), which is right — no honest
            // proposer builds one — and would make this generator produce a
            // stream no replica will take.
            let target = rng.pick(next_contract.max(1));
            let parties = scratch.state.contracts.get(&target).map(|c| (c.debtor, c.creditor));
            let (cd, cc) = parties.unwrap_or((a, b));
            let (tx, signers) = match rng.pick(4) {
                0 => {
                    next_contract += 1;
                    let sale = Tx::Sale {
                        seller: Party::Member(b),
                        buyer: Party::Member(a),
                        amount: 20.0 + rng.pick(300) as f64,
                        maturity_epochs: 30 + rng.pick(10),
                        arb: None,
                        offline: None,
                    };
                    (sale, vec![key(a as u8 + 1), key(b as u8 + 1)])
                }
                1 => (Tx::repayment(cd, cc, 1.0 + rng.pick(150) as f64), vec![key(cd as u8 + 1), key(cc as u8 + 1)]),
                2 => (Tx::MarkExpired { contract: target }, vec![key(cd as u8 + 1), key(cc as u8 + 1)]),
                _ => (Tx::repayment(cd, cc, 1.0 + rng.pick(100) as f64), vec![key(cd as u8 + 1), key(cc as u8 + 1)]),
            };
            let nonce = edet_node::block::counter_nonce(nonce_counter);
            nonce_counter += 1;
            txs.push(SignedTx { tx, nonce, not_after_epoch, signers, signatures: vec![] });
        }
        let block = Block { height: h, time_secs: h * EPOCH_SECS / 2, app_hash: scratch.app_hash(), txs };
        scratch
            .commit_block_unchecked(&block)
            .expect("scratch replica commits its own generated block");
        out.push(block);
    }
    out
}

#[test]
fn replicas_agree_at_every_height() {
    let blocks = block_stream(5, 40, 6, 0xE0E7);
    let mut replicas: Vec<Replica> = (0..3).map(|_| Replica::new(genesis(5))).collect();
    for block in &blocks {
        let mut hashes = Vec::new();
        for r in &mut replicas {
            r.commit_block_unchecked(block).expect("commit");
            hashes.push(r.app_hash());
        }
        assert_eq!(hashes[0], hashes[1], "replica divergence at height {}", block.height);
        assert_eq!(hashes[1], hashes[2], "replica divergence at height {}", block.height);
    }
    assert_eq!(replicas[0].height, 40);
}

#[test]
fn recovery_from_snapshot_and_wal() {
    let dir = std::env::temp_dir().join(format!("edet-test-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let blocks = block_stream(4, 12, 5, 0xBEEF);

    // A durable replica with a snapshot every 5 blocks…
    let mut durable = Replica::open(&dir, genesis(4), 5).expect("open");
    // …and an in-memory reference.
    let mut reference = Replica::new(genesis(4));
    for block in &blocks {
        durable.commit_block_unchecked(block).expect("commit durable");
        reference.commit_block_unchecked(block).expect("commit reference");
    }
    let want = reference.app_hash();
    assert_eq!(durable.app_hash(), want);

    // Crash: drop and reopen from disk (snapshot at 10 + WAL tail 11..12).
    drop(durable);
    let recovered = Replica::open(&dir, genesis(4), 5).expect("reopen");
    assert_eq!(recovered.height, 12);
    assert_eq!(recovered.app_hash(), want, "recovered state diverges");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn torn_wal_tail_is_tolerated() {
    let dir = std::env::temp_dir().join(format!("edet-test-torn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let blocks = block_stream(4, 6, 4, 0x7047);
    let mut durable = Replica::open(&dir, genesis(4), 0).expect("open");
    for block in &blocks {
        durable.commit_block_unchecked(block).expect("commit");
    }
    let want = durable.app_hash();
    drop(durable);
    // Simulate a crash mid-append: garbage half-frame at the tail.
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().append(true).open(dir.join("wal.bin")).expect("wal");
    f.write_all(&[0xFF, 0x00, 0x00, 0x00, 0xAA, 0xBB]).expect("tear");
    drop(f);
    let recovered = Replica::open(&dir, genesis(4), 0).expect("reopen");
    assert_eq!(recovered.height, 6);
    assert_eq!(recovered.app_hash(), want);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn commitment_is_order_sensitive() {
    // Sale-then-repay closes the contract; repay-then-sale leaves it open
    // (the repayment nets against a contract that does not exist yet). The two
    // orders must commit to different states.
    let signers = vec![key(1), key(2)];
    let accept = SignedTx {
        tx: Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 40.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        nonce: edet_node::block::counter_nonce(0),
        not_after_epoch: 30,
        signers: signers.clone(),
        signatures: vec![],
    };
    let settle = SignedTx {
        tx: Tx::repayment(0, 1, 40.0),
        nonce: edet_node::block::counter_nonce(1),
        not_after_epoch: 30,
        signers,
        signatures: vec![],
    };
    let mut ra = Replica::new(genesis(5));
    let mut rb = Replica::new(genesis(5));
    // Deterministic same genesis on both, so either replica's app_hash is
    // the value both blocks below must carry.
    let app0 = ra.app_hash();
    let forward =
        Block { height: 1, time_secs: epoch_start(1), app_hash: app0, txs: vec![accept.clone(), settle.clone()] };
    let swapped = Block { height: 1, time_secs: epoch_start(1), app_hash: app0, txs: vec![settle, accept] };
    ra.commit_block_unchecked(&forward).unwrap();
    rb.commit_block_unchecked(&swapped).unwrap();
    let (ha, hb) = (ra.app_hash(), rb.app_hash());
    assert_ne!(hex32(&ha), hex32(&hb), "tx order must be commitment-relevant");
}

/// Resuming from a snapshot must report the validator set live at the
/// snapshot height, not whatever genesis the caller happens to pass to
/// `Replica::open` on reopen — a stand-in for the compiled `dev_genesis` a
/// real node would otherwise fall back to.
#[test]
fn validator_set_survives_snapshot_resume() {
    let dir = std::env::temp_dir().join(format!("edet-test-vhist-resume-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    // Member 1 asked to leave long enough ago that its exit falls due
    // (`apply::exit`): the `Exit` below is the second act.
    let mut genesis = genesis_with_validators(3);
    genesis.members.get_mut(&1).expect("member 1").exit_at = Some(0);
    let mut durable = Replica::open(&dir, genesis, 2).expect("open");
    // Member 1 exits at height 1 (validators go from {0,1,2} to {0,2}), then
    // a quiet block at height 2 lands exactly on the snapshot interval.
    // Chained from `durable`'s own app_hash — this test reopens below,
    // and WAL replay validates app_hash on reopen too.
    let app0 = durable.app_hash();
    // Leaving the community and leaving the SEED MEMBER role are two acts,
    // and `Exit` refuses the second (`ET-SED-005`) — a member walking out
    // while credit stands on their seed would break the cut bound through a
    // transition that never mentions seed. So member 1 withdraws first.
    let leave = |seq: u64, k: [u8; 32], tx: Tx| SignedTx {
        tx,
        nonce: edet_node::block::counter_nonce(seq),
        not_after_epoch: 30,
        signers: vec![k],
        signatures: vec![],
    };
    let b1 = Block {
        height: 1,
        time_secs: epoch_start(1),
        app_hash: app0,
        txs: vec![leave(0, key(2), Tx::DeclareSeed { member: 1, seed: 0.0 }), leave(1, key(2), Tx::Exit { member: 1 })],
    };
    durable.commit_block_unchecked(&b1).expect("exit commits");
    let app1 = durable.app_hash();
    let b2 = Block { height: 2, time_secs: epoch_start(2), app_hash: app1, txs: vec![] };
    durable.commit_block_unchecked(&b2).expect("quiet block");
    assert_eq!(durable.height, 2);
    assert!(!durable.live_validator_set().contains(&(consensus_key(1), 1)));

    drop(durable);

    // Reopen with a deliberately different, wrong "genesis" (5 validators,
    // none exited) standing in for a compiled dev_genesis that must NOT be
    // what a resumed node reports once a snapshot exists.
    let wrong_genesis = genesis_with_validators(5);
    let recovered = Replica::open(&dir, wrong_genesis, 2).expect("reopen");
    assert_eq!(recovered.height, 2);
    let live = recovered.live_validator_set();
    assert_eq!(live.len(), 2, "must reflect the persisted 2-validator set, not the 5-validator dev genesis");
    assert!(!live.contains(&(consensus_key(1), 1)));
    assert!(live.contains(&(consensus_key(0), 1)) && live.contains(&(consensus_key(2), 1)));

    let _ = std::fs::remove_dir_all(&dir);
}

/// A validator that drops out of `state.validators` at height H (here:
/// exits) must be absent from the set reported live at H+1 — a `Suspend`
/// committed at H must take effect no later than the next height.
#[test]
fn suspended_validator_absent_from_next_height() {
    // Member 2 asked to leave long enough ago that its exit falls due
    // (`apply::exit`): the `Exit` below is the second act.
    let mut genesis = genesis_with_validators(4);
    genesis.members.get_mut(&2).expect("member 2").exit_at = Some(0);
    let mut r = Replica::new(genesis);
    assert_eq!(r.live_validator_set().len(), 4);

    let app0 = r.app_hash();
    // Withdraw the seed before leaving: a seed member may not simply exit.
    let signed = |seq: u64, k: [u8; 32], tx: Tx| SignedTx {
        tx,
        nonce: edet_node::block::counter_nonce(seq),
        not_after_epoch: 30,
        signers: vec![k],
        signatures: vec![],
    };
    let block = Block {
        height: 1,
        time_secs: epoch_start(1),
        app_hash: app0,
        txs: vec![
            signed(0, key(3), Tx::DeclareSeed { member: 2, seed: 0.0 }),
            signed(1, key(3), Tx::Exit { member: 2 }),
        ],
    };
    r.commit_block_unchecked(&block).expect("exit commits");

    // The set that decides H+1 is the one block H left.
    let next = r.live_validator_set();
    assert!(!next.contains(&(consensus_key(2), 1)), "exited validator must be absent from H+1");
    assert_eq!(next.len(), 3);
}

#[test]
fn height_gaps_are_rejected() {
    let blocks = block_stream(4, 3, 2, 0x1111);
    let mut r = Replica::new(genesis(4));
    r.commit_block_unchecked(&blocks[0]).unwrap();
    let err = r.commit_block_unchecked(&blocks[2]);
    assert!(err.is_err(), "skipping a height must fail");
}

/// Commit one block to every replica, at the app hash the first holds.
fn commit_all(replicas: &mut [&mut Replica], height: u64, time_secs: u64, txs: Vec<SignedTx>) {
    let block = Block { height, time_secs, app_hash: replicas[0].app_hash(), txs };
    for r in replicas.iter_mut() {
        r.commit_block_unchecked(&block).expect("commit");
    }
}

/// **A halt is a pause through the replica too.** Blocks a day apart from
/// day 100, a sale due thirty days on in the first; then no block for
/// six days across its date; then a block a day again. The block that
/// resumes advances the ledger one epoch (`State::pauses`), so the sale stays
/// live through the halt and defaults the day after its ledger date has
/// passed, six days later than its calendar date. Two replicas, one of them
/// reopened from its store past a snapshot, hold one app hash and one record
/// of the halt.
///
/// Mutation that bites: force the days paused to 0 in `State::begin_block`;
/// the resuming block jumps to day 134 and marks the sale a default there.
#[test]
fn a_halt_between_two_blocks_pauses_the_ledger_on_every_replica() {
    let dir = std::env::temp_dir().join(format!("edet-test-halt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut durable = Replica::open(&dir, genesis(3), 4).expect("open");
    let mut memory = Replica::new(genesis(3));
    let sale = SignedTx {
        tx: Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 100.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        nonce: edet_node::block::counter_nonce(0),
        not_after_epoch: 105,
        signers: vec![key(1), key(2)],
        signatures: vec![],
    };
    let mut height = 0u64;
    let mut block = |rs: &mut [&mut Replica], day: u64, txs: Vec<SignedTx>| {
        height += 1;
        commit_all(rs, height, epoch_start(day) + 5, txs);
    };
    block(&mut [&mut durable, &mut memory], 100, vec![sale]);
    let row = *memory.state.contracts.keys().next().expect("the sale booked");
    assert_eq!(memory.state.contracts[&row].maturity_epoch, 130);
    for day in 101..=127 {
        block(&mut [&mut durable, &mut memory], day, Vec::new());
    }
    assert_eq!((memory.state.epoch, memory.state.paused_days()), (127, 0), "a block a day pauses nothing");

    // Days 128 to 133 have no block.
    block(&mut [&mut durable, &mut memory], 134, Vec::new());
    assert_eq!((memory.state.epoch, memory.state.paused_days()), (128, 6), "the ledger resumes a day on");
    assert_eq!(memory.state.calendar_epoch(130), 136, "the sale's date fell six days later");
    for day in 135..=136 {
        block(&mut [&mut durable, &mut memory], day, Vec::new());
    }
    assert_eq!(memory.state.epoch, 130);
    assert_eq!(memory.state.contracts[&row].status, edet_state::types::ContractStatus::Active, "due today, live");
    block(&mut [&mut durable, &mut memory], 137, Vec::new());
    assert_eq!(memory.state.contracts[&row].status, edet_state::types::ContractStatus::Expired, "past its date");

    assert_eq!(durable.app_hash(), memory.app_hash(), "one ledger on both");
    let want = (durable.height, durable.app_hash(), durable.state.pauses.clone());
    drop(durable);
    let reopened = Replica::open(&dir, genesis(3), 4).expect("reopen");
    assert_eq!((reopened.height, reopened.app_hash(), reopened.state.pauses.clone()), want, "and off the store");
    let _ = std::fs::remove_dir_all(&dir);
}
