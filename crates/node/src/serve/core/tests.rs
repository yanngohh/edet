//! Tests of the node core: the screens, the rate limiters and the read caches.

use edet_state::tx::Tx;
use edet_state::types::Party;

use crate::block::{dev_secret, sign_tx};
use crate::serve::auth::now_unix_secs;
use crate::serve::dev_genesis;
use crate::serve::driver::lock_probe;
use crate::serve::refusal::{ET_ING_DUPLICATE, ET_ING_RATE};
use crate::serve::views::{member, member_address_bytes, members, network_on, Page};

use super::*;

/// A signed, well-formed transaction from a member with no bond headroom
/// left.
/// Two accounts nobody has backed, and their signing secrets.
fn broke_pair(core: &mut NodeCore) -> (u64, u64) {
    let st = &mut core.replica.state;
    let a = st.new_account(vec![crate::block::pubkey_of(&dev_secret(90))]);
    let b = st.new_account(vec![crate::block::pubkey_of(&dev_secret(91))]);
    (a, b)
}

fn broke_tx(a: u64, b: u64, n: u64) -> SignedTx {
    sign_tx(
        crate::block::DEV_CHAIN_ID,
        Tx::Sale {
            seller: Party::Member(b),
            buyer: Party::Member(a),
            amount: 40.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        crate::block::counter_nonce(n),
        30,
        &[dev_secret(90), dev_secret(91)],
    )
    .expect("sign")
}

fn bonded_tx(n: u64) -> SignedTx {
    sign_tx(
        crate::block::DEV_CHAIN_ID,
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 40.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        crate::block::counter_nonce(n),
        30,
        &[dev_secret(0), dev_secret(1)],
    )
    .expect("sign")
}

/// The gap this screen closes: without it the bond binds only at `apply`,
/// i.e. after the transaction has already been gossiped, proposed,
/// ordered and committed — so an exhausted member still consumes the
/// whole consensus round the bond exists to protect.
#[test]
fn the_ingress_screen_drops_a_bonded_out_transaction_before_mempool_or_gossip() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    // Two accounts the community has put NOTHING behind — the exhausted
    // payer this screen exists for, and the shape a spam ring actually
    // takes. Neither has capacity, so neither has headroom, so neither
    // gets the free allowance: the write floor for free keys is zero.
    let (a, b) = broke_pair(&mut core);
    core.replica.state.params.bond_free_allowance = 0;
    assert!(
        core.replica.state.bond_headroom(a) < core.replica.state.params.dust,
        "fixture must have an exhausted payer"
    );

    let queued = core.submit(broke_tx(a, b, 1));

    // And the member is told it was the bond, in the gate's own code.
    assert_eq!(
        queued,
        Err(edet_state::errors::ET_BOND_EXHAUSTED),
        "a screened transaction must not be relayed to peers"
    );
    assert_eq!(core.mempool.len(), 0, "nor queued for a block");
}

/// The screen must agree with the gate, not exceed it: the same
/// transaction from a member still inside its allowance is admitted and
/// gossiped as before.
#[test]
fn the_ingress_screen_admits_traffic_the_gate_would_admit() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    assert!(core.replica.state.params.bond_free_allowance > 0);

    let queued = core.submit(bonded_tx(2));

    assert_eq!(queued, Ok(()), "an affordable transaction must still be relayed");
    assert_eq!(core.mempool.len(), 1, "and queued");
}

/// Screening must never touch the recovery path, or a saturated member
/// could not get its discharge into a block at all — the ingress version
/// of the exemption that keeps a default from becoming absorbing.
#[test]
fn the_ingress_screen_never_blocks_a_free_class() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    let (a, _b) = broke_pair(&mut core);
    core.replica.state.params.bond_free_allowance = 0;
    assert!(core.replica.state.bond_headroom(a) < core.replica.state.params.dust);

    // A free class the exhausted member signs alone. `Exit` rather than a
    // `Settle` on a contract that does not exist yet: an envelope naming an
    // unissued id is kept out of the mempool on its own account, and this
    // probe is about the bond screen.
    let exit = sign_tx(
        crate::block::DEV_CHAIN_ID,
        Tx::Exit { member: a },
        crate::block::counter_nonce(3),
        30,
        &[dev_secret(90)],
    )
    .expect("sign");
    let queued = core.submit(exit);

    assert_eq!(queued, Ok(()), "a zero-bond class must pass the screen at any headroom");
    assert_eq!(core.mempool.len(), 1);
}

/// **A cold members read computes on the generation's copy and keeps what
/// it computed there.** Every founder's cut is cold on the first read and
/// computed on the copy, within the read's budget; the second read at the
/// same generation shares the copy, finds every cut on it and takes no
/// second copy of the ledger.
#[test]
fn a_cold_members_read_computes_on_the_generations_copy_and_keeps_it_there() {
    let core = NodeCore::new(0, dev_genesis(5));
    assert!((0..5).all(|id| core.capacity_cached_only(id).is_none()), "nothing is cached before a read");
    let copies = lock_probe::copies();
    let value = members(&core, Some(0), Page::first());
    let rows = value.as_array().expect("an unpaged read is a bare array");
    assert!(rows.iter().all(|r| r.get("capacity").is_some()), "every computed capacity was patched in");
    assert!((0..5).all(|id| core.capacity_cached_only(id).is_some()), "and kept with the copy");

    let again = members(&core, Some(0), Page::first());
    assert_eq!(again, value, "the second read serves the same page off the same copy");
    assert_eq!(lock_probe::copies() - copies, 1, "one copy for the generation");
}

/// A community whose seed member 0 owes something: 10,000 borrowed from
/// seed member 1 (uncovered — a founding seed member's capacity is zero),
/// and a newcomer staked 20,000 by seed member 0. New credit reads 0's
/// seed net of what 0 owes (`State::seed_available`), so the newcomer's
/// capacity is the 15,000 left, not the 20,000 staked.
fn owing_seed_member() -> (NodeCore, u64) {
    let mut core = NodeCore::new(0, dev_genesis(2));
    let st = &mut core.replica.state;
    // φ off: the fixture measures the served cut, and its stakes are whole.
    st.params.stake_fraction = 1.0;
    let newcomer = st.new_account(vec![[0x4E; 32]]);
    let (key0, key1) = (st.members[&0].keys[0], st.members[&1].keys[0]);
    edet_state::apply(
        st,
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 10_000.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        [0x51; 32],
        30,
        &[key0, key1],
        0,
    )
    .expect("seed member 0 borrows");
    st.place_stake(0, newcomer, 20_000.0);
    (core, newcomer)
}

/// **The capacity a node serves is the capacity the ledger grants.** A
/// cut read on the DECLARED seeds serves, wherever a seed member owes
/// something, more capacity than `State::capacity_of` grants — and a
/// wallet then offers credit the ledger books uncovered.
#[test]
fn served_capacity_is_the_ledgers_where_a_seed_member_owes() {
    let (core, newcomer) = owing_seed_member();
    let st = &core.replica.state;
    let granted = st.capacity_of(newcomer);
    assert!(st.members[&0].debt_out > 0, "the fixture needs a seed member that owes");
    assert!(granted < st.gross_capacity_of_set(&[newcomer]), "and a cut that the debt moves, or this proves nothing");

    let rows = members(&core, Some(newcomer), Page::first());
    let row = rows
        .as_array()
        .expect("rows")
        .iter()
        .find(|r| r["id"] == newcomer)
        .expect("the row")
        .clone();
    assert_eq!(row["capacity"].as_f64(), Some(granted), "the list serves the ledger's capacity: {row}");
    assert_eq!(row["backing"].as_f64(), Some(st.backing(newcomer)), "and its backing: {row}");
    let detail = member(&core, newcomer, Some(newcomer));
    assert_eq!(detail["capacity"].as_f64(), Some(granted), "and so does the detail: {detail}");
    assert_eq!(detail["backing"].as_f64(), Some(st.backing(newcomer)));
}

/// **The capacity a node serves is the ledger's where the pool
/// reroutes.** A debtor who declares no seed draws on ONE pooled flow,
/// and a reading may move it (`flow::capacity_in`): Y's purchase took the
/// only route there was, through `a`; once `b` backs Y too, the ledger
/// grants X the whole of `a`'s stake by moving Y's flow onto `b`. A cut
/// read with every hold fixed — the forward reading, what a copy of the
/// cut's inputs alone answers — serves X half of what the ledger grants,
/// and a wallet then prices X's credit on a figure the ledger does not
/// hold.
///
/// Mutation that bites: compute the served cut forward-only on the copy
/// (`flow::capacity` over `edges`, `reserved`, `committed` and
/// `seed_available`, in place of `State::capacity_raw` in
/// `Generation::capacity`); X is served 49.75 where the ledger grants 100.
#[test]
fn served_capacity_is_the_ledgers_where_the_pool_reroutes() {
    let mut core = NodeCore::new(0, dev_genesis(2));
    let st = &mut core.replica.state;
    // φ off: the fixture measures the reroute, and its stakes are whole.
    st.params.stake_fraction = 1.0;
    let (ky, kx) = ([0x59; 32], [0x58; 32]);
    let a = st.new_account(vec![[0x41; 32]]);
    let b = st.new_account(vec![[0x42; 32]]);
    let y = st.new_account(vec![ky]);
    let x = st.new_account(vec![kx]);
    st.place_stake(0, a, 100.0);
    st.place_stake(a, y, 100.0);
    let k1 = st.members[&1].keys[0];
    edet_state::apply(
        st,
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(y),
            amount: 50.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        [0x5A; 32],
        30,
        &[k1, ky],
        0,
    )
    .expect("Y buys on the one route there is");
    assert!(st.contracts.values().any(|c| c.debtor == y && c.covered && c.pooled > 0), "a pooled draw");
    st.place_stake(0, b, 100.0);
    st.place_stake(b, y, 100.0);
    st.place_stake(a, x, 100.0);

    let st = &core.replica.state;
    let granted = st.capacity_of(x);
    let forward = edet_state::State::from_minor(edet_kernel::flow::capacity(
        &*st.edges,
        &st.reserved,
        &st.committed,
        &st.seed_available(),
        &[x as usize],
        st.flow_n(),
        u64::MAX,
    ));
    assert!(granted > forward, "the fixture must need the reroute: {granted} against {forward}");

    let rows = members(&core, Some(x), Page::first());
    let row = rows
        .as_array()
        .expect("rows")
        .iter()
        .find(|r| r["id"] == x)
        .expect("the row")
        .clone();
    assert_eq!(row["capacity"].as_f64(), Some(granted), "the list serves the ledger's capacity: {row}");
    let detail = member(&core, x, Some(x));
    assert_eq!(detail["capacity"].as_f64(), Some(granted), "and so does the detail: {detail}");
}

/// Commit `txs` as the next block through the one door a block enters by.
fn commit(core: &mut NodeCore, time_secs: u64, txs: Vec<SignedTx>) {
    let block = Block { height: core.head() + 1, time_secs, app_hash: core.replica.app_hash(), txs };
    core.commit_decided(&block, b"certificate").expect("commit the decided block");
}

/// **A seed member's debt is a cut input.** A seed member repaying in kind
/// moves every cut through it while no declaration moves, and the answer
/// cached before the block is not served after it.
#[test]
fn a_cached_capacity_does_not_outlive_its_seed_members_debt() {
    let (mut core, newcomer) = owing_seed_member();
    let before = member(&core, newcomer, Some(newcomer))["capacity"].as_f64();
    assert!(core.capacity_cached_only(newcomer).is_some(), "the first read banks its cut");

    // Seed member 0 pays back the 10,000 it owes member 1, in kind.
    let repay = sign_tx(
        crate::block::DEV_CHAIN_ID,
        Tx::repayment(0, 1, 10_000.0),
        crate::block::counter_nonce(1),
        30,
        &[dev_secret(0), dev_secret(1)],
    )
    .expect("sign");
    let hash = repay.hash().expect("hash");
    commit(&mut core, 1_000, vec![repay]);
    assert_eq!(core.tx_outcome(&hash), Some(Ok(())), "the repayment applied");
    assert_eq!(core.replica.state.members[&0].debt_out, 0, "and the debt is gone");
    let granted = core.replica.state.capacity_of(newcomer);
    assert_ne!(Some(granted), before, "the fixture must move the cut");
    assert_eq!(core.capacity_cached_only(newcomer), None, "the old answer is dropped");
    let after = member(&core, newcomer, Some(newcomer));
    assert_eq!(after["capacity"].as_f64(), Some(granted), "{after}");
}

/// **The caches are keyed on the generation, and the generation is what a
/// block can have written.** An empty block inside the epoch keeps every
/// cached capacity (an idle chain commits one a second); a block carrying
/// a covered purchase moves the reservation maps, and nothing computed
/// before it is served after it. A member's read compares no map: the
/// key is one number.
///
/// Mutation that bites: drop the generation's move from `commit_decided`;
/// the capacity cached before the purchase is served after it.
#[test]
fn a_block_that_moves_a_reservation_drops_the_cached_capacities_and_an_empty_one_keeps_them() {
    let mut core = NodeCore::new(0, dev_genesis(2));
    let buyer = core.replica.state.new_account(vec![crate::block::pubkey_of(&dev_secret(9))]);
    core.replica.state.place_stake(0, buyer, 500.0);
    let read = |core: &NodeCore| member(core, buyer, Some(buyer))["capacity"].as_f64();
    let before = read(&core).expect("a capacity");
    assert!(before > 0.0, "the stake carries the buyer");
    assert_eq!(core.capacity_cached_only(buyer), Some(before), "the read banked its cut");

    commit(&mut core, 1_000, Vec::new());
    assert_eq!(core.capacity_cached_only(buyer), Some(before), "an empty block moves no cut input");

    let purchase = sign_tx(
        crate::block::DEV_CHAIN_ID,
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(buyer),
            amount: 100.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        crate::block::counter_nonce(2),
        30,
        &[dev_secret(1), dev_secret(9)],
    )
    .expect("sign");
    let hash = purchase.hash().expect("hash");
    let reserved = (*core.replica.state.reserved).clone();
    commit(&mut core, 1_001, vec![purchase]);
    assert_eq!(core.tx_outcome(&hash), Some(Ok(())), "the purchase applied");
    assert_ne!(*core.replica.state.reserved, reserved, "and it reserved the buyer's flow");
    let granted = core.replica.state.capacity_of(buyer);
    assert!(granted < before, "the cover it drew is gone from the buyer's capacity");
    assert_eq!(core.capacity_cached_only(buyer), None, "nothing cached before the block survives it");
    assert_eq!(read(&core), Some(granted), "and the next read serves the ledger's");
}

/// **The metrics page reads what the core keeps** (`NodeCore::gauges`):
/// the head, its time and the generation a block carrying a transaction
/// moves, the pools, every limiter's table once under a name of its own,
/// and a halt.
///
/// Mutations that bite: name two tables alike, or read the halt as never.
#[test]
fn the_gauges_read_what_the_core_keeps() {
    let mut core = NodeCore::new(0, dev_genesis(2));
    let before = core.gauges();
    commit(&mut core, 1_000, vec![bonded_tx(0)]);
    let g = core.gauges();
    assert_eq!((g.height, g.tip_secs, g.halted), (1, 1_000, false));
    assert_eq!(g.generation, before.generation + 1, "a block carrying a transaction moves the generation");
    assert_eq!((g.mempool, g.pending), (0, 0));
    let names: std::collections::BTreeSet<&str> = g.limiters.iter().map(|(name, _)| *name).collect();
    assert_eq!((names.len(), g.limiters.len()), (12, 12), "each table once, by a name of its own");
    assert!(names.contains("member_read"), "and the member's read budget is served beside the others");
    assert!(names.contains("gossip_validator"), "and each validator's gossip budget");
    assert!(g
        .limiters
        .iter()
        .all(|(_, t)| t.max == RATE_LIMIT_MAX_KEYS && t.refused_full == 0));
    assert!(g.corridors.is_empty(), "no corridor is open");
    core.replica.halt_for_consensus_log("a probe".into());
    assert!(core.gauges().halted, "a halt reads");
}

/// **`/network`'s `moved_at` is the height of the last block that wrote
/// what a read serves**: an empty block inside the epoch keeps it, a block
/// carrying a transaction and one closing an epoch each move it to their
/// own height, the view serves it beside a head that has gone past it, and
/// a core opened over a store starts at the head it opened at, so a wallet
/// reads everything again after a restart.
///
/// Mutations that bite: move it at every block that took its height (the
/// empty block moves it), serve the head under its name, or open it at
/// zero (the reopened core says nothing moved since genesis).
#[test]
fn moved_at_is_the_last_block_that_wrote_what_a_read_serves() {
    let dir = std::env::temp_dir().join(format!("edet-core-moved-at-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut core = NodeCore::from_replica(0, Replica::open(&dir, dev_genesis(2), 0).expect("open"));
    let moved = |core: &NodeCore| core.read_base().moved_at;
    assert_eq!((core.head(), moved(&core)), (0, 0), "a fresh store opens at its head");

    commit(&mut core, 1_000, Vec::new());
    assert_eq!((core.head(), moved(&core)), (1, 0), "an empty block inside the epoch moves nothing a read serves");
    commit(&mut core, 1_001, vec![bonded_tx(0)]);
    assert_eq!(moved(&core), 2, "a block carrying a transaction moves it to its height");
    commit(&mut core, 1_002, Vec::new());
    assert_eq!((core.head(), moved(&core)), (3, 2), "and the next empty one keeps it");
    let epoch = core.replica.state.epoch;
    commit(&mut core, 1_000 + edet_kernel::constants::EPOCH_SECS, Vec::new());
    assert_ne!(core.replica.state.epoch, epoch, "the fixture must close an epoch");
    assert_eq!(moved(&core), 4, "a block closing an epoch moves it, empty or not");
    commit(&mut core, 1_001 + edet_kernel::constants::EPOCH_SECS, Vec::new());

    let cfg = crate::serve::Config {
        index: 0,
        listen_port: 0,
        peers: vec![],
        allow_unsigned: false,
        data_dir: None,
        snapshot_interval: 0,
        prune_margin_blocks: crate::replica::DEFAULT_PRUNE_MARGIN_BLOCKS,
        bind_all: false,
        cors_ports: vec![],
        trust_forwarded_for: false,
        ipv6_source_prefix: crate::serve::DEFAULT_IPV6_SOURCE_PREFIX,
        ipv6_coarse_factor: COARSE_SOURCE_FACTOR,
        dry_run_permits: crate::serve::default_dry_run_permits(),
        recovered_from: None,
    };
    let view = network_on(&core.read_base(), &cfg, None);
    assert_eq!((view["height"].as_u64(), view["moved_at"].as_u64()), (Some(5), Some(4)), "{view}");

    drop(core);
    let core = NodeCore::from_replica(0, Replica::open(&dir, dev_genesis(2), 0).expect("reopen"));
    assert_eq!((core.head(), moved(&core)), (5, 5), "opened over a store, it starts at the head");
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A commit that fails moves no generation, and a block the disk
/// refused leaves the replica halted.** The block applied in place and is
/// not on the log: the cached ledger is not advanced to it, and every
/// read answers 503 (`http::halt_guard`) rather than serving it. The disk
/// filling is induced as `tests/malachite_wal.rs` does it.
///
/// Mutation that bites: drop the height guard from the generation's move
/// in `commit_decided`. The generation advances on a block that never
/// committed.
#[cfg(target_os = "linux")]
#[test]
fn a_block_the_disk_refused_moves_no_generation_and_halts_the_replica() {
    use std::os::fd::AsRawFd;
    let dir = std::env::temp_dir().join(format!("edet-core-wal-full-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let replica = Replica::open(&dir, dev_genesis(2), 0).expect("open");
    let mut core = NodeCore::from_replica(0, replica);
    commit(&mut core, 1_000, Vec::new());

    let want = dir.join("wal.bin").canonicalize().expect("the block log exists");
    let wal = std::fs::read_dir("/proc/self/fd")
        .expect("procfs")
        .filter_map(|e| e.ok())
        .find(|e| std::fs::read_link(e.path()).is_ok_and(|p| p == want))
        .and_then(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .expect("a descriptor open on the block log");
    let full = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/full")
        .expect("/dev/full");
    assert_eq!(unsafe { libc::dup2(full.as_raw_fd(), wal) }, wal, "dup2");

    let generation = core.generation;
    let block =
        Block { height: core.head() + 1, time_secs: 1_001, app_hash: core.replica.app_hash(), txs: vec![bonded_tx(0)] };
    let refused = core.commit_decided(&block, b"certificate").expect_err("the disk is full");
    assert!(matches!(refused, ReplicaError::Store(_)), "unexpected error: {refused:?}");
    assert!(core.replica.halted().is_some(), "the replica stopped");
    assert_eq!(core.generation, generation, "and no cache was moved onto a block that did not commit");
    assert_eq!(core.head(), 1, "the head did not advance");
    let _ = std::fs::remove_dir_all(&dir);
}

/// **`/network`'s sums are computed once per generation**: served from
/// the cache between blocks that write nothing, recomputed after one that
/// does. A fixture writing the ledger behind the cache is not seen until it
/// says so (`moved`) — which is the cache answering, not the book.
#[test]
fn the_networks_sums_are_computed_once_per_generation() {
    let mut core = NodeCore::new(0, dev_genesis(2));
    let buyer = core.replica.state.new_account(vec![crate::block::pubkey_of(&dev_secret(9))]);
    core.replica.state.place_stake(0, buyer, 500.0);
    let open = |core: &NodeCore| core.read_base().copy.network_aggregates().contracts_open();
    assert_eq!(open(&core), 0);

    let purchase = |n: u64, amount: f64| {
        sign_tx(
            crate::block::DEV_CHAIN_ID,
            Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Member(buyer),
                amount,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            crate::block::counter_nonce(n),
            30,
            &[dev_secret(1), dev_secret(9)],
        )
        .expect("sign")
    };
    commit(&mut core, 1_000, vec![purchase(3, 50.0)]);
    assert_eq!(open(&core), 1, "a block that books a row moves the count");
    commit(&mut core, 1_001, Vec::new());
    assert_eq!(open(&core), 1, "and an empty one keeps it");

    // Written behind the cache: the same sale applied to the ledger directly.
    let (k1, kb) = (core.replica.state.members[&1].keys[0], core.replica.state.members[&buyer].keys[0]);
    edet_state::apply(
        &mut core.replica.state,
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(buyer),
            amount: 60.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        [0x77; 32],
        30,
        &[k1, kb],
        1_001,
    )
    .expect("a second purchase");
    assert_eq!(open(&core), 1, "served from the generation's sums, not a walk of the book");
    core.moved();
    assert_eq!(open(&core), 2, "and recomputed once the generation moves");
}

/// **`/network`'s seed headroom is one of those sums**: it folds over every
/// seed member's rows through the live roll, and computed per request it was
/// what grew `/network`'s cost with the ledger, 0.95 ms a read at 5,000 seed
/// members against 0.14 ms at 1,000. Three reads at one generation compute
/// it once; written behind the cache, the served figure moves once the
/// generation does.
///
/// Mutation that bites: serve the headroom of the copy at each read again,
/// and three reads compute it three times.
#[test]
fn the_networks_seed_headroom_is_computed_once_per_generation() {
    use crate::serve::views::HEADROOM_READS;
    let mut core = NodeCore::new(0, dev_genesis(2));
    let served = |core: &NodeCore| network_on(&core.read_base(), &test_config(), None)["seed_headroom"].as_f64();
    HEADROOM_READS.with(|r| r.set(0));
    let before = served(&core).expect("served");
    assert_eq!((served(&core), served(&core)), (Some(before), Some(before)));
    assert_eq!(HEADROOM_READS.with(|r| r.get()), 1, "three reads at one generation compute it once");
    assert!(before > 1.0, "the fixture must leave room to spend: {before}");
    assert_eq!(core.read_base().copy.network_aggregates().seed_headroom(), before);
    core.replica.state.seed_amended_this_epoch += edet_state::State::to_minor(1.0);
    core.moved();
    let after = served(&core).expect("served");
    assert!(after < before, "and recomputed once the generation moves: {after} against {before}");
}

/// A node's configuration as the views read it, nothing listening.
fn test_config() -> crate::serve::Config {
    crate::serve::Config {
        index: 0,
        listen_port: 0,
        peers: vec![],
        allow_unsigned: false,
        data_dir: None,
        snapshot_interval: 0,
        prune_margin_blocks: crate::replica::DEFAULT_PRUNE_MARGIN_BLOCKS,
        bind_all: false,
        cors_ports: vec![],
        trust_forwarded_for: false,
        ipv6_source_prefix: crate::serve::DEFAULT_IPV6_SOURCE_PREFIX,
        ipv6_coarse_factor: COARSE_SOURCE_FACTOR,
        dry_run_permits: crate::serve::default_dry_run_permits(),
        recovered_from: None,
    }
}

/// **A node says how far back it still serves a syncing peer**, on
/// `/network` and on the metrics page, and both move as its store prunes. A
/// node below every peer's floor cannot take the blocks it missed, and
/// nothing said so but a height that stood still: its peers' floors were held
/// inside the consensus engine's sync and no surface carried them.
///
/// Mutation that bites: serve the head, or a floor of one, and the pruned
/// store reads otherwise.
#[test]
fn the_history_floor_is_served_and_moves_as_the_store_prunes() {
    let dir = std::env::temp_dir().join(format!("edet-core-history-floor-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut core = NodeCore::open(0, dev_genesis(2), dir.to_str(), 4, 8).expect("open");
    let cfg = crate::serve::Config { snapshot_interval: 4, prune_margin_blocks: 8, ..test_config() };
    let floor = |core: &NodeCore| network_on(&core.read_base(), &cfg, None)["history_floor"].as_u64();
    commit(&mut core, 1_000, Vec::new());
    assert_eq!(floor(&core), Some(1), "a store that pruned nothing serves from the first block");
    for t in 1_001..1_040 {
        commit(&mut core, t, Vec::new());
    }
    core.replica.settle_history().expect("hand over the compaction in flight");
    let held = core.replica.history_min_height();
    assert!(held > 1 && held < core.head(), "the fixture must prune: floor {held}, head {}", core.head());
    assert_eq!(floor(&core), Some(held), "/network serves the floor the engine answers its peers");
    assert_eq!(core.gauges().history_floor, held, "and so does the metrics page");
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A detail read owes its cut to the caller, never to an anonymous
/// one.** An anonymous read computes no cut and keeps none; the member's
/// own read computes the ledger's cut on the generation's copy and keeps
/// it there.
#[test]
fn a_member_read_computes_its_cut_on_the_copy_and_never_for_an_anonymous_caller() {
    let (core, newcomer) = owing_seed_member();
    let anon = member(&core, newcomer, None);
    for field in ["capacity", "backing", "conferrable"] {
        assert!(anon.get(field).is_none(), "{field} served anonymously: {anon}");
    }
    assert_eq!(core.capacity_cached_only(newcomer), None, "an anonymous read owes no cut and computes none");

    let detail = member(&core, newcomer, Some(newcomer));
    assert_eq!(detail["capacity"].as_f64(), Some(core.replica.state.capacity_of(newcomer)));
    assert_eq!(detail["conferrable"].as_f64(), Some(core.replica.state.conferrable(newcomer)));
    assert!(core.capacity_cached_only(newcomer).is_some(), "the cut is kept with the copy");
}

/// **A member's own read owes its operation-bond block to the permit, once a
/// generation.** The block reads the graph (the seed's reach, the seat reach,
/// a search per buyer), and built on the request's worker it cost every own
/// read of a 500,000-account node 6 ms, unbounded by any permit. With the cut
/// already banked the read still owes the block; once computed, a second
/// read at the generation owes nothing and serves the same detail, as does a
/// validator's; an anonymous caller is owed no block.
///
/// Mutations that bite: build the block in `member_view` again, and the
/// banked cut leaves the read owing nothing; keep no block with the
/// generation, and the second read owes it again.
#[test]
fn a_members_own_read_banks_its_operation_bond_block_with_the_generation() {
    use crate::serve::views::member_detail;
    let (core, newcomer) = owing_seed_member();
    let base = core.read_base();
    base.copy.capacity(newcomer);
    let first = member_detail(&base, newcomer, Some(newcomer));
    assert!(first.owes_cut(), "the cut is banked, and the read still owes the block");
    let served = first.finish(&base.copy);
    let exact = edet_view::disclose::member(&core.replica.state, newcomer, Some(newcomer));
    assert_eq!(served["operation_bond"], exact["operation_bond"], "the block the ledger's own view builds");
    assert!(served["operation_bond"]["seat_reach"].is_number(), "{served}");

    let again = member_detail(&base, newcomer, Some(newcomer));
    assert!(!again.owes_cut(), "a second read at the generation owes nothing");
    assert_eq!(again.finish(&base.copy), served);

    let anon = member_detail(&base, newcomer, None);
    assert!(!anon.owes_cut(), "an anonymous caller is owed no block");
    assert!(anon.finish(&base.copy).get("operation_bond").is_none(), "nor served one");
    let validator = member_detail(&base, newcomer, Some(0));
    assert!(!validator.owes_cut(), "a validator reads the block the member's read banked");
    assert_eq!(validator.finish(&base.copy)["operation_bond"], served["operation_bond"]);
}

/// An envelope with the given window, claiming `signers` and carrying no
/// signature — the proposer's batch reads keys, not signatures.
fn claimed(tx: Tx, n: u64, not_after_epoch: u64, signers: Vec<edet_state::types::Key>) -> SignedTx {
    SignedTx { tx, nonce: crate::block::counter_nonce(n), not_after_epoch, signers, signatures: vec![] }
}

/// **A co-signer who did not submit can ask the outcome by the digest
/// it signed.** The hash covers every signature, so the buyer whose code
/// a seller completed never holds it; the id is what both signed, and it
/// answers the same outcome. Keyed by the hash alone, the id answered
/// nothing.
#[test]
fn an_outcome_is_keyed_by_the_envelope_id_as_well_as_by_its_hash() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    let epoch = 10;
    core.replica.state.begin_block(edet_kernel::constants::epoch_start(epoch));
    let sale = || Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 5.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let ok = sign_tx(
        crate::block::DEV_CHAIN_ID,
        sale(),
        crate::block::counter_nonce(1),
        epoch + 5,
        &[dev_secret(0), dev_secret(1)],
    )
    .expect("sign");
    let refused = sign_tx(
        crate::block::DEV_CHAIN_ID,
        sale(),
        crate::block::counter_nonce(2),
        epoch + 5,
        &[dev_secret(0), dev_secret(1)],
    )
    .expect("sign");
    let block = Block {
        height: 1,
        time_secs: edet_kernel::constants::epoch_start(epoch),
        app_hash: [0; 32],
        txs: vec![ok.clone(), refused.clone()],
    };
    core.record_outcomes(&block, vec![Ok(()), Err(edet_state::Error("ET-BND-001"))]);
    let chain = core.replica.state.chain_id.clone();
    assert!(matches!(core.tx_outcome(&ok.hash().expect("hash")), Some(Ok(()))), "the submitter's key");
    assert!(matches!(core.tx_outcome(&ok.id(&chain).expect("id")), Some(Ok(()))), "the co-signer's key");
    assert!(
        matches!(core.tx_outcome(&refused.id(&chain).expect("id")), Some(Err(e)) if e.0 == "ET-BND-001"),
        "a refusal reaches the co-signer by the same key"
    );
    assert_ne!(ok.hash().expect("hash"), ok.id(&chain).expect("id"), "two keys, one outcome");
    // The window counts keys, so it still holds OUTCOME_CAP / 2 transactions.
    assert_eq!(core.reads.outcomes_len(), 4);
}

/// **A head of envelopes that can never pass does not stall proposals.**
/// Taken as the first `max` queued entries and filtered afterwards, with
/// only a commit removing anything, a batch lets `max` entries no block
/// will ever carry hold the front for good, and the proposer builds empty
/// blocks over a queue with good transactions behind them.
#[test]
fn a_head_of_dead_envelopes_is_evicted_and_does_not_stall_the_batch() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    let epoch = 10;
    core.replica.state.begin_block(edet_kernel::constants::epoch_start(epoch));
    assert_eq!(core.replica.state.epoch, epoch);
    let (key0, key1) = (core.replica.state.members[&0].keys[0], core.replica.state.members[&1].keys[0]);
    let max = crate::block::MAX_TXS_PER_BLOCK;
    let accept = || Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 5.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let mut n = 0;
    // A window that has closed.
    for _ in 0..max {
        n += 1;
        assert!(core.mempool.push(claimed(accept(), n, epoch - 1, vec![key0, key1])));
    }
    // An envelope nobody the transition requires has signed.
    for _ in 0..max {
        n += 1;
        assert!(core.mempool.push(claimed(accept(), n, epoch + 5, vec![[0xAB; 32]])));
    }
    // An id the ledger has already recorded.
    n += 1;
    let replayed = claimed(accept(), n, epoch + 5, vec![key0, key1]);
    let id = replayed.id(&core.replica.state.chain_id).expect("an id");
    edet_state::apply(
        &mut core.replica.state,
        replayed.tx.clone(),
        id,
        replayed.not_after_epoch,
        &replayed.signers,
        edet_kernel::constants::epoch_start(epoch),
    )
    .expect("applied once, so its id is recorded");
    assert!(core.mempool.push(replayed));
    // And one good transaction behind all of them.
    n += 1;
    let good = claimed(accept(), n, epoch + 5, vec![key0, key1]);
    let good_hash = good.hash().expect("a hash");
    assert!(core.mempool.push(good));

    let batch = core.proposable_batch(max);
    assert_eq!(batch.len(), 1, "the good transaction is proposed");
    assert_eq!(batch[0].hash().expect("a hash"), good_hash);
    assert_eq!(core.mempool.len(), 1, "and everything that can never pass is gone");
}

/// What the bond screen leaves behind is not dead — a payer's headroom
/// comes back — so it stays queued, and the scan runs past it.
#[test]
fn the_batch_scans_past_what_the_bond_screen_leaves_behind_without_dropping_it() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    let (a, b) = broke_pair(&mut core);
    core.replica.state.params.bond_free_allowance = 0;
    let (ka, kb) = (core.replica.state.members[&a].keys[0], core.replica.state.members[&b].keys[0]);
    let max = crate::block::MAX_TXS_PER_BLOCK;
    let broke = |n| {
        claimed(
            Tx::Sale {
                seller: Party::Member(b),
                buyer: Party::Member(a),
                amount: 40.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            n,
            30,
            vec![ka, kb],
        )
    };
    for n in 0..max as u64 {
        assert!(core.mempool.push(broke(n)));
    }
    core.replica.state.params.bond_free_allowance = 32;
    let good = claimed(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 5.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        99_999,
        30,
        vec![core.replica.state.members[&0].keys[0], core.replica.state.members[&1].keys[0]],
    );
    assert!(core.mempool.push(good));
    assert!(
        !edet_state::bond::admits(&core.replica.state, &broke(0).tx, &broke(0).signers),
        "the head must be what the bond screen refuses, or this proves nothing"
    );

    let batch = core.proposable_batch(max);
    assert_eq!(batch.len(), 1, "the affordable transaction behind the head is proposed");
    assert_eq!(core.mempool.len(), max + 1, "and the refused ones stay queued, where they may recover");
}

/// A duplicate spends no token: the limiter is keyed on the member the
/// envelope is billed to, and a token consumed before the dedup let anyone
/// re-post a member's own envelope to drain that member's bucket. Two
/// hundred re-posts of one envelope, and a fresh one still queues.
#[test]
fn a_duplicate_submission_spends_no_token() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    let tx = bonded_tx(7);
    assert_eq!(core.submit(tx.clone()), Ok(()));
    for _ in 0..200 {
        assert_eq!(core.submit(tx.clone()), Err(ET_ING_DUPLICATE), "already queued");
    }
    assert_eq!(core.submit(bonded_tx(8)), Ok(()), "the bucket was not drained by the duplicates");
    assert_eq!(core.mempool.len(), 2);
}

/// **A refusal names the screen that refused** (`serve::refusal`): `/tx`
/// answered a bare `queued: false`, and the wallet read every refusal as
/// a bad signature. An envelope a party it names did not sign is
/// `ET-MEM-003`, as `apply` names it; a signer past its bucket
/// `ET-ING-002`, a rate the same envelope clears seconds later.
///
/// Mutation that bites: answer the bucket's refusal with the
/// authorisation screen's code in `submit`; the loop never reads
/// `ET-ING-002`.
#[test]
fn each_screen_names_its_refusal() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    let half = sign_tx(
        crate::block::DEV_CHAIN_ID,
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 40.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        crate::block::counter_nonce(1),
        30,
        &[dev_secret(0)],
    )
    .expect("sign");
    assert_eq!(core.submit(half), Err(edet_state::errors::ET_MEM_NOT_SIGNER), "the seller never signed it");

    core.freeze_limiters();
    let first = 100u64;
    let mut n = first;
    let refused = loop {
        match core.submit(bonded_tx(n)) {
            Ok(()) => n += 1,
            Err(code) => break code,
        }
        assert!(n - first <= TX_BUCKET_CAPACITY as u64, "the bucket never emptied");
    };
    assert_eq!(refused, ET_ING_RATE, "the signer's bucket is what refused it");
}

/// An envelope naming an id the ledger has not issued never enters the
/// mempool: it cannot succeed now, and a block slot is what it would cost.
#[test]
fn an_envelope_naming_an_unissued_id_is_not_queued() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    let future = core.replica.state.next_contract;
    let stx = sign_tx(
        crate::block::DEV_CHAIN_ID,
        Tx::Extend { contract: future, new_maturity_epoch: 90 },
        crate::block::counter_nonce(9),
        30,
        &[dev_secret(0), dev_secret(1)],
    )
    .expect("sign");
    assert_eq!(core.submit(stx), Err(edet_state::errors::ET_CTR_UNKNOWN), "named as the ledger names it");
    assert_eq!(core.mempool.len(), 0);
}

/// A transaction already in this mempool must not re-flood the network:
/// `submit` reports "newly accepted", and that is what the gossip hop is
/// conditioned on (`driver::submit`).
#[test]
fn a_resubmitted_transaction_is_not_gossiped_twice() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    let tx = bonded_tx(6);

    assert_eq!(core.submit(tx.clone()), Ok(()), "first submission is new");
    assert!(core.submit(tx).is_err(), "the same transaction again is not");
    assert_eq!(core.mempool.len(), 1);
}

/// A transaction can be affordable when it enters the mempool and
/// unaffordable by the time this node proposes, so the proposer takes a
/// second look rather than spending block space on it.
#[test]
fn the_proposer_drops_transactions_that_became_unaffordable() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    let (a, b) = broke_pair(&mut core);
    // Backed at admission, so it is affordable when it enters.
    core.replica.state.place_stake(0, a, 5_000.0);
    core.submit(broke_tx(a, b, 4)).expect("affordable at admission");
    assert_eq!(core.proposable_batch(512).len(), 1, "affordable at admission");

    // The standing behind the payer goes away underneath it.
    core.replica.state.edges.clear();
    core.replica.state.params.bond_free_allowance = 0;

    assert!(core.proposable_batch(512).is_empty(), "the proposer must leave it behind");
    assert_eq!(core.mempool.len(), 1, "without dropping it from the mempool, where it may recover");
}

/// **A payer's budget carries its envelopes into a batch once, not once
/// each.** A member whose headroom covers one bond queues a block's worth
/// of purchases, and an honest purchase is queued behind them. Screened
/// one by one against the ledger, each of the first passes on the
/// headroom that covers one: the batch is 512 of them, the honest
/// purchase waits, and the block refuses 511 at the gate. Screened on
/// what the batch's earlier picks leave (`bond::Batch`), the batch is the
/// one purchase the headroom carries and the honest one, the block
/// carries both, and the next purchase is one the gate refuses. What it
/// leaves behind costs no cut screening the queue does not: each of the
/// two parties under the establishment floor is measured once an
/// envelope by the allowance's question, and the batch adds a handful.
///
/// Mutation that bites: take nothing into the batch in
/// `bond::Batch::take`; the batch is the 512. Measure every failing bound
/// again in `Batch::covers`; the proposal computes 2,560 cuts.
#[test]
fn a_payers_budget_carries_its_envelopes_into_a_batch_once() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    let epoch = 10;
    let now = edet_kernel::constants::epoch_start(epoch);
    core.replica.state.begin_block(now);
    let (a, b) = broke_pair(&mut core);
    // Under the establishment floor, so no allowance: headroom for one
    // bond and the purchase it carries, never for two.
    core.replica.state.place_stake(0, a, 15.0);
    let bond = core.replica.state.params.bond_unit_minor();
    let headroom = core.replica.state.bond_headroom_minor(a);
    assert!((bond..2 * bond).contains(&headroom), "headroom {headroom} for one bond of {bond}");
    assert_eq!(edet_state::bond::free_remaining(&core.replica.state, a), 0, "and no allowance");
    let (ka, kb) = (core.replica.state.members[&a].keys[0], core.replica.state.members[&b].keys[0]);
    let (k0, k1) = (core.replica.state.members[&0].keys[0], core.replica.state.members[&1].keys[0]);
    let max = crate::block::MAX_TXS_PER_BLOCK;
    let purchase = |n| {
        claimed(
            Tx::Sale {
                seller: Party::Member(b),
                buyer: Party::Member(a),
                amount: 1.0,
                maturity_epochs: 30,
                arb: None,
                offline: None,
            },
            n,
            epoch + 5,
            vec![ka, kb],
        )
    };
    for n in 0..max as u64 {
        assert!(core.mempool.push(purchase(n)));
    }
    let honest = claimed(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 5.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        99_999,
        epoch + 5,
        vec![k0, k1],
    );
    assert!(core.mempool.push(honest.clone()));
    let last = purchase(max as u64 - 1);
    assert!(
        edet_state::bond::admits(&core.replica.state, &last.tx, &last.signers),
        "each purchase alone passes the screen, or this proves nothing"
    );

    let before = core.replica.gate_cache.queries();
    let batch = core.proposable_batch(max);
    let cuts = core.replica.gate_cache.queries() - before;
    assert_eq!(batch.len(), 2, "one purchase the headroom carries and the honest one, not {}", batch.len());
    assert!(cuts <= 8, "{cuts} cuts: the batch measures a payer once, not once an envelope");
    let hashes: Vec<_> = batch.iter().map(|t| t.hash().expect("a hash")).collect();
    assert_eq!(
        hashes,
        vec![purchase(0).hash().expect("a hash"), honest.hash().expect("a hash")],
        "the first purchase, and the honest one behind them"
    );
    assert_eq!(core.mempool.len(), max + 1, "what the batch leaves behind stays queued");

    // The block carries every envelope the batch holds, and the next
    // purchase is one the gate refuses.
    let st = &mut core.replica.state;
    let mut apply = |tx: &SignedTx| {
        let id = tx.id(&st.chain_id).expect("an id");
        edet_state::apply(st, tx.tx.clone(), id, tx.not_after_epoch, &tx.signers, now)
    };
    for tx in &batch {
        assert_eq!(apply(tx), Ok(()), "the block carries what the batch took");
    }
    assert_eq!(
        apply(&purchase(1)),
        Err(edet_state::Error(edet_state::errors::ET_BOND_EXHAUSTED)),
        "and the gate refuses the next purchase"
    );
}

/// `AddressIndex` must not get stuck at whatever membership it was first
/// built against — a member seated after the cache's first build has to
/// resolve too, and so does one seated in the same read as another was
/// retired, which leaves the member count where it was.
///
/// Mutation that bites: key the cache on the member count alone; the row
/// seated beside a retirement resolves to nobody.
#[test]
fn address_index_rebuilds_when_a_row_is_seated_or_retired() {
    let mut core = NodeCore::new(0, dev_genesis(1));
    let address_of =
        |core: &NodeCore, id: u64| member_address_bytes(&core.replica.state.members[&id]).expect("an address");
    let addr0 = address_of(&core, 0);
    assert_eq!(core.resolve_address(&addr0), Some(0), "cache builds on first lookup");

    let new_id = core
        .replica
        .state
        .add_seed_member(vec![[77u8; 32]], 25_000.0)
        .expect("add a second member after the cache already built once");
    let addr_new = address_of(&core, new_id);
    assert_eq!(
        core.resolve_address(&addr_new),
        Some(new_id),
        "a newly admitted member must resolve once the cache detects the length change, not stay stale"
    );

    // One row goes and another comes between two reads: the count is
    // what it was, and the cache still sees both moves.
    let st = &mut core.replica.state;
    st.members.remove(&new_id);
    st.key_index.remove(&[77u8; 32]);
    let third = st.new_account(vec![[78u8; 32]]);
    let addr_third = address_of(&core, third);
    assert_eq!(core.resolve_address(&addr_third), Some(third), "seated beside a retirement");
    assert_eq!(core.resolve_address(&addr_new), None, "the retired row's address names nobody");
}

/// The post-commit duties must hang off the DECIDED path, not off some
/// consensus driver that remembers to run them.
///
/// That the ENGINE goes through this entry point is the other half, gated
/// in `tests/malachite_http.rs` on `/head`'s `committed` counter, which
/// only this method advances. What this pins down is that the entry point
/// does its duties: the commit is counted, and a credential whose window
/// has closed is forgotten even on a node nobody is reading.
///
/// Mutation that bites: drop the `seen.prune` or the `gossip_seen.prune`
/// from `commit_decided`; the stale credential or post is still held after
/// the commit.
#[test]
fn the_decided_commit_path_runs_the_post_commit_bookkeeping() {
    use crate::serve::replay::{Admission, Holder};
    let mut core = NodeCore::new(0, dev_genesis(5));
    // A credential signed and seen an hour ago, as a store last read then
    // holds it: its window closed long before this commit.
    let then = now_unix_secs() - 3_600;
    assert_eq!(core.reads.seen().admit([7u8; 64], Holder::Member(0), then, then, 60), Admission::Fresh);
    assert_eq!(core.reads.seen().len(), 1);
    let validator = [9u8; 32];
    assert_eq!(
        core.gossip_seen
            .admit((validator, [1u8; 16]), Holder::Validator(validator), then, then, 60),
        Admission::Fresh
    );

    let block = Block { height: 1, time_secs: 1_000, app_hash: core.replica.app_hash(), txs: Vec::new() };
    core.commit_decided(&block, b"certificate").expect("commit the decided block");

    assert_eq!(core.reads.seen().len(), 0, "the commit forgets what no window can admit any more");
    assert_eq!(core.gossip_seen.len(), 0, "and so does the store of validators' posts");
    assert_eq!(core.committed_count, 1, "and the commit must be counted (`/head`'s `committed`)");
}

// --- the proposer's dry run -------------------------------------------------

/// The poison's amount: a sale of 41.00 breaks the invariants where it is
/// applied, on the thread that armed it (`replica::POISON_IN_APPLY`).
const POISON: f64 = 41.0;

/// The poison armed on this thread for as long as it is held.
struct Armed;

impl Armed {
    fn new() -> Armed {
        crate::replica::POISON_IN_APPLY
            .with(|p| p.set(Some((edet_state::State::to_minor(POISON), crate::replica::Poison::Debt))));
        Armed
    }
}

impl Drop for Armed {
    fn drop(&mut self) {
        crate::replica::POISON_IN_APPLY.with(|p| p.set(None));
    }
}

/// A sale of `amount` by founder 1 to founder 0, signed by both.
fn sale_of(amount: f64, n: u64) -> SignedTx {
    sign_tx(
        crate::block::DEV_CHAIN_ID,
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        crate::block::counter_nonce(n),
        30,
        &[dev_secret(0), dev_secret(1)],
    )
    .expect("sign")
}

fn hashes(txs: &[SignedTx]) -> Vec<[u8; 32]> {
    txs.iter().map(|tx| tx.hash().expect("a hash")).collect()
}

/// **A proposer leaves out the envelope whose block would trip the audit, and
/// says so.** From a mempool of a sale, a poisoned sale and a sale, the batch
/// chosen holds all three; the proposal holds the two sales in their order,
/// and the poison is out of the mempool, refused when it is sent again with a
/// code of its own, answered with that code at its outcome under both its
/// keys, and counted. The block of the two commits; the block of the three,
/// committed as it was chosen, halts the replica that commits it.
///
/// Mutation that bites: the dry run without its audit (`audited` passing
/// everything, `replica::dry_run`); the proposal is all three, and the
/// commit halts.
#[test]
fn a_proposer_leaves_out_the_envelope_that_would_trip_the_audit() {
    use crate::serve::refusal::ET_ING_EXCLUDED;
    let _armed = Armed::new();
    let mut core = NodeCore::new(0, dev_genesis(2));
    let (first, poison, last) = (sale_of(40.0, 1), sale_of(POISON, 2), sale_of(40.0, 3));
    for tx in [&first, &poison, &last] {
        assert_eq!(core.submit(tx.clone()), Ok(()));
    }
    let max = crate::block::MAX_TXS_PER_BLOCK;
    let chosen = core.proposable_batch(max);
    assert_eq!(hashes(&chosen), hashes(&[first.clone(), poison.clone(), last.clone()]), "chosen, all three");

    let batch = core.proposal(max, 1_000);
    assert_eq!(hashes(&batch), hashes(&[first.clone(), last.clone()]), "proposed, the two sales in their order");
    let h = poison.hash().expect("a hash");
    let id = poison.id(crate::block::DEV_CHAIN_ID).expect("an id");
    assert!(!core.tx_pending(&h) && core.mempool.len() == 2, "the poison is out of the mempool");
    assert_eq!(core.submit(poison.clone()), Err(ET_ING_EXCLUDED), "and refused when it comes again");
    let refused = Some(Err(edet_state::errors::Error(ET_ING_EXCLUDED)));
    assert_eq!((core.tx_outcome(&h), core.tx_outcome(&id)), (refused, refused), "its outcome says so");
    assert_eq!(core.gauges().exclusions, 1, "and the gauge counts it");

    let mut whole = NodeCore::new(0, dev_genesis(2));
    let block = Block { height: 1, time_secs: 1_000, app_hash: whole.replica.app_hash(), txs: chosen };
    assert!(whole.commit_decided(&block, b"certificate").is_err(), "the block as chosen halts the replica");
    assert!(whole.replica.halted().is_some());
    commit(&mut core, 1_000, batch);
    assert!(core.replica.halted().is_none(), "the block proposed commits");
    assert_eq!(core.submit(poison), Err(ET_ING_EXCLUDED), "and the poison stays refused for its window");
}

/// **A proposer after empty blocks starts from the published copy, replayed,
/// and copies nothing under the lock.** A block that wrote publishes its copy
/// and three empty blocks commit after it: the next proposal's parent is that
/// copy with the three replayed (`NodeCore::published_parent`), held to the
/// ledger itself in debug builds (`Replica::debug_hold`); its audit reads the
/// rows written since rather than the whole ledger, since the cache taken with
/// the copy came with it; and it keeps what a copy taken under the lock keeps.
///
/// Mutations that bite: refuse any replay (`published_parent`), and the parent
/// is copied under the lock; replay nothing (`replica::replay_empty_blocks`),
/// and the debug hold panics; hand the dry run the replica's audit cache in
/// place of the copy's (`dry_run_copy`), and its audit is a whole one.
#[test]
fn a_proposer_after_empty_blocks_replays_them_on_the_published_copy() {
    let mut core = NodeCore::new(0, dev_genesis(2));
    commit(&mut core, 1_000, vec![sale_of(40.0, 1)]);
    let whole = core.replica.audit_cache().full_audits();
    for time in 1_001..=1_003 {
        commit(&mut core, time, Vec::new());
    }
    let published = core.reads.published().copy.as_ref().map(|c| c.height);
    assert_eq!((published, core.head()), (Some(1), 4), "fixture: the copy is the writing block's, three back");
    assert_eq!(
        core.replica.audit_cache().full_audits(),
        whole,
        "fixture: the empty blocks' audits read no whole ledger"
    );

    let batch = vec![sale_of(40.0, 2)];
    let (source, deadline) = core.dry_run_copy();
    let ParentSource::Shared(shared) = source else { panic!("the parent is the published copy, replayed") };
    let first = shared.parent();
    let audits = first.full_audits();
    let (run, after) = crate::replica::dry_run(first, || shared.parent(), 1_004, &batch, deadline);
    assert_eq!(after.full_audits(), audits, "its audit read the rows written since the copy");
    let parent = || core.replica.parent();
    let (copied, _) = crate::replica::dry_run(parent(), parent, 1_004, &batch, deadline);
    assert_eq!((run.clone(), run.kept.len()), (copied, 1), "and kept what a copy taken under the lock keeps");
}

/// **Past `REPLAY_MAX` empty blocks the commit publishes a copy of its own**,
/// so no proposer replays more than that inside its budget: every empty block
/// up to the bound is replayed from the writing block's copy, and the next
/// takes one under the lock.
///
/// Mutation that bites: no bound (`commit_decided` never fresh on an empty
/// block); the copy stays the writing block's.
#[test]
fn past_the_replay_bound_the_commit_publishes_a_copy_of_its_own() {
    let mut core = NodeCore::new(0, dev_genesis(2));
    commit(&mut core, 1_000, vec![sale_of(40.0, 1)]);
    let bound = REPLAY_MAX as u64;
    for n in 1..=bound {
        commit(&mut core, 1_000 + n, Vec::new());
    }
    let height = |core: &NodeCore| core.reads.published().copy.as_ref().map(|c| c.height);
    assert_eq!(height(&core), Some(1), "every empty block up to the bound is replayed");
    let copies = lock_probe::copies();
    commit(&mut core, 1_001 + bound, Vec::new());
    assert_eq!(height(&core), Some(core.head()), "the next publishes a copy of its own");
    assert_eq!(lock_probe::copies() - copies, 1, "taken by its commit");
}

/// **A snapshot due at an empty block is the published copy, replayed**: on a
/// store that writes beside the commit, the snapshot at a height two empty
/// blocks after the last block that wrote is the file a store writing inside
/// the commit writes there.
///
/// Mutation that bites: hand the writer the copy without its replay
/// (`commit_decided`); the debug hold panics, and a release build writes the
/// file of the older height.
#[test]
fn a_snapshot_due_at_an_empty_block_is_the_published_copy_replayed() {
    let scratch = |tag: &str| {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!("edet-core-test-{tag}-{unique}-{:?}", std::thread::current().id()))
    };
    let (inline_dir, beside_dir) = (scratch("inline"), scratch("beside"));
    let open = |dir: &std::path::Path| {
        NodeCore::open(0, dev_genesis(2), Some(dir.to_str().expect("a path")), 3, 0).expect("open")
    };
    let (mut inline, mut beside) = (open(&inline_dir), open(&beside_dir));
    beside.replica.write_snapshots_beside();
    for core in [&mut inline, &mut beside] {
        commit(core, 1_000, vec![sale_of(40.0, 1)]);
        commit(core, 1_001, Vec::new());
        commit(core, 1_002, Vec::new());
    }
    let published = beside.reads.published().copy.as_ref().map(|c| c.height);
    assert_eq!((published, beside.head()), (Some(1), 3), "fixture: due two empty blocks after the copy");
    beside.replica.wait_for_snapshot();
    let file = |dir: &std::path::Path| std::fs::read(dir.join("snapshot.bin")).expect("a snapshot");
    assert_eq!(file(&beside_dir), file(&inline_dir), "the same snapshot at 3");
    drop((inline, beside));
    std::fs::remove_dir_all(&inline_dir).ok();
    std::fs::remove_dir_all(&beside_dir).ok();
}

thread_local! {
    /// How often this thread's stepping clock has been read.
    static READS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// **A clock a quarter of the dry run's budget on at every read**, from the
/// frozen instant: the start reads it, then the run before each envelope
/// after the first, so the budget runs out before the fifth envelope.
fn stepping() -> std::time::Instant {
    let n = READS.with(|r| {
        let n = r.get();
        r.set(n + 1);
        n
    });
    super::super::ratelimit::frozen() + crate::replica::DRY_RUN_BUDGET / 4 * n
}

/// **The dry run's budget cuts the batch where it runs out, and the rest is
/// proposed at the next height.** On a clock a quarter of the budget on at
/// each read, four envelopes of six run and are proposed; the two others stay
/// in the mempool, and once the four commit, the next proposal is the two.
///
/// Mutation that bites: no budget (`Deadline::passed` never true); the
/// proposal is all six.
#[test]
fn the_budget_cuts_the_batch_where_it_runs_out_and_the_rest_goes_at_the_next_height() {
    let mut core = NodeCore::new(0, dev_genesis(2));
    core.dry_run_clock = stepping;
    let txs: Vec<SignedTx> = (0..6).map(|n| sale_of(40.0, 10 + n)).collect();
    for tx in &txs {
        assert_eq!(core.submit(tx.clone()), Ok(()));
    }
    let max = crate::block::MAX_TXS_PER_BLOCK;
    let first = core.proposal(max, 1_000);
    assert_eq!(hashes(&first), hashes(&txs[..4]), "cut where the budget ran out");
    assert_eq!(core.mempool.len(), 6, "the rest still queued, and nothing left out");
    assert_eq!(core.gauges().exclusions, 0);
    commit(&mut core, 1_000, first);
    let next = core.proposal(max, 1_001);
    assert_eq!(hashes(&next), hashes(&txs[4..]), "proposed at the next height");
}

fn ip(s: &str) -> std::net::IpAddr {
    s.parse().expect("an address")
}

/// **An IPv6 address is not a party; its prefix is.** Two addresses inside
/// one /64 are one source and spend one bucket; the next /64 is another
/// source with a bucket of its own. Keyed on the whole address, one
/// ordinary host held 2^64 fresh buckets of 120 read tokens.
///
/// Mutation that bites: key an IPv6 address on all sixteen octets in
/// `source_key`; the second address inside the /64 is admitted on a fresh
/// bucket.
#[test]
fn two_addresses_inside_one_64_share_a_bucket_and_distinct_64s_do_not() {
    let mut core = NodeCore::new(0, dev_genesis(1));
    core.freeze_limiters();
    let key = |s: &str| source_key(ip(s), DEFAULT_IPV6_SOURCE_PREFIX);
    assert!(core.reads.allow_read_cost(&key("2001:db8:1:2::1"), READ_BUCKET_CAPACITY), "a fresh source spends it all");
    assert!(
        !core.reads.allow_read_cost(&key("2001:db8:1:2:ffff:ffff:ffff:fffe"), 1.0),
        "another address of the same /64 spends the same bucket"
    );
    assert!(core.reads.allow_read_cost(&key("2001:db8:1:3::1"), 1.0), "the next /64 is another source");
    assert!(
        core.allow_gossip_cost(&key("2001:db8:7:7::1"), GOSSIP_BUCKET_CAPACITY),
        "and the gossip budget keys the same way"
    );
    assert!(!core.allow_gossip_cost(&key("2001:db8:7:7::2"), 1.0));
    assert_eq!(key("2001:db8:1:2::1").fine.len(), 16, "an IPv6 key is sixteen bytes, an IPv4 one four");
}

/// **A /48 is one party beside its /64s, at the factor the operator
/// names.** Each /64 keeps its own bucket, and every /64 inside one /48
/// spends the /48's too, the coarse factor's /64s' worth
/// (`with_ipv6_coarse_factor`): that many /64s each reading its whole
/// budget dry the /48, so the next one, which has spent nothing, is
/// refused on both surfaces — the third at a factor of 2, the
/// thirty-third at the default — and the next /48 is another party. A
/// factor outside the range is held to its end. Keyed on the /64 alone, a
/// /48's holder read on 65,536 fresh buckets.
///
/// Mutation that bites: leave `coarse` at `None` in `source_key`, or ignore
/// the factor in `with_ipv6_coarse_factor`; the source past the factor is
/// served on its own fresh bucket.
#[test]
fn a_48s_bucket_refuses_the_source_past_its_factor_before_that_one_spends_anything() {
    let key = |s: &str| source_key(ip(s), DEFAULT_IPV6_SOURCE_PREFIX);
    for (named, factor) in [
        (MIN_IPV6_COARSE_FACTOR, 2u32),
        (8, 8),
        (COARSE_SOURCE_FACTOR, 32),
        (MAX_IPV6_COARSE_FACTOR, 256),
        (0, 2),
        (1_000, 256),
    ] {
        let mut core = NodeCore::new(0, dev_genesis(1)).with_ipv6_coarse_factor(named);
        core.freeze_limiters();
        for n in 1..=factor {
            let source = key(&format!("2001:db8:5:{n:x}::1"));
            assert!(core.reads.allow_read_cost(&source, READ_BUCKET_CAPACITY), "factor {named}: /64 {n} reads it all");
            assert!(core.allow_gossip_cost(&source, GOSSIP_BUCKET_CAPACITY), "factor {named}: and gossips it");
        }
        let past = key(&format!("2001:db8:5:{:x}::1", factor + 1));
        assert!(
            !core.reads.allow_read_cost(&past, 1.0),
            "factor {named}: /64 {} spent nothing; its /48 is dry",
            factor + 1
        );
        assert!(!core.allow_gossip_cost(&past, 1.0), "factor {named}: on the gossip surface too");
        let next = key("2001:db8:6:9::1");
        assert!(
            core.reads.allow_read_cost(&next, READ_BUCKET_CAPACITY),
            "factor {named}: the next /48 is another party"
        );
        assert!(core.allow_gossip_cost(&next, GOSSIP_BUCKET_CAPACITY));
    }
}

/// **A source names the /48 holding it, and a /48 key names none**: a /64
/// or a /56 key carries its /48 as the coarse key, every /64 of one /48 the
/// same one; a prefix keyed at the /48 has no second bucket to spend, and
/// IPv4 has none.
///
/// Mutation that bites: key `coarse` on the fine prefix in `source_key`;
/// two /64s of one /48 name two coarse buckets.
#[test]
fn a_source_names_the_48_holding_it_and_a_48_names_none() {
    let at = |s: &str, prefix: u8| source_key(ip(s), prefix);
    let slash48 = at("2001:db8:1:ffff::9", 48).fine;
    assert_eq!(at("2001:db8:1:2::1", 64).coarse.as_ref(), Some(&slash48));
    assert_eq!(at("2001:db8:1:ffff:1::1", 64).coarse.as_ref(), Some(&slash48), "every /64 of it names it");
    assert_eq!(at("2001:db8:1:2::1", 56).coarse.as_ref(), Some(&slash48), "and a /56 of it");
    assert_ne!(at("2001:db8:2:2::1", 64).coarse, at("2001:db8:1:2::1", 64).coarse, "the next /48 is another");
    assert_eq!(at("2001:db8:1:2::1", 48).coarse, None, "a /48 key spends one bucket");
    assert_eq!(at("2001:db8:1:2::1", 0).coarse, None, "and so does a prefix clamped to it");
    assert_eq!(at("192.0.2.7", 64).coarse, None, "IPv4 keeps one bucket");
    assert_eq!(at("::ffff:192.0.2.7", 64).coarse, None);
}

/// **The operator coarsens the prefix, never refines it**: at a /48 the
/// /64s of one customer's allocation are one source, and a prefix finer
/// than a /64 (or coarser than a /48) is clamped into the range.
///
/// Mutation that bites: drop the clamp in `source_key`; a /128 keys two
/// addresses of one /64 apart.
#[test]
fn a_coarser_prefix_merges_its_64s_and_nothing_finer_than_a_64_is_keyed() {
    let at = |s: &str, prefix: u8| source_key(ip(s), prefix);
    assert_eq!(at("2001:db8:1:2::1", 48), at("2001:db8:1:ffff::9", 48), "one /48, one source");
    assert_ne!(at("2001:db8:1:2::1", 48), at("2001:db8:2:2::1", 48), "the next /48 is another");
    assert_eq!(at("2001:db8:1:2::1", 56), at("2001:db8:1:ff::1", 56), "one /56, one source");
    assert_ne!(at("2001:db8:1:2::1", 56), at("2001:db8:1:100::1", 56));
    assert_eq!(at("2001:db8:1:2::1", 128), at("2001:db8:1:2::2", 128), "a /128 is keyed as a /64");
    assert_eq!(at("2001:db8:1:2::1", 0), at("2001:db8:1:ffff::1", 0), "and a /0 as a /48");
    assert_ne!(at("2001:db8:1:2::1", 0), at("2001:db8:2:2::1", 0));
}

/// **An IPv4 client written in IPv6 form is the same client**: a
/// dual-stack socket or a proxy that writes `::ffff:a.b.c.d` spends the
/// bucket of `a.b.c.d`, and IPv4 addresses stay one source each.
///
/// Mutation that bites: drop the `to_ipv4_mapped` arm in `source_key`; the
/// mapped form is keyed as an IPv6 /64 and gets a bucket of its own.
#[test]
fn an_ipv4_mapped_address_spends_its_ipv4_bucket() {
    let core = NodeCore::new(0, dev_genesis(1));
    let key = |s: &str| source_key(ip(s), DEFAULT_IPV6_SOURCE_PREFIX);
    assert_eq!(key("::ffff:192.0.2.7"), key("192.0.2.7"));
    assert_ne!(key("192.0.2.7"), key("192.0.2.8"), "IPv4 is keyed per address");
    assert!(core.reads.allow_read_cost(&key("192.0.2.7"), 1.0e6));
    assert!(!core.reads.allow_read_cost(&key("::ffff:192.0.2.7"), 1.0), "the mapped form is the same source");
    assert!(core.reads.allow_read_cost(&key("192.0.2.8"), 1.0));
}

// ------------------------------------------- outcomes of copies --

/// A purchase founder 1 sells founder 0, signed by both and by any `extra`
/// secret, under nonce `n`: one more signature makes another envelope (another
/// hash) of the same digest (the same id).
fn founders_sale(n: u64, extra: &[[u8; 32]]) -> SignedTx {
    let mut secrets = vec![dev_secret(0), dev_secret(1)];
    secrets.extend_from_slice(extra);
    sign_tx(
        crate::block::DEV_CHAIN_ID,
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 40.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        crate::block::counter_nonce(n),
        30,
        &secrets,
    )
    .expect("sign")
}

/// **An applied purchase keeps its outcome when a later block carries it
/// again.** The ledger refuses the second application `ET-TX-001` and books
/// nothing; the outcome a wallet reads still says the purchase applied, by
/// the digest both parties signed and by the envelope's hash. An honest
/// proposer leaves an applied id out of its batch (`proposable_batch`), but
/// no validity rule refuses a block that carries one
/// (`block::deterministic_validity`), so one proposer chooses this.
///
/// Mutation that bites: let an `ET-TX-001` replace a recorded outcome
/// (`record_outcome`); both keys read the refusal.
#[test]
fn an_applied_purchase_keeps_its_outcome_when_a_later_block_carries_it_again() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    let chain = core.replica.state.chain_id.clone();
    let sale = founders_sale(1, &[]);
    let (hash, id) = (sale.hash().expect("hash"), sale.id(&chain).expect("id"));
    commit(&mut core, 1_000, vec![sale.clone()]);
    assert_eq!(core.tx_outcome(&id), Some(Ok(())), "fixture: the purchase applied");
    let rows = core.replica.state.contracts.len();

    commit(&mut core, 1_001, vec![sale]);
    assert_eq!(core.replica.state.contracts.len(), rows, "the ledger applied it once");
    assert_eq!(core.tx_outcome(&id), Some(Ok(())), "the digest both signed still reads that it applied");
    assert_eq!(core.tx_outcome(&hash), Some(Ok(())), "and so does the envelope's hash");
}

/// **An applied purchase keeps its outcome beside a copy carrying one more
/// signature.** Anybody who sees the complete envelope may add a signature of
/// its own key over the same digest: the copy has another hash, so the
/// ingress queues it beside the genuine one, it authorises as much, and an
/// honest proposer batches both. The block applies the first and refuses the
/// second `ET-TX-001`; a co-signer asking by the digest it signed reads that
/// the purchase applied.
///
/// Mutation that bites: let an `ET-TX-001` replace a recorded outcome
/// (`record_outcome`); the shared id reads the copy's refusal.
#[test]
fn an_applied_purchase_keeps_its_outcome_beside_a_copy_carrying_one_more_signature() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    let chain = core.replica.state.chain_id.clone();
    let genuine = founders_sale(7, &[]);
    let padded = founders_sale(7, &[dev_secret(77)]);
    let id = genuine.id(&chain).expect("id");
    assert_eq!(padded.id(&chain).expect("id"), id, "fixture: one digest, two envelopes");

    core.submit(genuine.clone()).expect("the genuine envelope is queued");
    core.submit(padded)
        .expect("the copy with one more signature is queued beside it");
    let batch = core.proposable_batch(crate::block::MAX_TXS_PER_BLOCK);
    assert_eq!(batch.len(), 2, "an honest proposer batches both");
    let rows = core.replica.state.contracts.len();
    commit(&mut core, 1_000, batch);

    assert_eq!(core.replica.state.contracts.len(), rows + 1, "the ledger applied the purchase once");
    assert_eq!(core.tx_outcome(&genuine.hash().expect("hash")), Some(Ok(())), "the submitter's hash");
    assert_eq!(core.tx_outcome(&id), Some(Ok(())), "the co-signer's digest reads that it applied");
}

/// **A copy sent ahead of the genuine envelope leaves the digest reading that
/// the purchase applied.** The padded copy reaches the proposer first and is
/// the one applied; the genuine envelope is refused `ET-TX-001` under its own
/// hash, which is true of that envelope, but the digest both parties signed
/// names the purchase, and the purchase applied.
///
/// Mutation that bites: let an `ET-TX-001` replace a recorded outcome
/// (`record_outcome`); the shared id reads the genuine envelope's refusal.
#[test]
fn a_copy_sent_ahead_of_the_genuine_envelope_leaves_the_digest_reading_applied() {
    let mut core = NodeCore::new(0, dev_genesis(5));
    let chain = core.replica.state.chain_id.clone();
    let genuine = founders_sale(8, &[]);
    let padded = founders_sale(8, &[dev_secret(77)]);
    let id = genuine.id(&chain).expect("id");

    core.submit(padded).expect("the copy is queued first");
    core.submit(genuine.clone()).expect("the genuine envelope is queued after it");
    let batch = core.proposable_batch(crate::block::MAX_TXS_PER_BLOCK);
    assert_eq!(batch.len(), 2, "an honest proposer batches both");
    commit(&mut core, 1_000, batch);

    assert!(
        matches!(core.tx_outcome(&genuine.hash().expect("hash")), Some(Err(e)) if e.0 == "ET-TX-001"),
        "fixture: the genuine envelope itself was the replay"
    );
    assert_eq!(core.tx_outcome(&id), Some(Ok(())), "the digest both signed reads that the purchase applied");
}
